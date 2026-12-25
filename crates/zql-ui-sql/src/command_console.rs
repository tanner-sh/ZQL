use crate::i18n::{ConsoleMsg, console as i18n_console};
use crate::style::guide_strip;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, GutterStyle, Position},
    },
    div, px, uniform_list,
};
use zql_core::i18n::Locale;
use zql_core::{CompilationError, ErrorCode, StatusKind, WorkspaceStatus};
use zql_dialects::SqlSplitter;
use zql_engine::{EngineHub, SqlExecuteRequest};
use zql_ui_shell::{
    AppState, BREADCRUMB_HEIGHT, ConfirmationPrompt, DockBadgeTone, DocumentTabId, DropdownOption,
    DropdownSelect, FONT_SM, HeaderDockAction, HeaderDockMenuItem, HeaderDockState, ICON_SM,
    ICON_XS, PaneResizer, SHELL_INSET, SHELL_VERTICAL_CHROME, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, TAB_STRIP_HEIGHT, TOOLBAR_HEIGHT, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent,
    connection_avatar, connection_env_badge, db_type_badge_for, hairline_v, readonly_badge_for,
    status_beacon, tinted_badge, workspace_toolbar, zql_tool_button,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 命令窗口日志条数上限（环形淘汰最旧条目，防止大脚本日志无限膨胀）。
const MAX_CONSOLE_LOG_ENTRIES: usize = 2_000;
/// `run_script` 连续语句流式日志最小 UI 批刷新间隔（50ms），避免每语句触发 `O(M²)` 重绘。
const CONSOLE_LOG_BATCH_FLUSH: Duration = Duration::from_millis(50);
/// 虚拟滚动每条命令日志的固定高度（px）。
const CONSOLE_LOG_ROW_HEIGHT: f32 = 86.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOnError {
    Stop,
    Continue,
}

#[derive(Clone, Debug)]
pub struct ConsoleLogEntry {
    pub seq: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub elapsed_ms: u64,
    pub ok: bool,
    pub summary: String,
    pub sql_preview: String,
    pub compilation_errors: Vec<CompilationError>,
}

/// Dedicated Command Window tab (`DocumentTabId::CommandWindow`) with `STOP`/`CONTINUE` on-error policy,
/// live statement-by-statement streaming log, line-jump (`located_line`), compilation errors, and cancel.
pub struct CommandConsoleView {
    tab_id: DocumentTabId,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,
    editor_state: Entity<EditorState>,
    on_error: CommandOnError,
    running: bool,
    active_exec_id: Option<String>,
    active_stmt_exec_id: Arc<Mutex<Option<String>>>,
    logs: VecDeque<ConsoleLogEntry>,
    log_scroll_handle: UniformListScrollHandle,
    located_line: Option<usize>,
    editor_split_ratio: f32,
    resizing_split: bool,
    user_resized_empty: bool,
    _subscriptions: Vec<Subscription>,
}

impl CommandConsoleView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tab_id: DocumentTabId,
        connection_id: i64,
        schema_name: Option<String>,
        initial_sql: Option<String>,
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let db_type = app_state
            .read(cx)
            .connection_by_id(connection_id)
            .map(|c| c.db_type);
        let editor_state = cx.new(|cx| {
            let mut st = zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), db_type)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true);
            if let Some(sql) = initial_sql.filter(|s| !s.is_empty()) {
                st = st.default_value(sql);
            }
            st
        });
        let tid_for_sub = tab_id.clone();
        let app_sub = cx.subscribe(&app_state, move |this, _, ev: &WorkbenchEvent, cx| match ev {
            WorkbenchEvent::ActivateTab(id) if id == &tid_for_sub => {
                this.sync_header_dock(cx);
                cx.notify();
            }
            WorkbenchEvent::LanguageChanged(_) => {
                this.sync_header_dock(cx);
                cx.notify();
            }
            WorkbenchEvent::HeaderDockActionClicked(action_id)
                if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id) =>
            {
                match action_id.as_str() {
                    "cmd.run" => this.run_script(cx),
                    "cmd.cancel" => this.cancel_script(cx),
                    "cmd.on_error.stop" => this.set_on_error(CommandOnError::Stop, cx),
                    "cmd.on_error.continue" => this.set_on_error(CommandOnError::Continue, cx),
                    "cmd.clear" => {
                        this.logs.clear();
                        this.located_line = None;
                        this.sync_header_dock(cx);
                        cx.notify();
                    }
                    _ => {}
                }
            }
            _ => {}
        });
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        let view = Self {
            tab_id,
            engine,
            app_state,
            connection_id,
            schema_name,
            editor_state,
            on_error: CommandOnError::Stop,
            running: false,
            active_exec_id: None,
            active_stmt_exec_id: Arc::new(Mutex::new(None)),
            logs: VecDeque::new(),
            log_scroll_handle: UniformListScrollHandle::new(),
            located_line: None,
            editor_split_ratio: 0.45,
            resizing_split: false,
            user_resized_empty: false,
            _subscriptions: vec![app_sub, obs],
        };
        view.sync_header_dock(cx);
        view
    }

    pub fn sql_text(&self, cx: &gpui_kit::App) -> String {
        self.editor_state.read(cx).value().to_string()
    }

    pub fn on_error(&self) -> CommandOnError {
        self.on_error
    }

    pub fn set_on_error(&mut self, next: CommandOnError, cx: &mut Context<Self>) {
        if self.on_error != next {
            self.on_error = next;
            self.sync_header_dock(cx);
            cx.notify();
        }
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        let (is_active, locale) = {
            let s = self.app_state.read(cx);
            (s.active_tab_id.as_ref() == Some(&self.tab_id), s.locale())
        };
        if !is_active {
            return;
        }
        let mut actions = vec![
            HeaderDockAction {
                id: "cmd.on_error".into(),
                label: match self.on_error {
                    CommandOnError::Stop => ConsoleMsg::OnErrorStop.get(locale).into(),
                    CommandOnError::Continue => ConsoleMsg::OnErrorContinue.get(locale).into(),
                },
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "cmd.clear".into(),
                label: ConsoleMsg::ClearLog.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.logs.is_empty(),
            },
        ];
        if self.running {
            actions.push(HeaderDockAction {
                id: "cmd.cancel".into(),
                label: ConsoleMsg::DockStop.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: true,
                disabled: false,
            });
        }
        actions.push(HeaderDockAction {
            id: "cmd.run".into(),
            label: ConsoleMsg::DockRun.get(locale).into(),
            shortcut: None,
            primary: true,
            danger: false,
            disabled: self.running,
        });
        let badge_text = self
            .located_line
            .map(|ln| i18n_console::format_dock_line_badge(ln, locale));
        let badge_tone = if self.running {
            DockBadgeTone::Running
        } else {
            DockBadgeTone::Default
        };
        let mut menus = HashMap::new();
        menus.insert(
            "cmd.on_error".to_string(),
            vec![
                HeaderDockMenuItem::new("cmd.on_error.stop", ConsoleMsg::OnErrorStop.get(locale))
                    .checked(self.on_error == CommandOnError::Stop),
                HeaderDockMenuItem::new(
                    "cmd.on_error.continue",
                    ConsoleMsg::OnErrorContinue.get(locale),
                )
                .checked(self.on_error == CommandOnError::Continue),
            ],
        );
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

    fn run_script(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let script = self.editor_state.read(cx).value().to_string();
        if script.trim().is_empty() {
            return;
        }
        let (db_type, conn_name) = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| (c.db_type, c.name.clone()))
            .unwrap_or_else(|| (zql_core::DbType::Sqlite, format!("conn#{}", self.connection_id)));
        let spans = SqlSplitter::split(&script, db_type, None);
        if spans.is_empty() {
            return;
        }

        let exec_id = format!("cmd-{}", uuid::Uuid::new_v4().simple());
        self.running = true;
        self.active_exec_id = None;
        if let Ok(mut g) = self.active_stmt_exec_id.lock() {
            *g = None;
        }
        self.logs.clear();
        self.sync_header_dock(cx);
        cx.notify();

        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let on_error = self.on_error;
        let active_stmt_slot = self.active_stmt_exec_id.clone();

        cx.spawn(async move |this, cx| {
            let mut ok_count = 0usize;
            let mut fail_count = 0usize;
            let mut prod_confirm: Option<String> = None;
            let mut last_ui_flush = Instant::now();

            for (idx, span) in spans.into_iter().enumerate() {
                let mut stmt_unscoped_confirmed = false;
                let mut attempt = 0usize;

                let entry = loop {
                    let still_running = this.update(cx, |this, _| this.running).unwrap_or(false);
                    if !still_running {
                        break None;
                    }

                    let stmt_exec_id = if attempt == 0 {
                        format!("{exec_id}-{idx}")
                    } else {
                        format!("{exec_id}-{idx}-r{attempt}")
                    };
                    if let Ok(mut g) = active_stmt_slot.lock() {
                        *g = Some(stmt_exec_id.clone());
                    }
                    let _ = this.update(cx, |this, _| {
                        this.active_exec_id = Some(stmt_exec_id.clone());
                    });

                    let t0 = Instant::now();
                    let eng = engine.clone();
                    let req = SqlExecuteRequest {
                        connection_id: conn_id,
                        schema_name: schema.clone(),
                        sql: span.sql.clone(),
                        execution_id: Some(stmt_exec_id),
                        max_rows: Some(200),
                        timeout_secs: Some(60),
                        params: None,
                        production_confirmation: prod_confirm.clone(),
                        unscoped_mutation_confirmed: stmt_unscoped_confirmed,
                        actor: Some("desktop-command".to_string()),
                    };

                    let res = tokio::runtime::Handle::current()
                        .spawn(async move { eng.sql.execute(&req, false).await })
                        .await;
                    let elapsed_ms = t0.elapsed().as_millis() as u64;
                    let preview: String =
                        span.sql.lines().next().unwrap_or("").chars().take(120).collect();

                    let cur_locale = app_state.read_with(cx, |s, _| s.locale());
                    match res {
                        Ok(Ok(sql_res)) => {
                            ok_count += 1;
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: true,
                                summary: i18n_console::format_stmt_success_summary(
                                    sql_res.rows.len(),
                                    sql_res.affected_rows,
                                    cur_locale,
                                ),
                                sql_preview: preview,
                                compilation_errors: sql_res.compilation_errors,
                            });
                        }
                        Ok(Err(err))
                            if err.code == ErrorCode::ProductionConfirmationRequired
                                || err.code == ErrorCode::UnscopedMutationConfirmationRequired =>
                        {
                            let prompt = if err.code == ErrorCode::ProductionConfirmationRequired {
                                ConfirmationPrompt::Production {
                                    connection_name: err
                                        .confirmation_text
                                        .clone()
                                        .unwrap_or_else(|| conn_name.clone()),
                                    action_label: i18n_console::format_confirm_stmt_action(
                                        idx + 1,
                                        cur_locale,
                                    ),
                                    detail: Some(err.message.clone()),
                                }
                            } else {
                                ConfirmationPrompt::UnscopedMutation {
                                    connection_name: conn_name.clone(),
                                    statements: if err.statements.is_empty() {
                                        vec![span.sql.clone()]
                                    } else {
                                        err.statements.clone()
                                    },
                                }
                            };
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            let _ = this.update(cx, |_, cx| {
                                app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                            });
                            if let Ok(Some(confirmed)) = rx.await {
                                if err.code == ErrorCode::ProductionConfirmationRequired {
                                    prod_confirm = Some(confirmed.typed_text);
                                } else {
                                    // Preserve prod_confirm when retrying after unscoped confirmation
                                    stmt_unscoped_confirmed = true;
                                }
                                attempt += 1;
                                continue;
                            }
                            fail_count += 1;
                            let cancel_locale = app_state.read_with(cx, |s, _| s.locale());
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: false,
                                summary: ConsoleMsg::ConfirmCancelledSummary
                                    .get(cancel_locale)
                                    .to_string(),
                                sql_preview: preview,
                                compilation_errors: Vec::new(),
                            });
                        }
                        Ok(Err(err)) => {
                            fail_count += 1;
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: false,
                                summary: format!("[{}] {}", err.code, err.message),
                                sql_preview: preview,
                                compilation_errors: Vec::new(),
                            });
                        }
                        Err(e) => {
                            fail_count += 1;
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: false,
                                summary: i18n_console::format_task_exception(
                                    &e.to_string(),
                                    cur_locale,
                                ),
                                sql_preview: preview,
                                compilation_errors: Vec::new(),
                            });
                        }
                    }
                };

                let Some(entry) = entry else {
                    break;
                };
                let failed = !entry.ok;
                let should_flush_now =
                    failed || last_ui_flush.elapsed() >= CONSOLE_LOG_BATCH_FLUSH;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.logs.len() >= MAX_CONSOLE_LOG_ENTRIES {
                            this.logs.pop_front();
                        }
                        this.logs.push_back(entry);
                        if should_flush_now {
                            cx.notify();
                        }
                        this.running
                    })
                    .unwrap_or(false);
                if should_flush_now {
                    last_ui_flush = Instant::now();
                }
                if !keep_going || (failed && on_error == CommandOnError::Stop) {
                    break;
                }
            }

            if let Ok(mut g) = active_stmt_slot.lock() {
                *g = None;
            }
            let _ = this.update(cx, |this, cx| {
                let done_locale = app_state.read(cx).locale();
                this.running = false;
                this.active_exec_id = None;
                this.sync_header_dock(cx);
                app_state.update(cx, |s, cx| {
                    s.set_status(
                        WorkspaceStatus {
                            kind: if fail_count == 0 {
                                StatusKind::Success
                            } else {
                                StatusKind::Error
                            },
                            text: i18n_console::format_console_finished(
                                ok_count,
                                fail_count,
                                done_locale,
                            ),
                            detail: None,
                        },
                        cx,
                    );
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_script(&mut self, cx: &mut Context<Self>) {
        self.running = false;
        let stmt_id = self
            .active_stmt_exec_id
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .or_else(|| self.active_exec_id.take());
        self.active_exec_id = None;
        if let Some(eid) = stmt_id {
            let engine = self.engine.clone();
            tokio::runtime::Handle::current().spawn(async move {
                let _ = engine.sql.cancel(&eid).await;
            });
        }
        self.sync_header_dock(cx);
        cx.notify();
    }
}

impl Render for CommandConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const EMPTY_LOG_STRIP_HEIGHT: f32 = 88.0;

        let (tokens, locale, conn_opt) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.locale(),
                s.connection_by_id(self.connection_id).cloned(),
            )
        };
        let conn_name = conn_opt
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| ConsoleMsg::TabTitle.get(locale).to_string());
        let viewport = window.viewport_size();
        let viewport_w: f32 = viewport.width.into();
        let viewport_h: f32 = viewport.height.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;
        let inline_toolbar_h = if is_wide { 0.0 } else { TOOLBAR_HEIGHT };
        let top_chrome_h =
            SHELL_INSET + TAB_STRIP_HEIGHT + inline_toolbar_h + BREADCRUMB_HEIGHT;
        let available_h =
            (viewport_h - (SHELL_VERTICAL_CHROME + inline_toolbar_h + BREADCRUMB_HEIGHT)).max(220.0);
        let has_log_output = !self.logs.is_empty() || self.running;
        let compact_clear = viewport_w < 1000.0 || locale == Locale::En;

        let weak_stop = cx.weak_entity();
        let weak_cont = cx.weak_entity();
        let toolbar = workspace_toolbar(&tokens)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .min_w_0()
                    .child(
                        DropdownSelect::new("cmd-on-error-seg")
                            .sm()
                            .locale(locale)
                            .item(
                                DropdownOption::new(
                                    "cmd-err-stop",
                                    ConsoleMsg::OnErrorStop.get(locale),
                                )
                                .selected(self.on_error == CommandOnError::Stop)
                                .on_select(move |_, cx| {
                                    let _ = weak_stop.update(cx, |this, cx| {
                                        this.set_on_error(CommandOnError::Stop, cx);
                                    });
                                }),
                            )
                            .item(
                                DropdownOption::new(
                                    "cmd-err-cont",
                                    ConsoleMsg::OnErrorContinue.get(locale),
                                )
                                .selected(self.on_error == CommandOnError::Continue)
                                .on_select(move |_, cx| {
                                    let _ = weak_cont.update(cx, |this, cx| {
                                        this.set_on_error(CommandOnError::Continue, cx);
                                    });
                                }),
                            ),
                    )
                    .child(hairline_v(14.0, &tokens))
                    .child(
                        zql_tool_button(
                            "cmd-console-clear",
                            IconName::Trash,
                            (!compact_clear).then(|| ConsoleMsg::ClearLog.get(locale).into()),
                        )
                        .tooltip(ConsoleMsg::ClearLog.get(locale))
                        .disabled(self.logs.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.logs.clear();
                            this.located_line = None;
                            this.sync_header_dock(cx);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .flex_shrink_0()
                    .children(self.running.then(|| {
                        Button::new("cmd-console-cancel")
                            .danger()
                            .small()
                            .icon(IconName::Square)
                            .label(ConsoleMsg::DockStop.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_script(cx)))
                    }))
                    .child(
                        Button::new("cmd-console-run")
                            .primary()
                            .small()
                            .icon(IconName::Play)
                            .label(ConsoleMsg::DockRun.get(locale))
                            .tooltip(ConsoleMsg::ToolbarRunScript.get(locale))
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _, _, cx| this.run_script(cx))),
                    ),
            );

        let schema_label = self
            .schema_name
            .clone()
            .unwrap_or_else(|| "default".to_string());
        let mut crumb_left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .min_w_0()
            .overflow_hidden()
            .text_size(px(FONT_SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .child(connection_avatar(
                        conn_opt.as_ref().map(|c| c.db_type),
                        conn_opt.as_ref().map(|c| c.environment),
                        18.0,
                        &tokens,
                    ))
                    .child(
                        div()
                            .truncate()
                            .max_w(px(180.0))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(conn_name),
                    ),
            )
            .child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_disabled))
                    .child("›"),
            )
            .child(
                div()
                    .px(px(SPACE_SM))
                    .py(px(2.0))
                    .rounded(ThemeTokens::radius_md())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_color(ThemeTokens::color(tokens.text))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .child(
                        Icon::new(IconName::Database)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.primary)),
                    )
                    .child(schema_label),
            );
        if let Some(ref conn) = conn_opt {
            crumb_left = crumb_left
                .child(connection_env_badge(conn.environment, &conn.tags, &tokens))
                .children(conn.readonly.then(|| readonly_badge_for(locale, &tokens)))
                .child(db_type_badge_for(conn.db_type, locale, &tokens));
        }

        let mut crumb_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .flex_shrink_0();
        if self.running {
            crumb_right = crumb_right.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(status_beacon(tokens.primary, 12.0, &tokens))
                    .child(tinted_badge(
                        ConsoleMsg::RunningStepByStep.get(locale),
                        tokens.primary,
                        &tokens,
                    )),
            );
        }
        crumb_right = crumb_right.child(match self.on_error {
            CommandOnError::Stop => tinted_badge(
                ConsoleMsg::PolicyStopBadge.get(locale),
                tokens.warning,
                &tokens,
            ),
            CommandOnError::Continue => tinted_badge(
                ConsoleMsg::PolicyContinueBadge.get(locale),
                tokens.code_type,
                &tokens,
            ),
        });
        if let Some(ln) = self.located_line {
            crumb_right = crumb_right.child(tinted_badge(
                i18n_console::format_located_line_badge(ln, locale),
                tokens.primary,
                &tokens,
            ));
        }

        let breadcrumb = div()
            .w_full()
            .h(px(BREADCRUMB_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(crumb_left)
            .child(crumb_right);

        let log_panel = if self.logs.is_empty() {
            div()
                .size_full()
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .child(guide_strip(
                    IconName::Terminal,
                    ConsoleMsg::EmptyLogTitle.get(locale),
                    ConsoleMsg::EmptyLogHint.get(locale),
                    &tokens,
                ))
                .into_any_element()
        } else {
            let log_count = self.logs.len();
            let list = uniform_list(
                "cmd-console-log-scroll",
                log_count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let (tokens, locale) = {
                        let s = this.app_state.read(cx);
                        (s.tokens(), s.locale())
                    };
                    let mono_font = cx.theme().mono_font_family.clone();
                    let hover_fg = ThemeTokens::color(tokens.primary_button_hover());
                    range
                        .filter_map(|ix| this.logs.get(ix))
                        .map(|entry| {
                            let start_ln = entry.start_line;
                            let rail_color = if entry.ok {
                                tokens.success
                            } else {
                                tokens.danger
                            };
                            let row_bg = if entry.ok {
                                ThemeTokens::color(tokens.surface)
                            } else {
                                ThemeTokens::color_alpha(
                                    tokens.danger,
                                    if tokens.mode.is_dark() { 0.09 } else { 0.05 },
                                )
                            };
                            let first_ce = entry.compilation_errors.first().cloned();
                            div()
                                .relative()
                                .h(px(CONSOLE_LOG_ROW_HEIGHT))
                                .pl(px(SPACE_LG + 2.5))
                                .pr(px(SPACE_LG))
                                .py(px(SPACE_SM))
                                .bg(row_bg)
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(px(2.5))
                                        .bg(ThemeTokens::color(rail_color)),
                                )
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
                                                .child(tinted_badge(
                                                    format!("#{}", entry.seq),
                                                    rail_color,
                                                    &tokens,
                                                ))
                                                .child(
                                                    Icon::new(if entry.ok {
                                                        IconName::CircleCheck
                                                    } else {
                                                        IconName::CircleAlert
                                                    })
                                                    .size(px(ICON_SM))
                                                    .flex_shrink_0()
                                                    .text_color(ThemeTokens::color(rail_color)),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(
                                                            if entry.ok {
                                                                tokens.text
                                                            } else {
                                                                tokens.danger
                                                            },
                                                        ))
                                                        .child(entry.summary.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .flex_shrink_0()
                                                .child(tinted_badge(
                                                    format!("{} ms", entry.elapsed_ms),
                                                    if entry.elapsed_ms >= 1000 {
                                                        tokens.warning
                                                    } else {
                                                        tokens.code_type
                                                    },
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "cmd-loc-{}",
                                                            entry.seq
                                                        )))
                                                        .flex_shrink_0()
                                                        .font_family(mono_font.clone())
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(
                                                            tokens.primary,
                                                        ))
                                                        .hover(move |s| s.text_color(hover_fg))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.located_line =
                                                                    Some(start_ln);
                                                                this.sync_header_dock(cx);
                                                                let line_0 =
                                                                    start_ln.saturating_sub(1)
                                                                        as u32;
                                                                this.editor_state.update(
                                                                    cx,
                                                                    |ed, cx| {
                                                                        ed.set_cursor_position(
                                                                            Position::new(
                                                                                line_0, 0,
                                                                            ),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(
                                                            i18n_console::format_jump_line_range(
                                                                entry.start_line,
                                                                entry.end_line,
                                                                locale,
                                                            ),
                                                        ),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(SPACE_SM))
                                        .py(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color(tokens.surface_inset))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(mono_font.clone())
                                                .text_size(px(FONT_SM))
                                                .font_weight(gpui_kit::FontWeight::BOLD)
                                                .text_color(ThemeTokens::color(tokens.primary))
                                                .child("❯"),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .font_family(mono_font.clone())
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .truncate()
                                                .child(entry.sql_preview.clone()),
                                        )
                                        .children(first_ce.map(|ce| {
                                            let err_line = ce.line.max(1) as usize;
                                            let badge = tinted_badge(
                                                format!("L{}:{}", ce.line, ce.position),
                                                tokens.warning,
                                                &tokens,
                                            );
                                            div()
                                                .id(SharedString::from(format!(
                                                    "cmd-ce-{}",
                                                    entry.seq
                                                )))
                                                .flex_shrink_0()
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.located_line = Some(err_line);
                                                        this.sync_header_dock(cx);
                                                        this.editor_state.update(cx, |ed, cx| {
                                                            ed.set_cursor_position(
                                                                Position::new(
                                                                    err_line.saturating_sub(1)
                                                                        as u32,
                                                                    0,
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                        cx.notify();
                                                    },
                                                ))
                                                .child(badge)
                                        })),
                                )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.log_scroll_handle)
            .size_full();

            div()
                .size_full()
                .min_h_0()
                .overflow_hidden()
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .child(list)
                .into_any_element()
        };

        let editor_el = Editor::new(&self.editor_state)
            .h_full()
            .bordered(false)
            .gutter_style(
                GutterStyle::default()
                    .with_line_number_color(ThemeTokens::color(tokens.text_disabled))
                    .with_active_line_number_color(ThemeTokens::color(tokens.primary)),
            );

        let use_compact_empty = !has_log_output && !self.user_resized_empty;
        let editor_px = (available_h * self.editor_split_ratio)
            .clamp(120.0, (available_h - 100.0).max(120.0));

        let mut root = div()
            .id("cmd-console-root")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing_split {
                    let y: f32 = ev.position.y.into();
                    let rel = (y - top_chrome_h) / available_h;
                    this.editor_split_ratio = rel.clamp(0.20, 0.85);
                    this.user_resized_empty = true;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_split {
                        this.resizing_split = false;
                        cx.notify();
                    }
                }),
            );
        if !is_wide {
            root = root.child(toolbar);
        }
        root = root.child(breadcrumb);

        if use_compact_empty {
            root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(editor_el),
            )
            .child(PaneResizer::horizontal_state(
                "cmd-console-split-resizer",
                &tokens,
                self.resizing_split,
                cx.listener(|this, _, _, cx| {
                    this.resizing_split = true;
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .h(px(EMPTY_LOG_STRIP_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(log_panel),
            )
        } else {
            root.child(
                div()
                    .h(px(editor_px))
                    .w_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(editor_el),
            )
            .child(PaneResizer::horizontal_state(
                "cmd-console-split-resizer",
                &tokens,
                self.resizing_split,
                cx.listener(|this, _, _, cx| {
                    this.resizing_split = true;
                    cx.notify();
                }),
            ))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(log_panel))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, base::Root, px, size, test::TestWindowExt as _};
    use zql_dialects::DialectRegistry;
    use zql_store::Store;

    #[gpui_kit::test]
    fn command_console_syncs_on_error_dropdown_between_wide_dock_and_narrow_toolbar(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let engine = Arc::new(EngineHub::new(
            Arc::new(Store::open_in_memory("cmd-console-on-error-test").unwrap()),
            Arc::new(DialectRegistry::default()),
        ));
        let tab_id = DocumentTabId::CommandWindow("cmd-policy-sync".into());
        let mut cmd_slot = None;
        let mut state_slot = None;

        let window = cx.open_window(size(px(960.), px(620.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.active_tab_id = Some(tab_id.clone());
                s
            });
            let cmd = cx.new(|cx| {
                CommandConsoleView::new(
                    tab_id.clone(),
                    1,
                    Some("main".into()),
                    Some("SELECT 1;".into()),
                    engine.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            cmd_slot = Some(cmd.clone());
            state_slot = Some(state);
            Root::new(cmd, window, cx)
        });
        let cmd = cmd_slot.unwrap();
        let state = state_slot.unwrap();

        // Initial state: Stop on Error, wide dock menu has 2 explicit items with checked marker
        cx.update(|cx| {
            assert_eq!(cmd.read(cx).on_error(), CommandOnError::Stop);
            let s = state.read(cx);
            let items = s
                .header_dock_menus
                .get("cmd.on_error")
                .expect("宽屏 HeaderDock 必须挂载 cmd.on_error 下拉菜单");
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].id, "cmd.on_error.stop");
            assert!(items[0].checked);
            assert_eq!(items[1].id, "cmd.on_error.continue");
            assert!(!items[1].checked);
        });

        // Wide dock menu explicit selection -> Continue
        cx.update(|cx| {
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                    "cmd.on_error.continue".into(),
                ));
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cmd.read(cx).on_error(), CommandOnError::Continue);
            let s = state.read(cx);
            let items = s.header_dock_menus.get("cmd.on_error").unwrap();
            assert!(!items[0].checked);
            assert!(items[1].checked);
        });

        // Repeated Continue is idempotent (no blind toggle!)
        cx.update(|cx| {
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::HeaderDockActionClicked(
                    "cmd.on_error.continue".into(),
                ));
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cmd.read(cx).on_error(), CommandOnError::Continue);
        });

        // Narrow toolbar render + explicit switch back to Stop
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
            cmd.update(cx, |c, cx| c.set_on_error(CommandOnError::Stop, cx));
            window.render_frame(cx);
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cmd.read(cx).on_error(), CommandOnError::Stop);
            let s = state.read(cx);
            let items = s.header_dock_menus.get("cmd.on_error").unwrap();
            assert!(items[0].checked);
            assert!(!items[1].checked);
        });
    }
}
