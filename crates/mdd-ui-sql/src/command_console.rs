use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Position},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use mdd_core::{CompilationError, ErrorCode, StatusKind, WorkspaceStatus};
use mdd_dialects::SqlSplitter;
use mdd_engine::{EngineHub, SqlExecuteRequest};
use mdd_ui_shell::{AppState, ConfirmationPrompt, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens};
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,
    editor_state: Entity<EditorState>,
    on_error: CommandOnError,
    running: bool,
    active_exec_id: Option<String>,
    active_stmt_exec_id: Arc<Mutex<Option<String>>>,
    logs: Vec<ConsoleLogEntry>,
    located_line: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl CommandConsoleView {
    pub fn new(
        connection_id: i64,
        schema_name: Option<String>,
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor_state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
        });
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            connection_id,
            schema_name,
            editor_state,
            on_error: CommandOnError::Stop,
            running: false,
            active_exec_id: None,
            active_stmt_exec_id: Arc::new(Mutex::new(None)),
            logs: Vec::new(),
            located_line: None,
            _subscriptions: vec![obs],
        }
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
            .unwrap_or_else(|| (mdd_core::DbType::Sqlite, format!("conn#{}", self.connection_id)));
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

                    match res {
                        Ok(Ok(sql_res)) => {
                            ok_count += 1;
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: true,
                                summary: format!(
                                    "成功 · {} 行结果 / {} 行受影响",
                                    sql_res.rows.len(),
                                    sql_res.affected_rows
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
                                    action_label: format!("命令窗口执行第 {} 条语句", idx + 1),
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
                            break Some(ConsoleLogEntry {
                                seq: idx + 1,
                                start_line: span.start_line,
                                end_line: span.end_line,
                                elapsed_ms,
                                ok: false,
                                summary: "已取消安全确认，停止执行".to_string(),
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
                                summary: format!("任务异常: {e}"),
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
                let keep_going = this
                    .update(cx, |this, cx| {
                        this.logs.push(entry);
                        cx.notify();
                        this.running
                    })
                    .unwrap_or(false);
                if !keep_going || (failed && on_error == CommandOnError::Stop) {
                    break;
                }
            }

            if let Ok(mut g) = active_stmt_slot.lock() {
                *g = None;
            }
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                this.active_exec_id = None;
                app_state.update(cx, |s, cx| {
                    s.set_status(
                        WorkspaceStatus {
                            kind: if fail_count == 0 {
                                StatusKind::Success
                            } else {
                                StatusKind::Error
                            },
                            text: format!(
                                "命令窗口执行完成：成功 {ok_count} 条，失败 {fail_count} 条"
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
        cx.notify();
    }
}

impl Render for CommandConsoleView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();

        let toolbar = div()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("cmd-console-run")
                            .primary()
                            .small()
                            .icon(IconName::Play)
                            .label("执行脚本")
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _, _, cx| this.run_script(cx))),
                    )
                    .children(self.running.then(|| {
                        Button::new("cmd-console-cancel")
                            .danger()
                            .small()
                            .icon(IconName::Square)
                            .label("停止")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_script(cx)))
                    }))
                    .child(
                        Button::new("cmd-on-error-toggle")
                            .ghost()
                            .small()
                            .label(match self.on_error {
                                CommandOnError::Stop => "出错策略: 遇错停止 (STOP)",
                                CommandOnError::Continue => "出错策略: 继续执行 (CONTINUE)",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.on_error = match this.on_error {
                                    CommandOnError::Stop => CommandOnError::Continue,
                                    CommandOnError::Continue => CommandOnError::Stop,
                                };
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(self.located_line.map(|ln| {
                        div()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.primary))
                            .child(format!("已定位到第 {ln} 行"))
                    }))
                    .child(
                        Button::new("cmd-console-clear")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Trash)
                            .label("清空日志")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.logs.clear();
                                cx.notify();
                            })),
                    ),
            );

        let log_panel = if self.logs.is_empty() {
            PanelEmpty::render(
                IconName::Terminal,
                "命令窗口日志为空",
                Some("输入多条 SQL 语句并点击「执行脚本」实时查看逐条输出".into()),
                &tokens,
            )
            .into_any_element()
        } else {
            div()
                .id("cmd-console-log-scroll")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .children(self.logs.iter().map(|entry| {
                            let start_ln = entry.start_line;
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color(if entry.ok {
                                    tokens.border_subtle
                                } else {
                                    tokens.danger
                                }))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    Icon::new(if entry.ok {
                                                        IconName::CircleCheck
                                                    } else {
                                                        IconName::CircleAlert
                                                    })
                                                    .size(px(12.0))
                                                    .text_color(ThemeTokens::color(if entry.ok {
                                                        tokens.success
                                                    } else {
                                                        tokens.danger
                                                    })),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(if entry.ok {
                                                            tokens.text
                                                        } else {
                                                            tokens.danger
                                                        }))
                                                        .child(format!(
                                                            "#{} {} ({} ms)",
                                                            entry.seq, entry.summary, entry.elapsed_ms
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "cmd-loc-{}",
                                                    entry.seq
                                                )))
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.primary))
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.located_line = Some(start_ln);
                                                        let line_0 =
                                                            start_ln.saturating_sub(1) as u32;
                                                        this.editor_state.update(cx, |ed, cx| {
                                                            ed.set_cursor_position(
                                                                Position::new(line_0, 0),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(format!(
                                                    "定位 行 {}-{}",
                                                    entry.start_line, entry.end_line
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(entry.sql_preview.clone()),
                                )
                                .children(entry.compilation_errors.iter().map(|ce| {
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(format!(
                                            "编译错误 (行 {}:{}): {}",
                                            ce.line, ce.position, ce.text
                                        ))
                                }))
                        })),
                )
                .into_any_element()
        };

        div()
            .size_full()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div()
                    .h(px(240.0))
                    .w_full()
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .child(Editor::new(&self.editor_state).h_full().bordered(false)),
            )
            .child(div().flex_1().min_h_0().w_full().child(log_panel))
    }
}
