use crate::i18n::{DrawerMsg, drawers as i18n_drawers};
use crate::style::{small_segmented_item, tool_button};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px, relative,
};
use zql_core::i18n::{Locale, current_locale};
use zql_core::{DbType, ErrorCode, ScriptEofAction, ScriptTransactionMode, ZqlResult};
use zql_dialects::{SqlParameters, SqlSplitter};
use zql_engine::{EngineHub, SqlExecuteRequest, SqlScriptRequest};
use zql_store::{
    SqlFileExecutionRecord, SqlHistoryQuery, SqlHistoryRecord, SqlHistoryStats, SqlSnippetRecord,
    SqlSnippetRequest, crypto::CryptoService,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DRAWER_BROWSE_WIDTH, FONT_LG, FONT_MD, FONT_SM, FONT_XL,
    FONT_XS, ICON_MD, ICON_XS, OVERLAY_WORKSPACE_PRIORITY, PanelEmpty, SPACE_2XS, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WorkbenchEvent, active_mono_font,
    animate_drawer_panel, connection_avatar, connection_env_badge, db_type_badge,
    inline_feedback_banner, readonly_badge_for, segmented_text_item, segmented_trough,
    shortcuts::CloseModal, status_beacon, status_dot, tinted_badge, window_overlay,
};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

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
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    tab: HistoryDrawerTab,
    search_input: Entity<InputState>,
    status_filter: Option<String>,
    connection_id: Option<i64>,
    records: Vec<SqlHistoryRecord>,
    stats: Option<SqlHistoryStats>,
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
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::HistorySearchPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.reload(cx);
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
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            tab: HistoryDrawerTab::Records,
            search_input,
            status_filter: None,
            connection_id: None,
            records: Vec::new(),
            stats: None,
            on_load_sql: None,
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    pub fn open(&mut self, connection_id: Option<i64>, cx: &mut Context<Self>) {
        self.connection_id = connection_id;
        self.open = true;
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let kw = self.search_input.read(cx).value().trim().to_string();
        let query = SqlHistoryQuery {
            connection_id: self.connection_id,
            status: self.status_filter.clone(),
            actor: None,
            keyword: (!kw.is_empty()).then_some(kw),
            limit: Some(150),
            offset: Some(0),
        };
        self.records = self.engine.store.list_sql_history(&query).unwrap_or_default();
        self.stats = self
            .engine
            .store
            .sql_history_stats(self.connection_id, 10)
            .ok();
        cx.notify();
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
                if self.records.is_empty() {
                    PanelEmpty::render(
                        IconName::Clock,
                        DrawerMsg::HistoryEmpty.get(locale),
                        None,
                        &tokens,
                    )
                    .into_any_element()
                } else {
                    div()
                        .id("sql-hist-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .children(self.records.iter().enumerate().map(|(ix, rec)| {
                                    let ok = rec.status.eq_ignore_ascii_case("SUCCESS");
                                    let (verb_lbl, verb_accent) =
                                        classify_sql_verb_badge(&rec.sql_text, &tokens);
                                    let stamp = compact_timestamp(&rec.created_at);
                                    let sql_clone = rec.sql_text.clone();
                                    let on_load = self.on_load_sql.clone();
                                    let hover_bg = ThemeTokens::color(tokens.surface_hover);
                                    div()
                                        .id(("hist-row", ix))
                                        .px(px(SPACE_MD))
                                        .py(px(SPACE_MD))
                                        .rounded(ThemeTokens::radius_md())
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .flex_col()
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
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text_muted,
                                                                ))
                                                                .child(if stamp.is_empty() {
                                                                    format!("· {}", rec.actor)
                                                                } else {
                                                                    format!("· {stamp} · {}", rec.actor)
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "hist-load-{ix}"
                                                    )))
                                                    .ghost()
                                                    .small()
                                                    .label(DrawerMsg::HistoryLoadIntoEditor.get(locale))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            if let Some(ref cb) = on_load {
                                                                cb(sql_clone.clone(), window, cx);
                                                            }
                                                            this.close(cx);
                                                        },
                                                    )),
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
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .truncate()
                                                .child(rec.sql_text.clone()),
                                        )
                                        .children(rec.error_message.clone().map(|e| {
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.danger))
                                                .child(e)
                                        }))
                                })),
                        )
                        .into_any_element()
                }
            }
            HistoryDrawerTab::Stats => {
                let Some(ref st) = self.stats else {
                    return div().into_any_element();
                };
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
                                    .children(st.slowest.iter().map(|r| {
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
                                                        div()
                                                            .w(px(64.0))
                                                            .h(px(5.0))
                                                            .rounded(px(2.5))
                                                            .bg(ThemeTokens::color(
                                                                tokens.surface_inset,
                                                            ))
                                                            .overflow_hidden()
                                                            .child(
                                                                div()
                                                                    .h_full()
                                                                    .w(relative(ratio))
                                                                    .bg(ThemeTokens::color(
                                                                        heat_hex,
                                                                    )),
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
            }
        };

        let close_weak = cx.weak_entity();
        drawer_shell(
            window,
            "sql-history-drawer",
            DrawerMsg::HistoryDrawerTitle.get(locale),
            IconName::Clock,
            DRAWER_BROWSE_WIDTH,
            &self.focus_handle,
            &tokens,
            Rc::new(move |_, cx| {
                let _ = close_weak.update(cx, |this, cx| this.close(cx));
            }),
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .child(
                            segmented_trough(&tokens)
                                .child(
                                    small_segmented_item(
                                        "hist-tab-records",
                                        DrawerMsg::HistoryTabRecords.get(locale),
                                        self.tab == HistoryDrawerTab::Records,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.tab = HistoryDrawerTab::Records;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    small_segmented_item(
                                        "hist-tab-stats",
                                        DrawerMsg::HistoryTabStats.get(locale),
                                        self.tab == HistoryDrawerTab::Stats,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.tab = HistoryDrawerTab::Stats;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .children((self.tab == HistoryDrawerTab::Records).then(|| {
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .justify_end()
                                .gap(px(SPACE_MD))
                                .child(
                                    segmented_trough(&tokens).children(
                                        [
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
                                            small_segmented_item(id, lbl, active, &tokens)
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.status_filter = next_val.clone();
                                                        this.reload(cx);
                                                    }),
                                                )
                                        }),
                                    ),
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
        .into_any_element()
    }
}

/// 720px SQL Snippets & Templates Drawer (CRUD, tags, dbType, `:param` preview, `useCount`, insert).
pub struct SqlSnippetDrawer {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    search_input: Entity<InputState>,
    name_input: Entity<InputState>,
    tags_input: Entity<InputState>,
    sql_input: Entity<TextareaState>,
    snippets: Vec<SqlSnippetRecord>,
    editing_id: Option<i64>,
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
                this.reload(cx);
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
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            search_input,
            name_input,
            tags_input,
            sql_input,
            snippets: Vec::new(),
            editing_id: None,
            error_msg: None,
            on_insert_sql: None,
            _subscriptions: vec![input_sub, name_sub, lang_sub, app_obs],
        }
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.error_msg = None;
        self.reload(cx);
    }

    /// Open the snippet drawer pre-populated with SQL selected from the editor,
    /// suggesting an editable name from the first SQL line and focusing the name field.
    pub fn open_with_sql(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let suggested = suggest_snippet_name_for(&sql, locale);
        self.open = true;
        self.was_open = true;
        self.editing_id = None;
        self.error_msg = None;
        self.name_input.update(cx, |i, cx| {
            i.set_value(suggested, window, cx);
            i.focus(window, cx);
        });
        self.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.sql_input.update(cx, |i, cx| i.set_value(sql, window, cx));
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let kw = self.search_input.read(cx).value().trim().to_string();
        self.snippets = self
            .engine
            .store
            .list_sql_snippets(None, (!kw.is_empty()).then_some(kw.as_str()))
            .unwrap_or_default();
        cx.notify();
    }

    fn save_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim().to_string();
        let tags = self.tags_input.read(cx).value().trim().to_string();
        let sql_text = self.sql_input.read(cx).value().to_string();
        let params = SqlParameters::parse(&sql_text);
        let params_json = (!params.is_empty())
            .then(|| serde_json::to_string(&params).ok())
            .flatten();
        let db_type = self
            .app_state
            .read(cx)
            .active_connection()
            .map(|c| c.db_type.code().to_string());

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
                self.editing_id = None;
                self.error_msg = None;
                self.name_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.sql_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.reload(cx);
            }
            Err(e) => {
                self.error_msg = Some(format!("[{}] {}", e.code, e.message));
                cx.notify();
            }
        }
    }
}

impl Render for SqlSnippetDrawer {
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

        let form = div()
            .pb(px(SPACE_LG))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(DrawerMsg::SnippetFieldName.get(locale)),
                            )
                            .child(Input::new(&self.name_input)),
                    )
                    .child(
                        div()
                            .w(px(210.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(DrawerMsg::SnippetFieldTags.get(locale)),
                            )
                            .child(Input::new(&self.tags_input)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(DrawerMsg::SnippetFieldSql.get(locale)),
                    )
                    .child(Textarea::new(&self.sql_input).h(px(86.0))),
            )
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
                            let parsed_params = SqlParameters::parse(&s.sql_text);
                            let tag_items: Vec<String> = s_tags
                                .split(',')
                                .map(str::trim)
                                .filter(|t| !t.is_empty())
                                .take(4)
                                .map(ToString::to_string)
                                .collect();
                            let dialect_badge = s.db_type.as_deref().and_then(|code| {
                                if let Some(dt) = parse_db_type_code(code) {
                                    Some(db_type_badge(dt, &tokens))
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
                                                            this.close(cx);
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    tool_button(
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
                                                    tool_button(
                                                        SharedString::from(format!(
                                                            "snip-more-{sid}"
                                                        )),
                                                        IconName::Ellipsis,
                                                        None,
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
                                                                    .on_click(move |_, _, cx| {
                                                                        ent_del.update(
                                                                            cx,
                                                                            |this, cx| {
                                                                                let _ = this
                                                                                    .engine
                                                                                    .store
                                                                                    .delete_sql_snippet(
                                                                                        sid,
                                                                                    );
                                                                                this.reload(cx);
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
                                                    div()
                                                        .px(px(SPACE_SM))
                                                        .py(px(1.0))
                                                        .rounded(ThemeTokens::radius_xs())
                                                        .bg(ThemeTokens::color(
                                                            tokens.surface_inset,
                                                        ))
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(format!("#{tg}"))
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
                                        .child(s.sql_text.clone()),
                                )
                        })),
                )
                .into_any_element()
        };

        let close_weak = cx.weak_entity();
        drawer_shell(
            window,
            "sql-snippet-drawer",
            DrawerMsg::SnippetDrawerTitle.get(locale),
            IconName::BookOpen,
            DRAWER_BROWSE_WIDTH,
            &self.focus_handle,
            &tokens,
            Rc::new(move |_, cx| {
                let _ = close_weak.update(cx, |this, cx| this.close(cx));
            }),
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(Input::new(&self.search_input).cleanable(true))
                .child(form)
                .child(list),
        )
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

/// 720px Large SQL File Execution Drawer (non-blocking file inspection & execution,
/// optional `on_submit_file` hook for `OpsHub::sql_files` streaming without 500-stmt cap,
/// AUTOCOMMIT/SCRIPT tx mode + COMMIT/ROLLBACK EOF, prod/unscoped confirmation, cancel, history).
pub struct SqlFileExecutionDrawer {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    connection_id: i64,
    schema_name: Option<String>,
    file_path_input: Entity<InputState>,
    tx_mode: ScriptTransactionMode,
    eof_action: ScriptEofAction,
    running: bool,
    active_exec_id: Option<String>,
    active_stmt_exec_id: Arc<Mutex<Option<String>>>,
    recent_jobs: Vec<SqlFileExecutionRecord>,
    status_notice: Option<FileStatusNotice>,
    /// Optional async hook provided by `zql-app` to delegate directly to `OpsHub::sql_files`
    /// (streaming large SQL files without the 500-statement interactive script cap).
    pub on_submit_file: Option<SqlFileSubmitHook>,
    _subscriptions: Vec<Subscription>,
}

impl SqlFileExecutionDrawer {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let file_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::FilePathPlaceholder.get(initial_locale))
        });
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
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            connection_id: 0,
            schema_name: None,
            file_path_input,
            tx_mode: ScriptTransactionMode::Autocommit,
            eof_action: ScriptEofAction::Rollback,
            running: false,
            active_exec_id: None,
            active_stmt_exec_id: Arc::new(Mutex::new(None)),
            recent_jobs: Vec::new(),
            status_notice: None,
            on_submit_file: None,
            _subscriptions: vec![lang_sub, app_obs],
        }
    }

    pub fn open(&mut self, connection_id: i64, schema_name: Option<String>, cx: &mut Context<Self>) {
        self.connection_id = connection_id;
        self.schema_name = schema_name;
        self.open = true;
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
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

    fn execute_file(&mut self, cx: &mut Context<Self>) {
        self.execute_file_with_confirm(None, false, cx);
    }

    fn execute_file_with_confirm(
        &mut self,
        prod_confirm: Option<String>,
        unscoped_confirm: bool,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let path_str = self.file_path_input.read(cx).value().trim().to_string();
        if path_str.is_empty() {
            self.status_notice = Some(FileStatusNotice::err(DrawerMsg::FilePathRequired.get(locale)));
            cx.notify();
            return;
        }

        let conn_id = self.connection_id;
        let schema_name = self.schema_name.clone();
        let tx_mode = self.tx_mode;
        let eof_action = self.eof_action;
        let conn_name = self
            .app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let app_state = self.app_state.clone();

        // Preferred path: delegate to OpsHub::sql_files via injected hook (fully streaming, no 500-stmt cap)
        if let Some(hook) = self.on_submit_file.clone() {
            self.running = true;
            self.status_notice = Some(FileStatusNotice::ok(DrawerMsg::FileSubmittingBg.get(locale)));
            cx.notify();

            let prod_for_req = prod_confirm.clone();
            let req = SqlFileSubmitRequest {
                connection_id: conn_id,
                schema_name,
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
                            let cur_locale = app_state.read(cx).locale();
                            this.running = false;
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
                            this.reload(cx);
                        });
                    }
                    Ok(Err(err))
                        if err.code == ErrorCode::ProductionConfirmationRequired
                            || err.code == ErrorCode::UnscopedMutationConfirmationRequired =>
                    {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let _ = this.update(cx, |this, cx| {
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
                            this.status_notice = Some(FileStatusNotice::ok(
                                DrawerMsg::FileAwaitingConfirm.get(cur_locale),
                            ));
                            app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                            cx.notify();
                        });
                        if let Ok(Some(confirmed)) = rx.await {
                            let _ = this.update(cx, |this, cx| {
                                let (next_prod, next_unscoped) =
                                    if err.code == ErrorCode::ProductionConfirmationRequired {
                                        (Some(confirmed.typed_text), unscoped_confirm)
                                    } else {
                                        (prod_confirm, true)
                                    };
                                this.execute_file_with_confirm(next_prod, next_unscoped, cx);
                            });
                        }
                    }
                    Ok(Err(e)) => {
                        let _ = this.update(cx, |this, cx| {
                            this.running = false;
                            this.status_notice =
                                Some(FileStatusNotice::err(format!("[{}] {}", e.code, e.message)));
                            this.reload(cx);
                        });
                    }
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            let cur_locale = app_state.read(cx).locale();
                            this.running = false;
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
        self.running = true;
        self.active_exec_id = Some(exec_id.clone());
        if let Ok(mut g) = self.active_stmt_exec_id.lock() {
            *g = Some(exec_id.clone());
        }
        self.status_notice = Some(FileStatusNotice::ok(
            DrawerMsg::FileReadingAndRunning.get(locale),
        ));
        cx.notify();

        let engine = self.engine.clone();
        let active_stmt_slot = self.active_stmt_exec_id.clone();

        cx.spawn(async move |this, cx| {
            enum FileOutcome {
                Done { is_error: bool, message: String },
                NeedsConfirm(zql_core::ZqlError),
                ReadErr(String),
            }

            let prod_for_req = prod_confirm.clone();
            let active_stmt_for_task = active_stmt_slot.clone();
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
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
                            statement_done: 0,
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
                    // larger files stream statement-by-statement with no 500-statement hard cap.
                    if spans.len() <= 500 {
                        let req = SqlScriptRequest {
                            connection_id: conn_id,
                            schema_name: schema_name.clone(),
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
                                FileOutcome::NeedsConfirm(e)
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
                                }
                            }
                        }
                    } else {
                        // Streaming execution for > 500 statements
                        let mut done_count = 0i64;
                        let mut err_msg: Option<String> = None;
                        for (idx, span) in spans.into_iter().enumerate() {
                            let stmt_id = format!("{exec_id}-{idx}");
                            if let Ok(mut g) = active_stmt_for_task.lock() {
                                *g = Some(stmt_id.clone());
                            }
                            let req = SqlExecuteRequest {
                                connection_id: conn_id,
                                schema_name: schema_name.clone(),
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
                                    return FileOutcome::NeedsConfirm(e);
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
                        let msg = err_msg.clone().unwrap_or_else(|| {
                            i18n_drawers::format_stream_exec_done(done_count, locale)
                        });
                        if let Some(ref mut rec) = record {
                            rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                            rec.processed_bytes = rec.file_size;
                            rec.statement_done = done_count;
                            rec.status = if !is_error {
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
                        }
                    }
                })
                .await;

            if let Ok(mut g) = active_stmt_slot.lock() {
                *g = None;
            }
            match outcome {
                Ok(FileOutcome::Done { is_error, message }) => {
                    let _ = this.update(cx, |this, cx| {
                        this.running = false;
                        this.active_exec_id = None;
                        this.status_notice = Some(if is_error {
                            FileStatusNotice::err(message)
                        } else {
                            FileStatusNotice::ok(message)
                        });
                        this.reload(cx);
                    });
                }
                Ok(FileOutcome::ReadErr(msg)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.running = false;
                        this.active_exec_id = None;
                        this.status_notice = Some(FileStatusNotice::err(msg));
                        cx.notify();
                    });
                }
                Ok(FileOutcome::NeedsConfirm(err)) => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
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
                        this.active_exec_id = None;
                        this.status_notice = Some(FileStatusNotice::ok(
                            DrawerMsg::FileAwaitingConfirm.get(cur_locale),
                        ));
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                        this.reload(cx);
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            let (next_prod, next_unscoped) =
                                if err.code == ErrorCode::ProductionConfirmationRequired {
                                    (Some(confirmed.typed_text), unscoped_confirm)
                                } else {
                                    (prod_confirm, true)
                                };
                            this.execute_file_with_confirm(next_prod, next_unscoped, cx);
                        });
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        this.running = false;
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
        let locale = self.app_state.read(cx).locale();
        let eid = self
            .active_stmt_exec_id
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .or_else(|| self.active_exec_id.take());
        self.active_exec_id = None;
        if let Some(eid) = eid {
            let engine = self.engine.clone();
            tokio::runtime::Handle::current().spawn(async move {
                let _ = engine.sql.cancel(&eid).await;
            });
        }
        self.running = false;
        self.status_notice = Some(FileStatusNotice::ok(
            DrawerMsg::FileCancelRequested.get(locale),
        ));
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
                    .map(|p| db_type_badge(p.db_type, &tokens)),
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
        let controls = div()
            .pb(px(SPACE_LG))
            .child(target_bar)
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(DrawerMsg::FileFieldPath.get(locale)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.file_path_input)))
                            .child(
                                Button::new("sqlfile-browse")
                                    .secondary()
                                    .icon(IconName::FolderOpen)
                                    .label(DrawerMsg::FileBrowseButton.get(locale))
                                    .disabled(self.running)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let rx = cx.prompt_for_paths(PathPromptOptions {
                                            files: true,
                                            directories: false,
                                            multiple: false,
                                            prompt: Some(browse_prompt.into()),
                                        });
                                        let inp = this.file_path_input.clone();
                                        cx.spawn_in(window, async move |_, cx| {
                                            if let Ok(Ok(Some(paths))) = rx.await
                                                && let Some(first) = paths.into_iter().next()
                                            {
                                                let p = first.to_string_lossy().to_string();
                                                let _ = inp.update_in(cx, |state, window, cx| {
                                                    state.set_value(p, window, cx);
                                                });
                                            }
                                        })
                                        .detach();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(DrawerMsg::FileFieldTxMode.get(locale)),
                            )
                            .child(
                                segmented_trough(&tokens)
                                    .w_full()
                                    .child(
                                        segmented_text_item(
                                            "sqlfile-tx-auto",
                                            DrawerMsg::FileTxAutocommit.get(locale),
                                            self.tx_mode == ScriptTransactionMode::Autocommit,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.tx_mode = ScriptTransactionMode::Autocommit;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        segmented_text_item(
                                            "sqlfile-tx-script",
                                            DrawerMsg::FileTxSingleScript.get(locale),
                                            self.tx_mode == ScriptTransactionMode::Script,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.tx_mode = ScriptTransactionMode::Script;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(DrawerMsg::FileFieldEofAction.get(locale)),
                            )
                            .child(
                                segmented_trough(&tokens)
                                    .w_full()
                                    .child(
                                        segmented_text_item(
                                            "sqlfile-eof-rollback",
                                            DrawerMsg::FileEofRollback.get(locale),
                                            self.eof_action == ScriptEofAction::Rollback,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.eof_action = ScriptEofAction::Rollback;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        segmented_text_item(
                                            "sqlfile-eof-commit",
                                            DrawerMsg::FileEofCommit.get(locale),
                                            self.eof_action == ScriptEofAction::Commit,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.eof_action = ScriptEofAction::Commit;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            )
            .children(self.status_notice.clone().map(|notice| {
                if self.running {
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
                        Button::new("sqlfile-cancel")
                            .danger()
                            .label(DrawerMsg::FileCancelButton.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                    }))
                    .child(
                        Button::new("sqlfile-run")
                            .primary()
                            .icon(IconName::Play)
                            .label(DrawerMsg::FileRunButton.get(locale))
                            .disabled(self.running)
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
                                        div()
                                            .w_full()
                                            .h(px(4.0))
                                            .rounded(px(2.0))
                                            .bg(ThemeTokens::color(tokens.surface_inset))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(if status_up == "RUNNING" {
                                                        progress_ratio.max(0.08)
                                                    } else {
                                                        progress_ratio
                                                    }))
                                                    .bg(ThemeTokens::color(status_accent)),
                                            )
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
        drawer_shell(
            window,
            "sql-file-drawer",
            DrawerMsg::FileDrawerTitle.get(locale),
            IconName::FileCode,
            DRAWER_BROWSE_WIDTH,
            &self.focus_handle,
            &tokens,
            Rc::new(move |_, cx| {
                let _ = close_weak.update(cx, |this, cx| this.close(cx));
            }),
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(controls)
                .child(jobs_list),
        )
        .into_any_element()
    }
}

fn stat_card(label: &str, value: i64, accent: u32, tokens: &ThemeTokens) -> impl IntoElement {
    div()
        .relative()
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
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(active_mono_font())
                .text_size(px(FONT_XL))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(accent))
                .child(value.to_string()),
        )
}

type DrawerCloseCallback = Rc<dyn Fn(&mut Window, &mut App)>;

#[allow(clippy::too_many_arguments)]
fn drawer_shell(
    window: &Window,
    id: &'static str,
    title: &'static str,
    icon: IconName,
    width: f32,
    focus_handle: &FocusHandle,
    tokens: &ThemeTokens,
    on_close: DrawerCloseCallback,
    body: impl IntoElement,
) -> impl IntoElement {
    let close_backdrop = on_close.clone();
    let close_action = on_close.clone();
    let close_key = on_close.clone();
    let backdrop = div()
        .id(SharedString::from(format!("{id}-backdrop")))
        .absolute()
        .inset_0()
        .track_focus(focus_handle)
        .on_action(move |_: &CloseModal, window, cx| close_action(window, cx))
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                close_key(window, cx);
            }
        })
        .bg(tokens.overlay_scrim())
        .p(px(SPACE_SM))
        .flex()
        .justify_end()
        .on_click(move |_, window, cx| {
            close_backdrop(window, cx);
        })
        .child(animate_drawer_panel(
            SharedString::from(format!("{id}-anim")),
            div()
                .id(SharedString::from(id))
                .w(px(width))
                .h_full()
                .rounded(ThemeTokens::radius_lg())
                .bg(ThemeTokens::color(tokens.surface_raised))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border))
                .shadow(tokens.popover_shadow())
                .p(px(SPACE_XL))
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .child(
                                    Icon::new(icon)
                                        .size(px(ICON_MD))
                                        .text_color(ThemeTokens::color(tokens.primary)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_LG))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(title),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id}-close")))
                                .ghost()
                                .small()
                                .icon(ComponentIconName::Close)
                                .on_click(move |_, window, cx| on_close(window, cx)),
                        ),
                )
                .child(div().flex_1().min_h_0().w_full().child(body)),
        ));
    window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop)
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
}
