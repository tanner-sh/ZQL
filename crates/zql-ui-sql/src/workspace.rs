use crate::{
    drawers::{
        SqlFileCancelHook, SqlFileExecutionDrawer, SqlFileSubmitHook, SqlHistoryDrawer,
        SqlSnippetDrawer,
    },
    editor::SqlEditorView,
    export_modal::SqlExportModal,
    i18n::{ConsoleMsg, WorkspaceMsg, workspace as i18n_ws},
    params_modal::SqlParameterModal,
    result_grid::ResultGridView,
    style::{emit_dock_action, keycap},
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        separator::Separator,
    },
    div, px,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use zql_core::i18n::Locale;
use zql_core::{
    CellValue, DbType, ErrorCode, ScriptEofAction, ScriptTransactionMode, StatusKind, TableQuery,
    WorkspaceStatus,
};
use zql_dialects::{DetailedStatementKind, SqlClassifier, SqlParameters, SqlSplitter};
use zql_engine::{
    EngineHub, SqlExecuteRequest, SqlPageRequest, SqlScriptRequest, SqlTransactionInfo,
};
use zql_ui_shell::{
    ActiveTxStatus, AppState, CONTROL_SM, CaseTransform, ConfirmationPrompt, DockBadgeTone,
    DocumentTab, DocumentTabId, FONT_MD, FONT_SM, FOOTER_BAR_HEIGHT, HeaderDockAction,
    HeaderDockState, ICON_SM, MoveLineDirection, PaneResizer, SHELL_INSET, SHELL_VERTICAL_CHROME,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, TAB_STRIP_HEIGHT, TOOLBAR_HEIGHT, ThemeTokens,
    WIDE_DOCK_BREAKPOINT, WorkbenchEvent, elapsed_accent, hairline_v,
    shortcuts::{ExecuteScript, ExecuteSql, FormatSql},
    status_beacon, status_dot, tinted_badge, workspace_footer_bar, workspace_toolbar,
    zql_icon_button, zql_tool_button,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultsPaneMode {
    Normal,
    Collapsed,
    Maximized,
}

fn delimiter_code(delim: Option<&str>) -> &'static str {
    match delim {
        Some(";") => "semicolon",
        Some("GO") => "go",
        Some("/") => "slash",
        _ => "auto",
    }
}

/// Detect whether a single-statement (or multi-statement batch) SQL string contains any DDL
/// statement that mutates schema metadata, so `ExecOutcome::Single` emits `MetadataInvalidated`
/// symmetrically with `ExecOutcome::Script`.
pub(crate) fn sql_contains_ddl(sql: &str, db_type: DbType, delimiter: Option<&str>) -> bool {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return false;
    }
    let spans = SqlSplitter::split(trimmed, db_type, delimiter);
    if spans.is_empty() {
        return SqlClassifier::classify(trimmed, db_type).detailed_kind
            == DetailedStatementKind::Ddl;
    }
    spans.iter().any(|span| {
        SqlClassifier::classify(&span.sql, db_type).detailed_kind == DetailedStatementKind::Ddl
    })
}

const MANUAL_TX_PENDING_OUTCOME: &str = "MANUAL_TX_OPEN";

fn is_tx_invalidated_error(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::TransactionNotFound | ErrorCode::TransactionNotOwned
    )
}

fn script_status(
    status: &str,
    statements: &[zql_engine::SqlStatementResult],
    elapsed_ms: u64,
    transaction_outcome: Option<&str>,
    locale: Locale,
) -> WorkspaceStatus {
    let successful = statements.iter().filter(|s| s.status == "SUCCESS").count();
    let failure = statements.iter().find(|s| s.status != "SUCCESS");
    let tx = match transaction_outcome {
        Some("ROLLED_BACK") => WorkspaceMsg::TxOutcomeRolledBack.get(locale),
        Some("COMMITTED") => WorkspaceMsg::TxOutcomeCommitted.get(locale),
        Some(MANUAL_TX_PENDING_OUTCOME) => WorkspaceMsg::TxOutcomeManualPending.get(locale),
        Some(other) => other,
        None => WorkspaceMsg::TxOutcomeAutocommit.get(locale),
    };
    if status.eq_ignore_ascii_case("CANCELLED") {
        let summary = WorkspaceMsg::SqlCancelledStatus.get(locale);
        return WorkspaceStatus {
            kind: StatusKind::Info,
            text: i18n_ws::format_script_status_text(summary, successful, tx, elapsed_ms, locale),
            detail: None,
        };
    }
    let ok = status == "SUCCESS" && failure.is_none();
    let summary = match failure {
        Some(stmt) => i18n_ws::format_script_stmt_failed(stmt.index + 1, stmt.start_line, locale),
        None if ok => WorkspaceMsg::ScriptCompleted.get(locale).into(),
        None => i18n_ws::format_script_incomplete(status, locale),
    };
    WorkspaceStatus {
        kind: if ok {
            StatusKind::Success
        } else {
            StatusKind::Error
        },
        text: i18n_ws::format_script_status_text(&summary, successful, tx, elapsed_ms, locale),
        detail: failure.and_then(|stmt| stmt.error.clone()),
    }
}

#[derive(Default)]
struct ExecutionState {
    id: Option<String>,
    cancelling: bool,
}

impl ExecutionState {
    fn start(&mut self) -> String {
        let id = format!("sql-{}", uuid::Uuid::new_v4().simple());
        self.id = Some(id.clone());
        self.cancelling = false;
        id
    }

    fn cancel(&mut self) -> Option<String> {
        if self.cancelling {
            return None;
        }
        let id = self.id.clone()?;
        self.cancelling = true;
        Some(id)
    }

    fn complete(&mut self, id: &str) -> bool {
        if self.id.as_deref() != Some(id) {
            return false;
        }
        *self = Self::default();
        true
    }
}

/// Complete SQL Workbench view bound to a `DocumentTabId::Sql`:
/// combines `SqlEditorView`, `ResultGridView` (Grid / Chart / Explain / ScriptLog),
/// manual transaction controls, `:param` modal, Production/Unscoped confirmation gates,
/// 6-format Export modal, and History / Snippet / Large SQL File drawers.
pub struct SqlWorkspaceView {
    pub tab_id: DocumentTabId,
    pub connection_id: i64,
    pub execution_schema: Option<String>,
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,

    pub editor: Entity<SqlEditorView>,
    pub results: Entity<ResultGridView>,
    pub param_modal: Option<Entity<SqlParameterModal>>,
    pub export_modal: Option<Entity<SqlExportModal>>,
    pub history_drawer: Option<Entity<SqlHistoryDrawer>>,
    pub snippet_drawer: Option<Entity<SqlSnippetDrawer>>,
    pub file_drawer: Option<Entity<SqlFileExecutionDrawer>>,
    on_submit_file: Option<SqlFileSubmitHook>,
    on_cancel_file: Option<SqlFileCancelHook>,

    pub results_mode: ResultsPaneMode,
    pub page_size: usize,
    pub editor_split_ratio: f32,
    resizing_split: bool,
    user_resized_empty: bool,
    pub running: bool,
    execution: ExecutionState,
    close_requested: bool,
    pub started_at: Option<Instant>,
    pub active_tx: Option<SqlTransactionInfo>,
    /// Connection & schema locked to the currently displayed result set (`P1-4`, `UI-06`, `UI-07`).
    /// Pagination, pushdown filtering, reload, and export strictly bind to this origin even if the
    /// user switches the editor's active schema afterwards.
    pub result_connection_id: Option<i64>,
    pub result_execution_schema: Option<String>,
    pub last_executed_sql: String,
    pub last_params: HashMap<String, CellValue>,
    _subscriptions: Vec<Subscription>,
}

impl SqlWorkspaceView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tab_id: DocumentTabId,
        connection_id: i64,
        execution_schema: Option<String>,
        initial_sql: Option<String>,
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_page_size = app_state.read(cx).sql_page_size.clamp(1, 10_000);
        let editor = cx.new(|cx| {
            SqlEditorView::new(
                connection_id,
                execution_schema.clone(),
                engine.clone(),
                app_state.clone(),
                initial_sql,
                window,
                cx,
            )
            .with_tab_id(tab_id.clone())
        });
        let results = cx.new(|cx| {
            ResultGridView::new(engine.clone(), app_state.clone(), window, cx)
                .with_tab_id(tab_id.clone())
        });

        // Wire ResultGrid Retry / Reload / Page (with pushdown TableQuery) / PageSize / Export callbacks
        let this_weak = cx.weak_entity();
        results.update(cx, |r, _| {
            r.configured_page_size = initial_page_size;
            let w1 = this_weak.clone();
            r.on_retry = Some(Arc::new(move |window, cx| {
                let workspace = w1.clone();
                window.defer(cx, move |window, cx| {
                    let _ =
                        workspace.update(cx, |this, cx| this.trigger_execute(false, window, cx));
                });
            }));
            let w_reload = this_weak.clone();
            r.on_reload_result = Some(Arc::new(move |_window, cx| {
                let workspace = w_reload.clone();
                cx.defer(move |cx| {
                    let _ = workspace.update(cx, |this, cx| this.reload_active_result(cx));
                });
            }));
            let w2 = this_weak.clone();
            r.on_page = Some(Arc::new(move |offset, query, _window, cx| {
                let workspace = w2.clone();
                cx.defer(move |cx| {
                    let _ = workspace.update(cx, |this, cx| this.load_page(offset, query, cx));
                });
            }));
            let w_psz = this_weak.clone();
            r.on_page_size_change = Some(Arc::new(move |new_size, _window, cx| {
                let workspace = w_psz.clone();
                cx.defer(move |cx| {
                    let _ = workspace.update(cx, |this, cx| this.set_page_size(new_size, cx));
                });
            }));
            let w3 = this_weak.clone();
            r.on_export = Some(Arc::new(move |window, cx| {
                let workspace = w3.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |this, cx| this.open_export_modal(window, cx));
                });
            }));
            let w4 = this_weak.clone();
            r.on_pane_mode = Some(Rc::new(move |mode, _window, cx| {
                let _ = w4.update(cx, |this, cx| this.set_results_mode(mode, cx));
            }));
        });

        let w_snip = this_weak.clone();
        editor.update(cx, |ed, _| {
            ed.on_save_snippet = Some(Rc::new(move |sql, window, cx| {
                let _ = w_snip.update(cx, |this, cx| {
                    let cid = Some(this.connection_id);
                    this.ensure_snippet_drawer(window, cx).update(cx, |d, cx| {
                        d.open_with_sql_for_connection(cid, sql, window, cx);
                    });
                });
            }));
        });

        let tid_for_sub = tab_id.clone();
        let app_sub = cx.subscribe_in(
            &app_state,
            window,
            move |this, _, ev: &WorkbenchEvent, window, cx| {
                match ev {
                    WorkbenchEvent::SelectTabSchema { tab_id, schema }
                        if tab_id == &tid_for_sub =>
                    {
                        if this.active_tx.is_some() || this.running {
                            // Lock execution schema while a manual transaction is open
                            let locked = this.execution_schema.clone();
                            let tid = this.tab_id.clone();
                            this.app_state.update(cx, |s, cx| {
                                let locale = s.locale();
                                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == tid) {
                                    tab.execution_schema = locked;
                                }
                                s.set_status(
                                    WorkspaceStatus {
                                        kind: StatusKind::Error,
                                        text: WorkspaceMsg::CannotSwitchSchemaBusy
                                            .get(locale)
                                            .to_string(),
                                        detail: None,
                                    },
                                    cx,
                                );
                            });
                        } else {
                            this.execution_schema = schema.clone();
                            let sc = schema.clone();
                            this.editor
                                .update(cx, |ed, cx| ed.set_execution_schema(sc, cx));
                        }
                        cx.notify();
                    }
                    WorkbenchEvent::SelectTabConnection {
                        tab_id,
                        connection_id,
                        schema,
                    } if tab_id == &tid_for_sub => {
                        if this.active_tx.is_some() || this.running {
                            let locked_cid = this.connection_id;
                            let locked_sc = this.execution_schema.clone();
                            let tid = this.tab_id.clone();
                            this.app_state.update(cx, |s, cx| {
                                let locale = s.locale();
                                if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == tid) {
                                    tab.connection_id = locked_cid;
                                    tab.execution_schema = locked_sc;
                                }
                                s.set_status(
                                    WorkspaceStatus {
                                        kind: StatusKind::Error,
                                        text: WorkspaceMsg::CannotSwitchConnBusy
                                            .get(locale)
                                            .to_string(),
                                        detail: None,
                                    },
                                    cx,
                                );
                            });
                        } else {
                            let conn_changed = this.connection_id != *connection_id;
                            this.connection_id = *connection_id;
                            this.execution_schema = schema.clone();
                            let cid = *connection_id;
                            let sc = schema.clone();
                            if conn_changed {
                                this.last_executed_sql.clear();
                                this.last_params.clear();
                                this.result_connection_id = None;
                                this.result_execution_schema = None;
                                this.results.update(cx, |r, cx| r.clear_results(cx));
                                let tid = this.tab_id.clone();
                                this.app_state
                                    .update(cx, |s, cx| s.clear_tab_status(&tid, cx));
                            }
                            if let Some(ref drawer) = this.snippet_drawer {
                                drawer.update(cx, |d, _| d.set_connection_id(Some(cid)));
                            }
                            this.editor
                                .update(cx, |ed, cx| ed.set_connection(cid, sc, cx));
                            this.sync_header_dock(cx);
                            this.sync_status_bar_tx(cx);
                        }
                        cx.notify();
                    }
                    WorkbenchEvent::ActivateTab(id) if id == &tid_for_sub => {
                        this.sync_header_dock(cx);
                        this.sync_status_bar_tx(cx);
                        this.editor.update(cx, |ed, cx| {
                            ed.on_tab_activated(cx);
                            ed.sync_cursor_to_status_bar(cx);
                        });
                        cx.notify();
                    }
                    WorkbenchEvent::CloseTab(id) if id == &tid_for_sub => {
                        this.close_all_local_overlays(cx);
                        if this.running {
                            this.cancel_execution(cx);
                        }
                        if let Some(tx) = this.active_tx.take() {
                            this.sync_status_bar_tx(cx);
                            if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
                                let eng = this.engine.clone();
                                rt_handle.spawn(async move {
                                    let _ =
                                        eng.sql.finish_transaction(&tx.id, false, "desktop").await;
                                });
                            }
                        }
                        let tid = this.tab_id.clone();
                        this.app_state.update(cx, |s, _| {
                            s.clear_tab_running_guards(&tid);
                        });
                    }
                    WorkbenchEvent::LanguageChanged(_) => {
                        this.sync_header_dock(cx);
                        cx.notify();
                    }
                    WorkbenchEvent::HeaderDockActionClicked(action_id)
                        if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id) =>
                    {
                        match action_id.as_str() {
                            "sql.run" => this.trigger_execute(false, window, cx),
                            "sql.script" => this.trigger_execute(true, window, cx),
                            "sql.explain" => this.trigger_explain(cx),
                            "sql.format" => this.format_sql(window, cx),
                            "sql.cancel" => this.cancel_execution(cx),
                            "sql.history" => this.open_history(window, cx),
                            "sql.snippets" => this.open_snippets(window, cx),
                            "sql.files" => this.open_files(window, cx),
                            "sql.cmd_window" => {
                                let cid = this.connection_id;
                                let sc = this.execution_schema.clone();
                                let sql = this.editor.read(cx).selected_or_all_sql(cx);
                                let locale = this.app_state.read(cx).locale();
                                let tab = DocumentTab {
                                    id: DocumentTabId::CommandWindow(format!(
                                        "cmd-{}",
                                        uuid::Uuid::new_v4().simple()
                                    )),
                                    title: ConsoleMsg::TabTitle.get(locale).to_string(),
                                    connection_id: cid,
                                    execution_schema: sc,
                                    dirty: false,
                                    initial_sql: (!sql.trim().is_empty()).then(|| Arc::from(sql)),
                                };
                                this.app_state
                                    .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                            }
                            "sql.tx.begin" => this.begin_tx(cx),
                            "sql.tx.commit" => this.finish_tx(true, cx),
                            "sql.tx.rollback" => this.finish_tx(false, cx),
                            "sql.delim.auto" => {
                                this.editor.update(cx, |ed, cx| ed.set_delimiter(None, cx));
                                this.sync_header_dock(cx);
                            }
                            "sql.delim.semicolon" => {
                                this.editor
                                    .update(cx, |ed, cx| ed.set_delimiter(Some(";".into()), cx));
                                this.sync_header_dock(cx);
                            }
                            "sql.delim.go" => {
                                this.editor
                                    .update(cx, |ed, cx| ed.set_delimiter(Some("GO".into()), cx));
                                this.sync_header_dock(cx);
                            }
                            "sql.delim.slash" => {
                                this.editor
                                    .update(cx, |ed, cx| ed.set_delimiter(Some("/".into()), cx));
                                this.sync_header_dock(cx);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            },
        );

        // 缓冲区立即同步，工作台合并短时间内的磁盘写入；非文本变更（悬停、计时、弹窗）不触发重提取。
        let editor_tab_id = tab_id.clone();
        let editor_state = app_state.clone();
        let last_rev = std::cell::Cell::new(editor.read(cx).buffer_revision());
        let editor_obs = cx.observe(&editor, move |_, editor, cx| {
            let ed = editor.read(cx);
            let rev = ed.buffer_revision();
            if rev == last_rev.get() {
                return;
            }
            last_rev.set(rev);
            let sql = ed.sql_text(cx);
            editor_state.update(cx, |state, cx| {
                state.update_sql_tab_content(&editor_tab_id, sql, cx);
            });
        });

        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        let view = Self {
            tab_id,
            connection_id,
            execution_schema,
            engine,
            app_state,
            editor,
            results,
            param_modal: None,
            export_modal: None,
            history_drawer: None,
            snippet_drawer: None,
            file_drawer: None,
            on_submit_file: None,
            on_cancel_file: None,
            results_mode: ResultsPaneMode::Normal,
            page_size: initial_page_size,
            editor_split_ratio: 0.46,
            resizing_split: false,
            user_resized_empty: false,
            running: false,
            execution: ExecutionState::default(),
            close_requested: false,
            started_at: None,
            active_tx: None,
            result_connection_id: None,
            result_execution_schema: None,
            last_executed_sql: String::new(),
            last_params: HashMap::new(),
            _subscriptions: vec![app_sub, editor_obs, app_obs],
        };
        view.sync_header_dock(cx);
        view
    }

    pub fn set_results_mode(&mut self, mode: ResultsPaneMode, cx: &mut Context<Self>) {
        self.results_mode = mode;
        self.results.update(cx, |r, cx| {
            r.pane_mode = mode;
            cx.notify();
        });
        cx.notify();
    }

    pub fn set_page_size(&mut self, new_size: usize, cx: &mut Context<Self>) {
        let clamped = new_size.clamp(1, 10_000);
        self.page_size = clamped;
        self.results.update(cx, |r, cx| {
            r.configured_page_size = clamped;
            cx.notify();
        });
        self.app_state
            .update(cx, |s, cx| s.set_sql_page_size(clamped, cx));
        let (is_pageable, push_query) = {
            let r = self.results.read(cx);
            (
                r.active_result().is_some_and(|res| res.pageable),
                r.current_pushdown_query(cx),
            )
        };
        if is_pageable && !self.running {
            self.load_page(0, push_query, cx);
        } else {
            let tid = self.tab_id.clone();
            self.app_state.update(cx, |s, cx| {
                let locale = s.locale();
                s.set_tab_status(
                    &tid,
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: i18n_ws::format_page_size_updated(clamped, locale),
                        detail: None,
                    },
                    cx,
                );
            });
        }
        cx.notify();
    }

    pub fn current_sql(&self, cx: &gpui_kit::App) -> String {
        self.editor.read(cx).sql_text(cx)
    }

    /// 估算本 SQL 工作区内存中持有的结果集总字节数（供工作台跨标签页 LRU 内存治理使用）。
    pub fn estimated_result_memory_bytes(&self, cx: &gpui_kit::App) -> usize {
        self.results.read(cx).estimated_memory_bytes()
    }

    /// 判断本工作区结果集是否可安全淘汰（无进行中查询、无未提交行内编辑）。
    pub fn can_evict_results(&self, cx: &gpui_kit::App) -> bool {
        !self.running && self.results.read(cx).can_evict_results(cx)
    }

    /// 释放本非活跃工作区内存中持有的结果集（纯内存裁剪、零落盘），返回释放的估算字节数。
    pub fn evict_results_for_memory(&mut self, cx: &mut Context<Self>) -> usize {
        if self.running {
            return 0;
        }
        self.results
            .update(cx, |grid, cx| grid.evict_results_for_memory(cx))
    }

    pub fn append_text_to_editor(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .update(cx, |ed, cx| ed.append_text_at_cursor(text, window, cx));
    }

    fn sync_status_bar_tx(&self, cx: &mut Context<Self>) {
        if self.app_state.read(cx).active_tab_id.as_ref() != Some(&self.tab_id) {
            return;
        }
        let badge = self.active_tx.as_ref().map(|tx| ActiveTxStatus {
            connection_id: self.connection_id,
            statement_count: tx.statement_count,
            schema_name: tx.schema_name.clone(),
        });
        self.app_state
            .update(cx, |s, cx| s.set_active_tx_badge(badge, cx));
    }

    fn db_type(&self, cx: &gpui_kit::App) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite)
    }

    fn is_connection_readonly(&self, cx: &gpui_kit::App) -> bool {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .is_some_and(|c| c.readonly)
    }

    pub fn has_local_overlay_open(&self, cx: &gpui_kit::App) -> bool {
        self.param_modal
            .as_ref()
            .is_some_and(|m| m.read(cx).is_open())
            || self
                .export_modal
                .as_ref()
                .is_some_and(|m| m.read(cx).is_open())
            || self
                .history_drawer
                .as_ref()
                .is_some_and(|d| d.read(cx).is_open())
            || self
                .snippet_drawer
                .as_ref()
                .is_some_and(|d| d.read(cx).is_open())
            || self
                .file_drawer
                .as_ref()
                .is_some_and(|d| d.read(cx).is_open())
            || self.results.read(cx).has_open_modal()
    }

    pub fn is_blocked_by_overlay(&self, cx: &gpui_kit::App) -> bool {
        self.app_state.read(cx).has_blocking_overlay() || self.has_local_overlay_open(cx)
    }

    fn close_all_local_overlays(&mut self, cx: &mut Context<Self>) {
        if let Some(ref m) = self.param_modal {
            m.update(cx, |m, cx| m.close(cx));
        }
        if let Some(ref m) = self.export_modal {
            m.update(cx, |m, cx| m.close(cx));
        }
        if let Some(ref d) = self.history_drawer {
            d.update(cx, |d, cx| d.close(cx));
        }
        if let Some(ref d) = self.snippet_drawer {
            d.update(cx, |d, cx| d.close(cx));
        }
        if let Some(ref d) = self.file_drawer {
            d.update(cx, |d, cx| d.close(cx));
        }
        self.results.update(cx, |r, cx| r.close_modals(cx));
    }

    fn sync_editor_runtime_state(&self, cx: &mut Context<Self>) {
        let running_at = self.running.then_some(self.started_at).flatten();
        let tx_locked = self.active_tx.is_some();
        self.editor
            .update(cx, |ed, cx| ed.set_runtime_state(running_at, tx_locked, cx));
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        self.sync_editor_runtime_state(cx);
        let (is_active, locale, readonly) = {
            let s = self.app_state.read(cx);
            (
                s.active_tab_id.as_ref() == Some(&self.tab_id),
                s.locale(),
                s.connection_by_id(self.connection_id)
                    .is_some_and(|c| c.readonly),
            )
        };
        if !is_active {
            return;
        }
        let delim_code = delimiter_code(self.editor.read(cx).delimiter.as_deref());
        // Exact ZQL docked SQL action order:
        // `Format ⌘⇧F` | `History` | `Snippets` | `EXPLAIN` | `Manual Tx` (hidden while one is open) | `[Cancel]` | `[▶ Run ⌘↵ | ▾]`
        let mut actions = vec![
            HeaderDockAction {
                id: "sql.format".into(),
                label: WorkspaceMsg::DockFormat.get(locale).into(),
                shortcut: Some("⌘⇧F".into()),
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "sql.history".into(),
                label: WorkspaceMsg::DockHistory.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "sql.snippets".into(),
                label: WorkspaceMsg::DockSnippets.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "sql.explain".into(),
                label: WorkspaceMsg::DockExplain.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.running,
            },
        ];

        // While a manual transaction is open, commit / rollback live only in the workspace banner so
        // the two outcomes always appear once, side by side and fully labelled.
        if self.active_tx.is_none() {
            actions.push(HeaderDockAction {
                id: "sql.tx.begin".into(),
                label: WorkspaceMsg::DockManualTx.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.running || readonly,
            });
        }

        if self.execution.id.is_some() {
            actions.push(HeaderDockAction {
                id: "sql.cancel".into(),
                label: if self.execution.cancelling {
                    WorkspaceMsg::DockCancelling.get(locale)
                } else {
                    WorkspaceMsg::DockCancel.get(locale)
                }
                .into(),
                shortcut: None,
                primary: false,
                danger: true,
                disabled: self.execution.cancelling,
            });
        }

        actions.push(HeaderDockAction {
            id: "sql.run".into(),
            label: WorkspaceMsg::DockRun.get(locale).into(),
            shortcut: Some("⌘↵".into()),
            primary: true,
            danger: false,
            disabled: self.running,
        });

        let running_secs = self
            .running
            .then_some(self.started_at)
            .flatten()
            .map(|t| t.elapsed().as_secs_f32());
        let badge_text = running_secs.map(|secs| i18n_ws::format_dock_running(secs, locale));
        let badge_tone = if running_secs.is_some() {
            DockBadgeTone::Running
        } else {
            DockBadgeTone::Default
        };

        self.app_state.update(cx, |s, cx| {
            s.set_active_sql_delimiter(delim_code, cx);
            s.set_header_dock_with_tone(
                HeaderDockState {
                    actions,
                    badge_text,
                },
                badge_tone,
                cx,
            );
        });
    }

    pub fn format_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_blocked_by_overlay(cx) {
            return;
        }
        let db_type = self.db_type(cx);
        let sql_format = self.app_state.read(cx).sql_format;
        self.editor
            .update(cx, |ed, cx| ed.format_sql_with_options(db_type, sql_format, window, cx));
    }

    pub fn goto_definition(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.goto_definition_under_cursor(cx))
    }

    pub fn toggle_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.toggle_line_comment(window, cx))
    }

    pub fn toggle_block_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.toggle_block_comment(window, cx))
    }

    pub fn open_find(&mut self, replace_mode: bool, cx: &mut Context<Self>) {
        if self.is_blocked_by_overlay(cx) {
            return;
        }
        self.editor
            .update(cx, |ed, cx| ed.open_find(replace_mode, cx));
    }

    pub fn duplicate_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.duplicate_line(window, cx))
    }

    pub fn delete_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor.update(cx, |ed, cx| ed.delete_line(window, cx))
    }

    pub fn move_line(
        &mut self,
        direction: MoveLineDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.move_line(direction, window, cx))
    }

    pub fn join_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor.update(cx, |ed, cx| ed.join_lines(window, cx))
    }

    pub fn transform_case(
        &mut self,
        mode: CaseTransform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_blocked_by_overlay(cx) {
            return false;
        }
        self.editor
            .update(cx, |ed, cx| ed.transform_case(mode, window, cx))
    }

    pub fn with_cancel_file(mut self, callback: SqlFileCancelHook) -> Self {
        self.on_cancel_file = Some(callback);
        self
    }

    pub fn set_file_submit_callback(
        &mut self,
        callback: SqlFileSubmitHook,
        cx: &mut Context<Self>,
    ) {
        self.on_submit_file = Some(callback.clone());
        if let Some(ref drawer) = self.file_drawer {
            drawer.update(cx, |d, _| {
                d.on_submit_file = Some(callback);
            });
        }
    }

    pub fn set_file_cancel_callback(
        &mut self,
        callback: SqlFileCancelHook,
        cx: &mut Context<Self>,
    ) {
        self.on_cancel_file = Some(callback.clone());
        if let Some(ref drawer) = self.file_drawer {
            drawer.update(cx, |d, _| {
                d.set_cancel_file_callback(callback);
            });
        }
    }

    fn ensure_param_modal(&mut self, cx: &mut Context<Self>) -> Entity<SqlParameterModal> {
        if let Some(ref m) = self.param_modal {
            return m.clone();
        }
        let app_state = self.app_state.clone();
        let modal = cx.new(|cx| SqlParameterModal::new(app_state, cx));
        self.param_modal = Some(modal.clone());
        modal
    }

    fn ensure_export_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SqlExportModal> {
        if let Some(ref m) = self.export_modal {
            return m.clone();
        }
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let modal = cx.new(|cx| SqlExportModal::new(engine, app_state, window, cx));
        self.export_modal = Some(modal.clone());
        modal
    }

    fn ensure_history_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SqlHistoryDrawer> {
        if let Some(ref d) = self.history_drawer {
            return d.clone();
        }
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let ed_for_hist = self.editor.clone();
        let drawer = cx.new(|cx| {
            let mut d = SqlHistoryDrawer::new(engine, app_state, window, cx);
            d.on_load_sql = Some(Rc::new(move |sql, window, cx| {
                ed_for_hist.update(cx, |ed, cx| ed.set_sql(sql, window, cx));
            }));
            d
        });
        self.history_drawer = Some(drawer.clone());
        drawer
    }

    fn ensure_snippet_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SqlSnippetDrawer> {
        if let Some(ref d) = self.snippet_drawer {
            return d.clone();
        }
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let ed_for_snip = self.editor.clone();
        let drawer = cx.new(|cx| {
            let mut d = SqlSnippetDrawer::new(engine, app_state, window, cx);
            d.on_insert_sql = Some(Rc::new(move |sql, window, cx| {
                ed_for_snip.update(cx, |ed, cx| ed.insert_text(sql, window, cx));
            }));
            d
        });
        self.snippet_drawer = Some(drawer.clone());
        drawer
    }

    fn ensure_file_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SqlFileExecutionDrawer> {
        if let Some(ref d) = self.file_drawer {
            return d.clone();
        }
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let submit_cb = self.on_submit_file.clone();
        let cancel_cb = self.on_cancel_file.clone();
        let drawer = cx.new(|cx| {
            let mut d = SqlFileExecutionDrawer::new(engine, app_state, window, cx);
            d.on_submit_file = submit_cb;
            d.on_cancel_file = cancel_cb;
            d
        });
        self.file_drawer = Some(drawer.clone());
        drawer
    }

    pub fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cid = Some(self.connection_id);
        let drawer = self.ensure_history_drawer(window, cx);
        drawer.update(cx, |d, cx| d.open(cid, cx));
        cx.notify();
    }

    pub fn open_snippets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cid = Some(self.connection_id);
        let drawer = self.ensure_snippet_drawer(window, cx);
        drawer.update(cx, |d, cx| d.open_for_connection(cid, cx));
        cx.notify();
    }

    pub fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cid = self.connection_id;
        let sc = self.execution_schema.clone();
        let drawer = self.ensure_file_drawer(window, cx);
        drawer.update(cx, |d, cx| d.open(cid, sc, cx));
        cx.notify();
    }

    pub fn trigger_begin_tx(&mut self, cx: &mut Context<Self>) {
        self.begin_tx(cx);
    }

    pub fn trigger_finish_tx(&mut self, commit: bool, cx: &mut Context<Self>) {
        self.finish_tx(commit, cx);
    }

    pub fn trigger_execute(
        &mut self,
        as_script: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running || self.is_blocked_by_overlay(cx) {
            return;
        }
        let db_type = self.db_type(cx);
        let sql = if as_script {
            self.editor.read(cx).selected_or_all_sql(cx)
        } else {
            self.editor
                .read(cx)
                .statement_under_cursor_or_selection(db_type, cx)
        };
        if sql.trim().is_empty() {
            return;
        }

        let effective_as_script = if as_script {
            true
        } else {
            let delimiter = self.editor.read(cx).delimiter.clone();
            SqlSplitter::split(&sql, db_type, delimiter.as_deref()).len() > 1
        };

        // Check for `:param` placeholders first (single query mode, dialect-aware)
        if !effective_as_script {
            let param_names = SqlParameters::parse_for_dialect(&sql, db_type);
            if !param_names.is_empty() {
                let this_weak = cx.weak_entity();
                let defaults: HashMap<String, String> = self
                    .last_params
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_display_string()))
                    .collect();
                let sql_owned = sql.clone();
                let modal = self.ensure_param_modal(cx);
                modal.update(cx, |modal, cx| {
                    modal.open_for_params(
                        &param_names,
                        &defaults,
                        move |params, _window, cx| {
                            let _ = this_weak.update(cx, |this, cx| {
                                this.execute_with_confirmations(
                                    sql_owned.clone(),
                                    false,
                                    Some(params),
                                    None,
                                    false,
                                    cx,
                                );
                            });
                        },
                        window,
                        cx,
                    );
                });
                return;
            }
        }

        self.execute_with_confirmations(sql, effective_as_script, None, None, false, cx);
    }

    fn execute_with_confirmations(
        &mut self,
        sql: String,
        as_script: bool,
        params: Option<HashMap<String, CellValue>>,
        prod_confirm: Option<String>,
        unscoped_confirm: bool,
        cx: &mut Context<Self>,
    ) {
        let conn_id = self.connection_id;
        let schema = self.execution_schema.clone();
        self.execute_with_confirmations_on(
            sql,
            as_script,
            params,
            prod_confirm,
            unscoped_confirm,
            conn_id,
            schema,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_with_confirmations_on(
        &mut self,
        sql: String,
        as_script: bool,
        params: Option<HashMap<String, CellValue>>,
        prod_confirm: Option<String>,
        unscoped_confirm: bool,
        conn_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(request_id) = self.start_execution(cx) else {
            return;
        };
        let exec_id = request_id.clone();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let delimiter = self.editor.read(cx).delimiter.clone();
        let delimiter_for_ddl = delimiter.clone();
        let db_type_for_ddl = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.db_type)
            .unwrap_or_else(|| self.db_type(cx));
        let active_tx_id = self
            .active_tx
            .as_ref()
            .filter(|t| t.connection_id == conn_id)
            .map(|t| t.id.clone());
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));

        cx.spawn(async move |this, cx| {
            enum ExecOutcome {
                Single(zql_core::MultiSqlResult),
                Script(zql_engine::SqlScriptResponse),
                Tx(zql_engine::SqlTransactionScriptResponse),
                Err(zql_core::ZqlError),
            }

            let sql_clone = sql.clone();
            let params_clone = params.clone();
            let schema_clone = schema.clone();
            let prod_for_req = prod_confirm.clone();
            let page_size = this
                .read_with(cx, |ws, _| ws.page_size)
                .unwrap_or(500)
                .clamp(1, 10_000);
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
                    if let Some(tx_id) = active_tx_id {
                        match engine
                            .sql
                            .execute_in_transaction_with_params(
                                &tx_id,
                                &sql_clone,
                                params_clone.as_ref(),
                                "desktop",
                                unscoped_confirm,
                                Some(&exec_id),
                                Some(page_size),
                            )
                            .await
                        {
                            Ok(resp) => ExecOutcome::Tx(resp),
                            Err(e) => ExecOutcome::Err(e),
                        }
                    } else if as_script {
                        let req = SqlScriptRequest {
                            connection_id: conn_id,
                            schema_name: schema_clone,
                            script: sql_clone,
                            delimiter,
                            execution_id: Some(exec_id),
                            max_rows: Some(page_size),
                            timeout_secs: Some(60),
                            transaction_mode: ScriptTransactionMode::Autocommit,
                            end_of_file_action: ScriptEofAction::Rollback,
                            production_confirmation: prod_for_req,
                            unscoped_mutation_confirmed: unscoped_confirm,
                            actor: Some("desktop".to_string()),
                        };
                        match engine.sql.execute_script_lazy(&req).await {
                            Ok(resp) => ExecOutcome::Script(resp),
                            Err(e) => ExecOutcome::Err(e),
                        }
                    } else {
                        let req = SqlExecuteRequest {
                            connection_id: conn_id,
                            schema_name: schema_clone,
                            sql: sql_clone,
                            execution_id: Some(exec_id),
                            max_rows: Some(page_size),
                            timeout_secs: Some(60),
                            params: params_clone,
                            production_confirmation: prod_for_req,
                            unscoped_mutation_confirmed: unscoped_confirm,
                            actor: Some("desktop".to_string()),
                        };
                        match engine.sql.execute_multi_lazy(&req, false).await {
                            Ok(res) => ExecOutcome::Single(res),
                            Err(e) => ExecOutcome::Err(e),
                        }
                    }
                })
                .await;

            if !this
                .update(cx, |this, cx| this.complete_execution(&request_id, cx))
                .unwrap_or(false)
            {
                return;
            }
            match outcome {
                Ok(ExecOutcome::Single(multi)) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let ddl_changed =
                            sql_contains_ddl(&sql, db_type_for_ddl, delimiter_for_ddl.as_deref());
                        this.result_connection_id = Some(conn_id);
                        this.result_execution_schema = schema.clone();
                        this.last_executed_sql = sql.clone();
                        this.last_params = params.unwrap_or_default();
                        let rows = multi.primary.rows.len();
                        let ms = multi.primary.elapsed_ms;
                        let extra_cnt = multi.extra_result_sets.len();
                        this.results.update(cx, |r, cx| {
                            r.set_multi_result_with_sql(
                                conn_id,
                                schema.clone(),
                                Some(sql),
                                multi,
                                cx,
                            );
                        });
                        if ddl_changed {
                            app_state.update(cx, |s, cx| {
                                s.apply_invalidate_schema_catalog(conn_id, schema.as_deref());
                                cx.emit(WorkbenchEvent::MetadataInvalidated {
                                    connection_id: conn_id,
                                    schema: schema.clone(),
                                });
                            });
                        }
                        let status_text = if extra_cnt > 0 {
                            i18n_ws::format_query_completed_multi(1 + extra_cnt, rows, ms, locale)
                        } else {
                            i18n_ws::format_query_completed_single(rows, ms, locale)
                        };
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: status_text,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(ExecOutcome::Script(resp)) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.result_connection_id = Some(conn_id);
                        this.result_execution_schema = schema.clone();
                        this.last_executed_sql = sql;
                        this.last_params.clear();
                        let status = script_status(
                            &resp.status,
                            &resp.results,
                            resp.elapsed_ms,
                            resp.transaction_outcome.as_deref(),
                            locale,
                        );
                        this.results.update(cx, |r, cx| {
                            r.set_script_results(conn_id, schema.clone(), resp.results, cx);
                        });
                        if resp.metadata_changed {
                            app_state.update(cx, |s, cx| {
                                s.apply_invalidate_schema_catalog(conn_id, schema.as_deref());
                                cx.emit(WorkbenchEvent::MetadataInvalidated {
                                    connection_id: conn_id,
                                    schema: schema.clone(),
                                });
                            });
                        }
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| s.set_tab_status(&tid, status, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(ExecOutcome::Tx(resp)) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.result_connection_id = Some(conn_id);
                        this.result_execution_schema = schema.clone();
                        this.last_executed_sql = sql;
                        this.last_params = params.unwrap_or_default();
                        let status = script_status(
                            &resp.status,
                            &resp.results,
                            resp.elapsed_ms,
                            Some(MANUAL_TX_PENDING_OUTCOME),
                            locale,
                        );
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| s.set_tab_status(&tid, status, cx));
                        this.active_tx = Some(resp.transaction);
                        this.sync_status_bar_tx(cx);
                        this.results.update(cx, |r, cx| {
                            r.set_script_results(conn_id, schema.clone(), resp.results, cx);
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(ExecOutcome::Err(err))
                    if err.code == ErrorCode::ProductionConfirmationRequired
                        || err.code == ErrorCode::UnscopedMutationConfirmationRequired =>
                {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let prompt = if err.code == ErrorCode::ProductionConfirmationRequired {
                            ConfirmationPrompt::Production {
                                connection_name: err
                                    .confirmation_text
                                    .clone()
                                    .unwrap_or_else(|| conn_name.clone()),
                                action_label: WorkspaceMsg::ConfirmExecuteSqlAction
                                    .get(locale)
                                    .to_string(),
                                detail: Some(err.message.clone()),
                            }
                        } else {
                            ConfirmationPrompt::UnscopedMutation {
                                connection_name: conn_name.clone(),
                                statements: if err.statements.is_empty() {
                                    vec![sql.clone()]
                                } else {
                                    err.statements.clone()
                                },
                            }
                        };
                        this.results.update(cx, |r, cx| {
                            r.loading = false;
                            r.explain_loading = false;
                            if r.sub_tab == crate::ResultSubTab::Explain
                                && !r.explain_view.read(cx).has_response()
                            {
                                r.sub_tab = crate::ResultSubTab::Grid;
                            }
                            cx.notify();
                        });
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });

                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            let (next_prod, next_unscoped) =
                                if err.code == ErrorCode::ProductionConfirmationRequired {
                                    (Some(confirmed.typed_text), unscoped_confirm)
                                } else {
                                    // Preserve prior prod_confirm when confirming unscoped mutation
                                    (prod_confirm, true)
                                };
                            this.execute_with_confirmations_on(
                                sql,
                                as_script,
                                params,
                                next_prod,
                                next_unscoped,
                                conn_id,
                                schema,
                                cx,
                            );
                        });
                    }
                }
                Ok(ExecOutcome::Err(err)) if err.code == ErrorCode::SqlCancelled => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: WorkspaceMsg::SqlCancelledStatus.get(locale).to_string(),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(ExecOutcome::Err(err)) => {
                    let tx_invalidated = is_tx_invalidated_error(err.code);
                    let msg = format!("[{}] {}", err.code, err.message);
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        if tx_invalidated {
                            this.active_tx = None;
                            this.sync_status_bar_tx(cx);
                        }
                        this.results
                            .update(cx, |r, cx| r.set_error(msg.clone(), cx));
                        app_state.update(cx, |s, cx| {
                            s.push_error(
                                WorkspaceMsg::ErrorSourceSqlWorkspace.get(locale),
                                Some(err.code.to_string()),
                                err.message,
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        if tx_invalidated {
                            this.sync_active_tx_from_server(conn_id, cx);
                        }
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let msg = i18n_ws::format_exec_task_error(&e.to_string(), locale);
                        this.results.update(cx, |r, cx| r.set_error(msg, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn trigger_explain(&mut self, cx: &mut Context<Self>) {
        if self.running || self.is_blocked_by_overlay(cx) {
            return;
        }
        let sql = self.editor.read(cx).selected_or_all_sql(cx);
        if sql.trim().is_empty() {
            return;
        }
        self.run_explain(sql, None, cx);
    }

    fn run_explain(&mut self, sql: String, prod_confirm: Option<String>, cx: &mut Context<Self>) {
        let Some(request_id) = self.start_execution(cx) else {
            return;
        };
        self.results.update(cx, |r, cx| r.begin_explain(cx));
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let req = SqlExecuteRequest {
            connection_id: conn_id,
            schema_name: self.execution_schema.clone(),
            sql: sql.clone(),
            execution_id: Some(request_id.clone()),
            production_confirmation: prod_confirm,
            actor: Some("desktop".to_string()),
            ..Default::default()
        };
        cx.spawn(async move |this, cx| {
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move { engine.sql.explain(&req).await })
                .await;
            if !this
                .update(cx, |this, cx| this.complete_execution(&request_id, cx))
                .unwrap_or(false)
            {
                return;
            }
            match outcome {
                Ok(Ok(resp)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.results.update(cx, |r, cx| r.set_explain(resp, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let prompt = ConfirmationPrompt::Production {
                            connection_name: e
                                .confirmation_text
                                .clone()
                                .unwrap_or_else(|| conn_name.clone()),
                            action_label: WorkspaceMsg::ConfirmExplainAction
                                .get(locale)
                                .to_string(),
                            detail: Some(e.message.clone()),
                        };
                        this.results.update(cx, |r, cx| {
                            r.loading = false;
                            r.explain_loading = false;
                            if r.sub_tab == crate::ResultSubTab::Explain
                                && !r.explain_view.read(cx).has_response()
                            {
                                r.sub_tab = crate::ResultSubTab::Grid;
                            }
                            cx.notify();
                        });
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.run_explain(sql, Some(confirmed.typed_text), cx);
                        });
                    }
                }
                Ok(Err(e)) if e.code == ErrorCode::SqlCancelled => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.results.update(cx, |r, cx| {
                            r.loading = false;
                            r.explain_loading = false;
                            if r.sub_tab == crate::ResultSubTab::Explain
                                && !r.explain_view.read(cx).has_response()
                            {
                                r.sub_tab = crate::ResultSubTab::Grid;
                            }
                            cx.notify();
                        });
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: WorkspaceMsg::SqlCancelledStatus.get(locale).to_string(),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.results.update(cx, |r, cx| {
                            r.set_error(format!("[{}] {}", e.code, e.message), cx)
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.results.update(cx, |r, cx| {
                            r.set_error(i18n_ws::format_explain_failed(&e.to_string(), locale), cx)
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn locked_result_target(&self, cx: &gpui_kit::App) -> (i64, Option<String>) {
        if let Some(cid) = self.result_connection_id {
            return (cid, self.result_execution_schema.clone());
        }
        let rg = self.results.read(cx);
        if rg.connection_id > 0 {
            return (rg.connection_id, rg.schema_name.clone());
        }
        (self.connection_id, self.execution_schema.clone())
    }

    /// Safely refresh the currently displayed result set by re-executing the original query bound
    /// to its locked connection & schema (used by conflict modal "Discard & Reload Latest", `P2-8`).
    pub fn reload_active_result(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let (target_sql, is_pageable, page_offset, push_query) = {
            let rg = self.results.read(cx);
            let sql = rg
                .active_result_sql()
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| self.last_executed_sql.clone());
            let (pageable, offset) = rg
                .active_result()
                .map(|r| (r.pageable, r.offset))
                .unwrap_or((false, 0));
            (sql, pageable, offset, rg.current_pushdown_query(cx))
        };
        if target_sql.trim().is_empty() {
            return;
        }
        if is_pageable {
            self.load_page_with_confirm(target_sql, page_offset, push_query, None, cx);
        } else {
            let (conn_id, schema) = self.locked_result_target(cx);
            let params = (!self.last_params.is_empty()).then(|| self.last_params.clone());
            self.execute_with_confirmations_on(
                target_sql, false, params, None, false, conn_id, schema, cx,
            );
        }
    }

    pub fn load_page(&mut self, offset: usize, query: TableQuery, cx: &mut Context<Self>) {
        let target_sql = self
            .results
            .read(cx)
            .active_result_sql()
            .map(str::to_string)
            .unwrap_or_else(|| self.last_executed_sql.clone());
        if target_sql.trim().is_empty() || self.running {
            return;
        }
        self.load_page_with_confirm(target_sql, offset, query, None, cx);
    }

    fn load_page_with_confirm(
        &mut self,
        target_sql: String,
        offset: usize,
        query: TableQuery,
        prod_confirm: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(request_id) = self.start_execution(cx) else {
            return;
        };
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let (conn_id, schema) = self.locked_result_target(cx);
        let active_tx_id = self
            .active_tx
            .as_ref()
            .filter(|tx| tx.connection_id == conn_id)
            .map(|tx| tx.id.clone());
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let req = SqlPageRequest {
            connection_id: conn_id,
            schema_name: schema.clone(),
            sql: target_sql.clone(),
            offset,
            page_size: self.page_size.clamp(1, 10_000),
            query: query.clone(),
            params: (!self.last_params.is_empty()).then(|| self.last_params.clone()),
            execution_id: Some(request_id.clone()),
            production_confirmation: prod_confirm,
            actor: Some("desktop".to_string()),
        };
        cx.spawn(async move |this, cx| {
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
                    if let Some(tx_id) = active_tx_id.as_deref() {
                        engine
                            .sql
                            .query_page_in_transaction_lazy(tx_id, &req, "desktop")
                            .await
                    } else {
                        engine.sql.query_page_lazy(&req).await
                    }
                })
                .await;
            if !this
                .update(cx, |this, cx| this.complete_execution(&request_id, cx))
                .unwrap_or(false)
            {
                return;
            }
            match outcome {
                Ok(Ok(res)) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let rows = res.rows.len();
                        let ms = res.elapsed_ms;
                        this.result_connection_id = Some(conn_id);
                        this.result_execution_schema = schema.clone();
                        this.results
                            .update(cx, |r, cx| r.set_page_result(conn_id, schema, res, cx));
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: i18n_ws::format_query_completed_single(rows, ms, locale),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let prompt = ConfirmationPrompt::Production {
                            connection_name: e
                                .confirmation_text
                                .clone()
                                .unwrap_or_else(|| conn_name.clone()),
                            action_label: WorkspaceMsg::ConfirmPageFilterAction
                                .get(locale)
                                .to_string(),
                            detail: Some(e.message.clone()),
                        };
                        this.results.update(cx, |r, cx| {
                            r.loading = false;
                            r.explain_loading = false;
                            if r.sub_tab == crate::ResultSubTab::Explain
                                && !r.explain_view.read(cx).has_response()
                            {
                                r.sub_tab = crate::ResultSubTab::Grid;
                            }
                            cx.notify();
                        });
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.load_page_with_confirm(
                                target_sql,
                                offset,
                                query,
                                Some(confirmed.typed_text),
                                cx,
                            );
                        });
                    }
                }
                Ok(Err(e)) if e.code == ErrorCode::SqlCancelled => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        let tid = this.tab_id.clone();
                        app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: WorkspaceMsg::SqlCancelledStatus.get(locale).to_string(),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
                Ok(Err(e)) => {
                    let tx_invalidated = is_tx_invalidated_error(e.code);
                    let _ = this.update(cx, |this, cx| {
                        if tx_invalidated {
                            this.active_tx = None;
                            this.sync_status_bar_tx(cx);
                        }
                        this.results.update(cx, |r, cx| {
                            r.set_error(format!("[{}] {}", e.code, e.message), cx)
                        });
                        this.sync_header_dock(cx);
                        if tx_invalidated {
                            this.sync_active_tx_from_server(conn_id, cx);
                        }
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.results.update(cx, |r, cx| {
                            r.set_error(i18n_ws::format_paging_failed(&e.to_string(), locale), cx)
                        });
                        this.sync_header_dock(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn start_execution(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if self.running || !self.results.update(cx, |r, cx| r.can_replace_results(cx)) {
            return None;
        }
        if self.results_mode == ResultsPaneMode::Collapsed {
            self.set_results_mode(ResultsPaneMode::Normal, cx);
        }
        let request_id = self.execution.start();
        let tick_id = request_id.clone();
        self.running = true;
        self.started_at = Some(Instant::now());
        let tid = self.tab_id.clone();
        self.app_state.update(cx, |s, _| {
            s.set_tab_running_guard(&tid, "sql_workspace", true);
        });
        self.results.update(cx, |r, cx| {
            r.loading = true;
            cx.notify();
        });
        self.sync_header_dock(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                let keep_ticking = this
                    .update(cx, |this, cx| {
                        if this.running && this.execution.id.as_deref() == Some(tick_id.as_str()) {
                            this.sync_header_dock(cx);
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_ticking {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        Some(request_id)
    }

    fn complete_execution(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if !self.execution.complete(id) {
            return false;
        }
        self.running = false;
        self.started_at = None;
        let tid = self.tab_id.clone();
        self.app_state.update(cx, |s, _| {
            s.set_tab_running_guard(&tid, "sql_workspace", false);
        });
        self.results.update(cx, |r, cx| {
            r.loading = false;
            r.explain_loading = false;
            cx.notify();
        });
        self.sync_header_dock(cx);
        cx.notify();
        if self.close_requested {
            self.close_confirmed(cx);
            return false;
        }
        self.results.update(cx, |r, cx| r.can_replace_results(cx))
    }

    pub fn transaction_changing(&self) -> bool {
        self.running && self.execution.id.is_none()
    }

    pub fn close_confirmed(&mut self, cx: &mut Context<Self>) {
        self.close_requested = true;
        if self.running {
            self.cancel_execution(cx);
        } else if self.active_tx.is_some() {
            self.finish_tx(false, cx);
        } else {
            self.close_all_local_overlays(cx);
            let tid = self.tab_id.clone();
            self.app_state.update(cx, |s, cx| {
                s.clear_tab_running_guards(&tid);
                s.close_tab(&tid, cx);
            });
        }
    }

    pub fn cancel_execution(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.execution.cancel() else {
            return;
        };
        let engine = self.engine.clone();
        self.sync_header_dock(cx);
        cx.notify();
        // 用户可能在驱动注册取消令牌前点击取消。仅在同一请求仍运行时重试。
        cx.spawn(async move |this, cx| {
            while this
                .update(cx, |this, _| this.execution.id.as_ref() == Some(&id))
                .unwrap_or(false)
            {
                if engine.sql.cancel(&id).await {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(30))
                    .await;
            }
        })
        .detach();
    }

    fn begin_tx(&mut self, cx: &mut Context<Self>) {
        self.begin_tx_with_confirm(None, cx);
    }

    fn sync_active_tx_from_server(&mut self, conn_id: i64, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        cx.spawn(async move |this, cx| {
            let server_tx = tokio::runtime::Handle::current()
                .spawn(async move { engine.sql.active_transaction(conn_id, "desktop").await })
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |this, cx| {
                if this.connection_id != conn_id || this.close_requested {
                    return;
                }
                let recovered = server_tx.is_some() && this.active_tx.is_none();
                this.active_tx = server_tx;
                this.sync_header_dock(cx);
                this.sync_status_bar_tx(cx);
                if recovered {
                    let locale = app_state.read(cx).locale();
                    let tid = this.tab_id.clone();
                    app_state.update(cx, |s, cx| {
                        s.set_tab_status(
                            &tid,
                            WorkspaceStatus {
                                kind: StatusKind::Info,
                                text: WorkspaceMsg::TxRecoveredStatus.get(locale).to_string(),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_tx_with_confirm(&mut self, prod_confirm: Option<String>, cx: &mut Context<Self>) {
        if self.running || self.active_tx.is_some() {
            return;
        }
        if self.is_connection_readonly(cx) {
            let tid = self.tab_id.clone();
            self.app_state.update(cx, |s, cx| {
                let locale = s.locale();
                s.set_tab_status(
                    &tid,
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: WorkspaceMsg::TooltipManualTxReadonly
                            .get(locale)
                            .to_string(),
                        detail: None,
                    },
                    cx,
                );
            });
            return;
        }
        self.running = true;
        let tid = self.tab_id.clone();
        self.app_state.update(cx, |s, _| {
            s.set_tab_running_guard(&tid, "sql_workspace", true);
        });
        self.sync_header_dock(cx);
        cx.notify();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.execution_schema.clone();
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        cx.spawn(async move |this, cx| {
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
                    engine
                        .sql
                        .begin_transaction(conn_id, schema, "desktop", prod_confirm.as_deref())
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                let tid = this.tab_id.clone();
                this.app_state.update(cx, |s, _| {
                    s.set_tab_running_guard(&tid, "sql_workspace", false);
                });
                this.sync_header_dock(cx);
                cx.notify();
            });
            match outcome {
                Ok(Ok(info)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.active_tx = Some(info);
                        this.sync_header_dock(cx);
                        this.sync_status_bar_tx(cx);
                        cx.notify();
                    });
                }
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |_, cx| {
                        let locale = app_state.read(cx).locale();
                        let prompt = ConfirmationPrompt::Production {
                            connection_name: e
                                .confirmation_text
                                .clone()
                                .unwrap_or_else(|| conn_name.clone()),
                            action_label: WorkspaceMsg::ConfirmBeginTxAction
                                .get(locale)
                                .to_string(),
                            detail: Some(e.message.clone()),
                        };
                        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.begin_tx_with_confirm(Some(confirmed.typed_text), cx);
                        });
                    }
                }
                Ok(Err(e)) => {
                    let already_open = e.code == ErrorCode::TransactionAlreadyOpen;
                    let _ = this.update(cx, |this, cx| {
                        this.results.update(cx, |r, cx| {
                            r.set_error(format!("[{}] {}", e.code, e.message), cx)
                        });
                        if already_open {
                            this.sync_active_tx_from_server(conn_id, cx);
                        }
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let locale = app_state.read(cx).locale();
                        this.results.update(cx, |r, cx| {
                            r.set_error(i18n_ws::format_begin_tx_failed(&e.to_string(), locale), cx)
                        });
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn finish_tx(&mut self, commit: bool, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(tx) = self.active_tx.clone() else {
            return;
        };
        self.running = true;
        let tid = self.tab_id.clone();
        self.app_state.update(cx, |s, _| {
            s.set_tab_running_guard(&tid, "sql_workspace", true);
        });
        self.sync_header_dock(cx);
        cx.notify();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let tx_conn_id = tx.connection_id;
        cx.spawn(async move |this, cx| {
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
                    engine
                        .sql
                        .finish_transaction(&tx.id, commit, "desktop")
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                let tid = this.tab_id.clone();
                this.app_state.update(cx, |s, _| {
                    s.set_tab_running_guard(&tid, "sql_workspace", false);
                });
                this.sync_header_dock(cx);
                let close = std::mem::take(&mut this.close_requested);
                match outcome {
                    Ok(Ok(_)) => {
                        this.active_tx = None;
                        this.sync_header_dock(cx);
                        this.sync_status_bar_tx(cx);
                        app_state.update(cx, |s, cx| {
                            let locale = s.locale();
                            s.set_tab_status(
                                &tid,
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: if commit {
                                        WorkspaceMsg::TxCommittedStatus.get(locale).to_string()
                                    } else {
                                        WorkspaceMsg::TxRolledBackStatus.get(locale).to_string()
                                    },
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        if close {
                            this.close_confirmed(cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if is_tx_invalidated_error(e.code) {
                            this.active_tx = None;
                            this.sync_header_dock(cx);
                            this.sync_status_bar_tx(cx);
                            if close {
                                this.close_confirmed(cx);
                                return;
                            }
                            let locale = app_state.read(cx).locale();
                            app_state.update(cx, |s, cx| {
                                s.set_tab_status(
                                    &tid,
                                    WorkspaceStatus {
                                        kind: StatusKind::Info,
                                        text: WorkspaceMsg::TxExpiredClearedStatus
                                            .get(locale)
                                            .to_string(),
                                        detail: Some(format!("[{}] {}", e.code, e.message)),
                                    },
                                    cx,
                                );
                            });
                            this.sync_active_tx_from_server(tx_conn_id, cx);
                        } else {
                            this.results.update(cx, |r, cx| {
                                r.set_error(format!("[{}] {}", e.code, e.message), cx)
                            });
                        }
                    }
                    Err(e) => {
                        let locale = app_state.read(cx).locale();
                        this.results.update(cx, |r, cx| {
                            r.set_error(
                                i18n_ws::format_finish_tx_failed(&e.to_string(), locale),
                                cx,
                            )
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_export_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(res) = self.results.read(cx).active_result_arc() else {
            return;
        };
        let selected_rows = self.results.read(cx).selected_row_values(cx);
        let sql = self
            .results
            .read(cx)
            .active_result_sql()
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if self.last_executed_sql.is_empty() {
                    self.editor.read(cx).sql_text(cx)
                } else {
                    self.last_executed_sql.clone()
                }
            });
        let (conn_id, schema) = self.locked_result_target(cx);
        let params = self.last_params.clone();
        let modal = self.ensure_export_modal(window, cx);
        modal.update(cx, |m, cx| {
            m.open_for(
                crate::export_modal::SqlExportContext {
                    connection_id: conn_id,
                    schema_name: schema,
                    sql,
                    params,
                    result: res,
                    selected_rows,
                },
                window,
                cx,
            );
        });
    }
}

impl Render for SqlWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const EMPTY_RESULTS_HEIGHT: f32 = 96.0;

        let (tokens, locale, run_sc) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.locale(),
                s.effective_shortcut_display("sql.execute"),
            )
        };
        let viewport = window.viewport_size();
        let viewport_w: f32 = viewport.width.into();
        let viewport_h: f32 = viewport.height.into();
        let is_wide = viewport_w >= WIDE_DOCK_BREAKPOINT;
        let inline_toolbar_h = if is_wide { 0.0 } else { TOOLBAR_HEIGHT };
        let tx_banner_h = if self.active_tx.is_some() {
            FOOTER_BAR_HEIGHT
        } else {
            0.0
        };
        let top_chrome_h = SHELL_INSET + TAB_STRIP_HEIGHT + inline_toolbar_h + tx_banner_h;
        let available_h =
            (viewport_h - (SHELL_VERTICAL_CHROME + inline_toolbar_h + tx_banner_h)).max(240.0);
        let editor_px =
            (available_h * self.editor_split_ratio).clamp(120.0, (available_h - 120.0).max(120.0));
        let has_results_output = self.results.read(cx).has_output(cx);
        let cur_delim = self.editor.read(cx).delimiter.clone();

        // On wide screens (>= 1200px), ALL SQL actions dock into the tab-strip right dock -> ZERO inline toolbar!
        // On narrow screens (< 1200px), render a single TOOLBAR_HEIGHT row sharing the exact action groups;
        // collapse secondary tools to crisp icon-only buttons with tooltips in tight space to prevent clipping.
        let default_delim_label = zql_ui_shell::default_sql_delimiter_label(Some(self.db_type(cx)));
        let compact_secondary = viewport_w < 1040.0 || locale == Locale::En;
        let inline_toolbar = (!is_wide).then(|| {
            let mut left = div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .min_w_0()
                .overflow_hidden()
                .child(
                    zql_tool_button(
                        "sql-tb-format",
                        IconName::TextAlignStart,
                        (!compact_secondary).then(|| WorkspaceMsg::DockFormat.get(locale).into()),
                    )
                    .tooltip(WorkspaceMsg::TooltipFormatSql.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| this.format_sql(window, cx))),
                )
                .child(
                    zql_tool_button(
                        "sql-tb-history",
                        IconName::Clock,
                        (!compact_secondary).then(|| WorkspaceMsg::DockHistory.get(locale).into()),
                    )
                    .tooltip(WorkspaceMsg::TooltipHistory.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_history(window, cx);
                    })),
                )
                .child(
                    zql_tool_button(
                        "sql-tb-snippets",
                        IconName::BookOpen,
                        (!compact_secondary).then(|| WorkspaceMsg::DockSnippets.get(locale).into()),
                    )
                    .tooltip(WorkspaceMsg::TooltipSnippets.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_snippets(window, cx);
                    })),
                )
                .child(
                    zql_tool_button(
                        "sql-tb-explain",
                        IconName::Zap,
                        (!compact_secondary).then(|| WorkspaceMsg::DockExplain.get(locale).into()),
                    )
                    .tooltip(WorkspaceMsg::TooltipExplain.get(locale))
                    .disabled(self.running)
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_explain(cx))),
                );

            if self.active_tx.is_none() {
                let readonly = self.is_connection_readonly(cx);
                let tx_label = if viewport_w < 960.0 {
                    None
                } else if locale == Locale::En {
                    Some(WorkspaceMsg::DockManualTxShort.get(locale).into())
                } else {
                    Some(WorkspaceMsg::DockManualTx.get(locale).into())
                };
                left = left.child(hairline_v(14.0, &tokens)).child(
                    zql_tool_button("sql-tx-begin", IconName::Lock, tx_label)
                        .tooltip(if readonly {
                            WorkspaceMsg::TooltipManualTxReadonly.get(locale)
                        } else {
                            WorkspaceMsg::TooltipManualTx.get(locale)
                        })
                        .disabled(self.running || readonly)
                        .on_click(cx.listener(|this, _, _, cx| this.begin_tx(cx))),
                );
            }

            let st_exec_menu = self.app_state.clone();
            let delim_for_menu = cur_delim.clone();
            let run_main_btn = Button::new("sql-tb-run")
                .primary()
                .small()
                .rounded_r_none()
                .icon(IconName::Play)
                .disabled(self.running)
                .tooltip(WorkspaceMsg::TooltipRunSql.get(locale))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.trigger_execute(false, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .text_color(ThemeTokens::color(tokens.primary_foreground()))
                                .child(WorkspaceMsg::DockRun.get(locale)),
                        )
                        .children((!run_sc.is_empty()).then(|| keycap(run_sc, true, &tokens))),
                );
            let auto_label = i18n_ws::format_auto_delimiter_label(default_delim_label, locale);
            let run_split_menu = Button::new("sql-tb-run-menu")
                .primary()
                .small()
                .compact()
                .rounded_l_none()
                .icon(IconName::ChevronDown)
                .disabled(self.running)
                .tooltip(WorkspaceMsg::TooltipRunMenu.get(locale))
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    let is_auto = delim_for_menu.is_none();
                    let is_semi = delim_for_menu.as_deref() == Some(";");
                    let is_go = delim_for_menu.as_deref() == Some("GO");
                    let is_slash = delim_for_menu.as_deref() == Some("/");
                    menu.min_w(px(240.0))
                        .item(
                            PopupMenuItem::new(WorkspaceMsg::MenuRunInConsole.get(locale))
                                .icon(IconName::Terminal)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.cmd_window")),
                        )
                        .item(
                            PopupMenuItem::new(WorkspaceMsg::MenuRunLocalSqlFile.get(locale))
                                .icon(IconName::FolderOpen)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.files")),
                        )
                        .separator()
                        .label(WorkspaceMsg::MenuDelimiterLabel.get(locale))
                        .item(
                            PopupMenuItem::new(auto_label.clone())
                                .checked(is_auto)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.delim.auto")),
                        )
                        .item(
                            PopupMenuItem::new(WorkspaceMsg::MenuDelimiterSemicolon.get(locale))
                                .checked(is_semi)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.delim.semicolon")),
                        )
                        .item(
                            PopupMenuItem::new("T-SQL (GO)")
                                .checked(is_go)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.delim.go")),
                        )
                        .item(
                            PopupMenuItem::new("PL/SQL (/)")
                                .checked(is_slash)
                                .on_click(emit_dock_action(&st_exec_menu, "sql.delim.slash")),
                        )
                });

            let mut right = div()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .flex_shrink_0();
            if let Some(started) = self.running.then_some(self.started_at).flatten() {
                right = right.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(status_beacon(tokens.primary, 12.0, &tokens))
                        .child(tinted_badge(
                            format!("{:.1}s", started.elapsed().as_secs_f32()),
                            tokens.primary,
                            &tokens,
                        )),
                );
            }
            if self.execution.id.is_some() {
                right = right.child(
                    Button::new("sql-tb-cancel")
                        .danger()
                        .small()
                        .icon(IconName::Square)
                        .label(if self.execution.cancelling {
                            WorkspaceMsg::DockCancelling.get(locale)
                        } else {
                            WorkspaceMsg::DockCancel.get(locale)
                        })
                        .disabled(self.execution.cancelling)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_execution(cx))),
                );
            }
            let split_bg = if self.running {
                ThemeTokens::transparent()
            } else {
                ThemeTokens::color(tokens.primary_button_bg())
            };
            let split_div_color = ThemeTokens::color_alpha(
                tokens.primary_foreground(),
                if self.running { 0.14 } else { 0.26 },
            );
            right = right.child(
                div()
                    .h(px(CONTROL_SM))
                    .flex()
                    .items_center()
                    .rounded(ThemeTokens::radius_md())
                    .overflow_hidden()
                    .bg(split_bg)
                    .flex_shrink_0()
                    .child(run_main_btn)
                    .child(
                        Separator::vertical()
                            .relative()
                            .w(px(1.0))
                            .h(px(14.0))
                            .color(split_div_color)
                            .flex_shrink_0(),
                    )
                    .child(run_split_menu),
            );

            workspace_toolbar(&tokens).child(left).child(right)
        });

        let split_body = match self.results_mode {
            ResultsPaneMode::Collapsed => {
                let (dot_hex, res_summary, elapsed_badge) = {
                    let rg = self.results.read(cx);
                    if rg.stale_error.is_some() {
                        (
                            tokens.danger,
                            WorkspaceMsg::CollapsedLastFailed.get(locale).to_string(),
                            None,
                        )
                    } else if let Some(r) = rg.active_result() {
                        let speed_accent = elapsed_accent(r.elapsed_ms, &tokens);
                        (
                            tokens.success,
                            i18n_ws::format_collapsed_rows(r.rows.len(), locale),
                            Some((format!("{} ms", r.elapsed_ms), speed_accent)),
                        )
                    } else {
                        (
                            tokens.text_disabled,
                            WorkspaceMsg::CollapsedEmpty.get(locale).to_string(),
                            None,
                        )
                    }
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(self.editor.clone()),
                    )
                    .child(workspace_footer_bar(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(status_dot(dot_hex))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(WorkspaceMsg::ResultsTitle.get(locale)),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(res_summary),
                            )
                            .children(elapsed_badge.map(|(ms, acc)| tinted_badge(ms, acc, &tokens)))
                            .into_any_element(),
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                zql_tool_button(
                                    "sql-res-expand",
                                    IconName::ChevronUp,
                                    Some(WorkspaceMsg::ExpandResults.get(locale).into()),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.set_results_mode(ResultsPaneMode::Normal, cx);
                                    },
                                )),
                            )
                            .child(
                                zql_icon_button("sql-res-max-from-col", IconName::Maximize2)
                                    .tooltip(WorkspaceMsg::MaximizeResultsTooltip.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_results_mode(ResultsPaneMode::Maximized, cx);
                                    })),
                            )
                            .into_any_element(),
                        &tokens,
                    ))
                    .into_any_element()
            }
            ResultsPaneMode::Maximized => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(self.results.clone())
                .into_any_element(),
            ResultsPaneMode::Normal => {
                let use_compact_empty = !has_results_output && !self.user_resized_empty;
                if use_compact_empty {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .child(self.editor.clone()),
                        )
                        .child(PaneResizer::horizontal_state(
                            "sql-split-resizer",
                            &tokens,
                            self.resizing_split,
                            cx.listener(|this, _, _, cx| {
                                this.resizing_split = true;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .h(px(EMPTY_RESULTS_HEIGHT))
                                .w_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .child(self.results.clone()),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .h(px(editor_px))
                                .w_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .child(self.editor.clone()),
                        )
                        .child(PaneResizer::horizontal_state(
                            "sql-split-resizer",
                            &tokens,
                            self.resizing_split,
                            cx.listener(|this, _, _, cx| {
                                this.resizing_split = true;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .child(self.results.clone()),
                        )
                        .into_any_element()
                }
            }
        };

        // Quiet amber transaction protection banner when a manual transaction is active
        let tx_banner = self.active_tx.as_ref().map(|tx| {
            let (warn_fg, warn_bg, warn_border) = tokens.badge_tint(tokens.warning);
            div()
                .relative()
                .w_full()
                .h(px(FOOTER_BAR_HEIGHT))
                .flex_shrink_0()
                .pl(px(SPACE_LG + 3.0))
                .pr(px(SPACE_LG))
                .bg(warn_bg)
                .border_b_1()
                .border_color(warn_border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(tokens.warning)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            Icon::new(IconName::Lock)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(warn_fg),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(warn_fg)
                                .child(i18n_ws::format_tx_banner_text(
                                    tx.statement_count,
                                    tx.schema_name.as_deref(),
                                    locale,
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
                            Button::new("sql-tx-banner-rollback")
                                .ghost()
                                .small()
                                .icon(IconName::Undo2)
                                .label(WorkspaceMsg::TxBannerRollback.get(locale))
                                .tooltip(WorkspaceMsg::TooltipRollbackTx.get(locale))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .disabled(self.running)
                                .on_click(cx.listener(|this, _, _, cx| this.finish_tx(false, cx))),
                        )
                        .child(
                            Button::new("sql-tx-banner-commit")
                                .secondary()
                                .small()
                                .icon(IconName::Save)
                                .label(WorkspaceMsg::TxBannerCommit.get(locale))
                                .tooltip(WorkspaceMsg::TooltipCommitTx.get(locale))
                                .text_color(ThemeTokens::color(tokens.success))
                                .disabled(self.running)
                                .on_click(cx.listener(|this, _, _, cx| this.finish_tx(true, cx))),
                        ),
                )
        });

        div()
            .id("sql-workspace-root")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing_split {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.resizing_split = false;
                        cx.notify();
                        return;
                    }
                    let y: f32 = ev.position.y.into();
                    let next_ratio = ((y - top_chrome_h) / available_h).clamp(0.18, 0.85);
                    let ratio_changed = (next_ratio - this.editor_split_ratio).abs() > 0.0005;
                    let resized_changed = !this.user_resized_empty;
                    if ratio_changed || resized_changed {
                        this.editor_split_ratio = next_ratio;
                        this.user_resized_empty = true;
                        cx.notify();
                    }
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
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_split {
                        this.resizing_split = false;
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &ExecuteSql, window, cx| {
                if !this.is_blocked_by_overlay(cx) {
                    this.trigger_execute(false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExecuteScript, window, cx| {
                if !this.is_blocked_by_overlay(cx) {
                    this.trigger_execute(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FormatSql, window, cx| {
                if !this.is_blocked_by_overlay(cx) {
                    this.format_sql(window, cx);
                }
            }))
            .children(inline_toolbar)
            .children(tx_banner)
            .child(split_body)
            .children(self.param_modal.clone())
            .children(self.export_modal.clone())
            .children(self.history_drawer.clone())
            .children(self.snippet_drawer.clone())
            .children(self.file_drawer.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_keeps_execution_until_its_own_completion() {
        let mut state = ExecutionState::default();
        let id = state.start();
        assert_eq!(state.cancel().as_ref(), Some(&id));
        assert!(state.cancelling);
        assert_eq!(state.id.as_ref(), Some(&id));
        assert!(state.cancel().is_none());
        assert!(!state.complete("late"));
        assert!(state.complete(&id));
        let next = state.start();
        assert!(!state.complete(&id));
        assert_eq!(state.id, Some(next));
        assert!(!state.cancelling);
    }

    #[test]
    fn failed_script_reports_location_success_count_and_rollback() {
        use zql_core::i18n::contains_cjk;

        let statement = |index, status: &str| zql_engine::SqlStatementResult {
            index,
            sql: String::new(),
            start_line: index + 1,
            end_line: index + 1,
            status: status.into(),
            result: None,
            error: None,
        };
        let log = [statement(0, "SUCCESS"), statement(1, "FAILED")];

        let cn = script_status("FAILED", &log, 1, Some("ROLLED_BACK"), Locale::ZhCn);
        assert_eq!(cn.kind, StatusKind::Error);
        for message in ["第 2 条失败", "第 2 行", "成功 1 条", "已回滚"] {
            assert!(
                cn.text.contains(message),
                "missing {message:?} in {:?}",
                cn.text
            );
        }

        let tw = script_status("FAILED", &log, 1, Some("ROLLED_BACK"), Locale::ZhTw);
        assert_eq!(tw.kind, StatusKind::Error);
        for message in ["第 2 筆失敗", "第 2 行", "成功 1 筆", "已回滾"] {
            assert!(
                tw.text.contains(message),
                "missing {message:?} in {:?}",
                tw.text
            );
        }

        let en = script_status("FAILED", &log, 1, Some("ROLLED_BACK"), Locale::En);
        assert_eq!(en.kind, StatusKind::Error);
        for message in [
            "Statement #2 failed",
            "line 2",
            "1 succeeded",
            "Rolled back",
        ] {
            assert!(
                en.text.contains(message),
                "missing {message:?} in {:?}",
                en.text
            );
        }
        assert!(!contains_cjk(&en.text));

        for &locale in Locale::ALL {
            assert_eq!(
                script_status("SUCCESS", &log[..1], 1, None, locale).kind,
                StatusKind::Success
            );
        }
    }

    #[test]
    fn sql_contains_ddl_detects_single_and_batch_ddl_statements() {
        assert!(sql_contains_ddl(
            "CREATE TABLE demo_users (id INT PRIMARY KEY)",
            DbType::PostgreSql,
            None
        ));
        assert!(sql_contains_ddl(
            "ALTER TABLE demo_users ADD COLUMN email TEXT",
            DbType::MySql,
            None
        ));
        assert!(sql_contains_ddl(
            "DROP VIEW IF EXISTS v_active_users",
            DbType::Sqlite,
            None
        ));
        assert!(sql_contains_ddl(
            "SELECT 1; CREATE INDEX idx_demo ON demo_users(id);",
            DbType::PostgreSql,
            None
        ));
        assert!(!sql_contains_ddl(
            "SELECT * FROM demo_users",
            DbType::PostgreSql,
            None
        ));
        assert!(!sql_contains_ddl(
            "INSERT INTO demo_users (id) VALUES (1)",
            DbType::MySql,
            None
        ));
        assert!(!sql_contains_ddl(
            "UPDATE demo_users SET email = 'a@b.c' WHERE id = 1",
            DbType::PostgreSql,
            None
        ));
        assert!(!sql_contains_ddl("   ", DbType::Sqlite, None));
    }

    use gpui_kit::{TestAppContext, base::Root, px, size};
    use zql_core::{ConnectionRequest, DriverMode, Environment};
    use zql_dialects::DialectRegistry;
    use zql_store::Store;

    fn sqlite_conn_req(name: &str, jdbc_url: &str, readonly: bool) -> ConnectionRequest {
        ConnectionRequest {
            name: name.into(),
            db_type: DbType::Sqlite,
            jdbc_url: jdbc_url.into(),
            username: String::new(),
            password: None,
            environment: Environment::Dev,
            readonly,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: Some("main".into()),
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
        assert!(pred(cx), "condition not met within {timeout:?}");
    }

    #[test]
    fn ui04_script_status_treats_cancelled_neutrally() {
        let log = [zql_engine::SqlStatementResult {
            index: 0,
            sql: "SELECT 1".into(),
            start_line: 1,
            end_line: 1,
            status: "SUCCESS".into(),
            result: None,
            error: None,
        }];
        for &locale in Locale::ALL {
            let st = script_status("CANCELLED", &log, 12, None, locale);
            assert_eq!(st.kind, StatusKind::Info);
            assert!(st.detail.is_none());
            assert!(
                st.text
                    .contains(WorkspaceMsg::SqlCancelledStatus.get(locale))
            );
        }
    }

    #[gpui_kit::test]
    fn p1_4_p1_5_p1_6_ui02_ui03_ui05_ui06_ui07_workspace_execution_tx_and_guards(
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
            "zql-ui-sql-ws-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db1_url = format!("jdbc:sqlite:{}", dir.join("one.sqlite").display());
        let db2_url = format!("jdbc:sqlite:{}", dir.join("two.sqlite").display());

        let store = Arc::new(Store::open_in_memory("workspace-regression-test").unwrap());
        let conn1 = store
            .create_connection(&sqlite_conn_req("db-one", &db1_url, false))
            .unwrap();
        let conn2 = store
            .create_connection(&sqlite_conn_req("db-two-ro", &db2_url, true))
            .unwrap();
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        rt.block_on(async {
            engine
                .sql
                .execute(
                    &SqlExecuteRequest {
                        connection_id: conn1.id,
                        sql: "CREATE TABLE items (id INT PRIMARY KEY, name TEXT);".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            for i in 1..=6 {
                engine
                    .sql
                    .execute(
                        &SqlExecuteRequest {
                            connection_id: conn1.id,
                            sql: format!("INSERT INTO items VALUES ({i}, 'row-{i}');"),
                            ..Default::default()
                        },
                        false,
                    )
                    .await
                    .unwrap();
            }
        });

        let tab_id = DocumentTabId::Sql("ws-reg-1".into());
        let mut ws_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1280.), px(780.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn1.clone(), conn2.clone()];
                s.tabs.push(DocumentTab {
                    id: tab_id.clone(),
                    title: "SQL".into(),
                    connection_id: conn1.id,
                    execution_schema: Some("main".into()),
                    dirty: false,
                    initial_sql: None,
                });
                s.active_tab_id = Some(tab_id.clone());
                s
            });
            let ws = cx.new(|cx| {
                SqlWorkspaceView::new(
                    tab_id.clone(),
                    conn1.id,
                    Some("main".into()),
                    Some("SELECT id, name FROM items ORDER BY id".into()),
                    engine.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            ws_slot = Some(ws.clone());
            state_slot = Some(state);
            Root::new(ws, window, cx)
        });
        let ws = ws_slot.unwrap();
        let state = state_slot.unwrap();

        // 1. P1-6 + UI-02: Blocking overlay prevents Format/Execute/Explain
        cx.update_window(window.into(), |_, window, cx| {
            state.update(cx, |s, _| {
                s.set_local_modal_active("external-test-modal", true);
            });
            assert!(ws.read(cx).is_blocked_by_overlay(cx));
            ws.update(cx, |w, cx| {
                w.trigger_execute(false, window, cx);
                assert!(!w.running, "blocked overlay must prevent execution");
            });
            state.update(cx, |s, _| {
                s.set_local_modal_active("external-test-modal", false);
            });
            assert!(!ws.read(cx).is_blocked_by_overlay(cx));
        })
        .unwrap();

        // 2. P1-5: Begin manual transaction, insert uncommitted row with `:name` param, then page inside tx!
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.page_size = 5;
                w.trigger_begin_tx(cx);
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !ws.read(cx).running && ws.read(cx).active_tx.is_some())
        });

        let mut ins_params = HashMap::new();
        ins_params.insert(
            "name".to_string(),
            CellValue::String("tx_uncommitted".into()),
        );
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.execute_with_confirmations(
                    "INSERT INTO items (id, name) VALUES (7, :name)".into(),
                    false,
                    Some(ins_params),
                    None,
                    false,
                    cx,
                );
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !ws.read(cx).running
                    && ws
                        .read(cx)
                        .active_tx
                        .as_ref()
                        .is_some_and(|tx| tx.statement_count >= 1)
            })
        });

        // Query inside tx with `:target` param to verify execute_in_transaction_with_params works!
        let mut q_params = HashMap::new();
        q_params.insert(
            "target".to_string(),
            CellValue::String("tx_uncommitted".into()),
        );
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.execute_with_confirmations(
                    "SELECT id, name FROM items WHERE name = :target".into(),
                    false,
                    Some(q_params),
                    None,
                    false,
                    cx,
                );
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !ws.read(cx).running && ws.read(cx).results.read(cx).active_result().is_some()
            })
        });
        cx.update(|cx| {
            let res = ws.read(cx).results.read(cx).active_result().unwrap();
            assert_eq!(res.rows.len(), 1);
            assert_eq!(res.rows[0][0], CellValue::Int(7));
            assert_eq!(res.rows[0][1], CellValue::String("tx_uncommitted".into()));
            assert!(
                state.read(cx).tab_status(&tab_id).is_some(),
                "UI-03: tab status must be recorded on execution completion"
            );
        });

        // Now run a pageable SELECT inside tx and load page 2 (offset=5) -> MUST see uncommitted row 7!
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.execute_with_confirmations(
                    "SELECT id, name FROM items ORDER BY id".into(),
                    false,
                    None,
                    None,
                    false,
                    cx,
                );
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !ws.read(cx).running
                    && ws
                        .read(cx)
                        .results
                        .read(cx)
                        .active_result()
                        .is_some_and(|r| r.rows.len() == 5)
            })
        });

        cx.update(|cx| {
            ws.update(cx, |w, cx| w.load_page(5, TableQuery::default(), cx));
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !ws.read(cx).running
                    && ws
                        .read(cx)
                        .results
                        .read(cx)
                        .active_result()
                        .is_some_and(|r| r.offset == 5)
            })
        });
        cx.update(|cx| {
            let res = ws.read(cx).results.read(cx).active_result().unwrap();
            assert_eq!(
                res.rows.len(),
                2,
                "in-tx pagination must see rows 6 AND uncommitted row 7"
            );
            assert_eq!(res.rows[1][0], CellValue::Int(7));
        });

        // Rollback tx cleanly
        cx.update(|cx| ws.update(cx, |w, cx| w.trigger_finish_tx(false, cx)));
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !ws.read(cx).running && ws.read(cx).active_tx.is_none())
        });

        // 3. UI-07: Switching schema keeps existing result locked to original (conn1, "main")
        cx.update(|cx| {
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::SelectTabSchema {
                    tab_id: tab_id.clone(),
                    schema: Some("temp".into()),
                });
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let w = ws.read(cx);
            assert_eq!(w.execution_schema.as_deref(), Some("temp"));
            assert_eq!(
                w.locked_result_target(cx),
                (conn1.id, Some("main".into())),
                "UI-07: result origin must stay locked to original schema after schema switch"
            );
        });

        // 4. P1-4 + UI-06 + UI-05: Switching connection to readonly conn2 clears old results/params & disables manual tx!
        cx.update(|cx| {
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::SelectTabConnection {
                    tab_id: tab_id.clone(),
                    connection_id: conn2.id,
                    schema: Some("main".into()),
                });
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let w = ws.read(cx);
            assert_eq!(w.connection_id, conn2.id);
            assert!(w.last_executed_sql.is_empty());
            assert!(w.last_params.is_empty());
            assert!(w.result_connection_id.is_none());
            assert!(w.results.read(cx).active_result().is_none());
            assert!(state.read(cx).tab_status(&tab_id).is_none());
            // UI-05: Readonly connection disables sql.tx.begin in header dock
            let begin_action = state
                .read(cx)
                .header_dock
                .actions
                .iter()
                .find(|a| a.id == "sql.tx.begin")
                .expect("sql.tx.begin dock action must exist");
            assert!(
                begin_action.disabled,
                "UI-05: readonly connection must disable begin tx"
            );
        });
        // Calling trigger_begin_tx on readonly connection must be refused immediately
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.trigger_begin_tx(cx);
                assert!(!w.running);
                assert!(w.active_tx.is_none());
            });
        });

        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui_kit::test]
    fn p2_13_p06_stale_tx_finish_allows_close_and_exec_clears_and_recovers_server_tx(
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
            "zql-ui-sql-tx-stale-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_url = format!("jdbc:sqlite:{}", dir.join("tx.sqlite").display());
        let store = Arc::new(Store::open_in_memory("workspace-stale-tx-test").unwrap());
        let conn = store
            .create_connection(&sqlite_conn_req("tx-db", &db_url, false))
            .unwrap();
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        // Open a real server-side transaction so we can test P-06 recovery!
        let real_tx = rt
            .block_on(async {
                engine
                    .sql
                    .begin_transaction(conn.id, Some("main".into()), "desktop", None)
                    .await
            })
            .unwrap();

        let tab_id = DocumentTabId::Sql("ws-stale-tx".into());
        let mut ws_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1200.), px(720.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn.clone()];
                s.tabs.push(DocumentTab {
                    id: tab_id.clone(),
                    title: "SQL".into(),
                    connection_id: conn.id,
                    execution_schema: Some("main".into()),
                    dirty: false,
                    initial_sql: None,
                });
                s.active_tab_id = Some(tab_id.clone());
                s
            });
            let ws = cx.new(|cx| {
                SqlWorkspaceView::new(
                    tab_id.clone(),
                    conn.id,
                    Some("main".into()),
                    Some("SELECT 1".into()),
                    engine.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            ws_slot = Some(ws.clone());
            state_slot = Some(state);
            Root::new(ws, window, cx)
        });
        let ws = ws_slot.unwrap();
        let state = state_slot.unwrap();

        // P-06: Execute against a bogus/expired active_tx id -> must clear stale tx and recover real_tx from server!
        cx.update(|cx| {
            ws.update(cx, |w, cx| {
                w.active_tx = Some(SqlTransactionInfo {
                    id: "expired-tx-id-999".into(),
                    connection_id: conn.id,
                    schema_name: Some("main".into()),
                    actor: "desktop".into(),
                    statement_count: 1,
                    started_at: String::new(),
                    last_used_at: String::new(),
                    idle_timeout_seconds: 300,
                });
                w.execute_with_confirmations("SELECT 1".into(), false, None, None, false, cx);
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !ws.read(cx).running
                    && ws
                        .read(cx)
                        .active_tx
                        .as_ref()
                        .is_some_and(|tx| tx.id == real_tx.id)
            })
        });

        // Finish real_tx on server behind the UI's back, then close_confirmed -> P2-13 must close tab despite TransactionNotFound!
        rt.block_on(async {
            let _ = engine
                .sql
                .finish_transaction(&real_tx.id, false, "desktop")
                .await;
        });

        cx.update(|cx| {
            ws.update(cx, |w, cx| w.close_confirmed(cx));
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !state.read(cx).tabs.iter().any(|t| t.id == tab_id))
        });

        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui_kit::test]
    fn p1_dialect_aware_param_modal_and_direct_close_tab_overlay_cleanup(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let store = Arc::new(Store::open_in_memory("workspace-dialect-params-close-test").unwrap());
        let sqlite_conn = store
            .create_connection(&sqlite_conn_req(
                "sqlite-param",
                "jdbc:sqlite::memory:",
                false,
            ))
            .unwrap();
        let mysql_conn = store
            .create_connection(&ConnectionRequest {
                name: "mysql-param".into(),
                db_type: DbType::MySql,
                jdbc_url: "jdbc:mysql://localhost:3306/demo".into(),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("demo".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        let tab_sqlite = DocumentTabId::Sql("ws-param-sqlite".into());
        let tab_mysql = DocumentTabId::Sql("ws-param-mysql".into());
        let mut ws_sqlite_slot = None;
        let mut ws_mysql_slot = None;
        let mut state_slot = None;

        let window = cx.open_window(size(px(1200.), px(720.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![sqlite_conn.clone(), mysql_conn.clone()];
                s.tabs.push(DocumentTab {
                    id: tab_sqlite.clone(),
                    title: "SQLite".into(),
                    connection_id: sqlite_conn.id,
                    execution_schema: Some("main".into()),
                    dirty: false,
                    initial_sql: None,
                });
                s.tabs.push(DocumentTab {
                    id: tab_mysql.clone(),
                    title: "MySQL".into(),
                    connection_id: mysql_conn.id,
                    execution_schema: Some("demo".into()),
                    dirty: false,
                    initial_sql: None,
                });
                s.active_tab_id = Some(tab_sqlite.clone());
                s
            });
            let ws_sqlite = cx.new(|cx| {
                SqlWorkspaceView::new(
                    tab_sqlite.clone(),
                    sqlite_conn.id,
                    Some("main".into()),
                    Some("SELECT '\\' AS bs, :id".into()),
                    engine.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            let ws_mysql = cx.new(|cx| {
                SqlWorkspaceView::new(
                    tab_mysql.clone(),
                    mysql_conn.id,
                    Some("demo".into()),
                    Some("SELECT 1 # :note".into()),
                    engine.clone(),
                    state.clone(),
                    window,
                    cx,
                )
            });
            ws_sqlite_slot = Some(ws_sqlite.clone());
            ws_mysql_slot = Some(ws_mysql);
            state_slot = Some(state);
            Root::new(ws_sqlite, window, cx)
        });
        let ws_sqlite = ws_sqlite_slot.unwrap();
        let ws_mysql = ws_mysql_slot.unwrap();
        let state = state_slot.unwrap();

        // 1. SQLite: `\` is NOT an escape inside `'...'`, so `:id` MUST open SqlParameterModal
        cx.update_window(window.into(), |_, window, cx| {
            ws_sqlite.update(cx, |w, cx| w.trigger_execute(false, window, cx));
            let modal_open = ws_sqlite
                .read(cx)
                .param_modal
                .as_ref()
                .is_some_and(|m| m.read(cx).is_open());
            assert!(
                modal_open,
                "SQLite `SELECT '\\' AS bs, :id` must prompt for :id parameter"
            );
            assert!(state.read(cx).has_blocking_overlay());
        })
        .unwrap();

        // 2. Direct WorkbenchEvent::CloseTab (e.g. CloseOtherTabs / CloseAllTabs) MUST clear local overlays & running guards!
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                s.set_tab_running_guard(&tab_sqlite, "sql_workspace", true);
                cx.emit(WorkbenchEvent::CloseTab(tab_sqlite.clone()));
            });
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(
                !state.read(cx).has_blocking_overlay(),
                "CloseTab must clear open local modals so remaining tabs are not deadlocked"
            );
            assert!(
                !state.read(cx).is_tab_running_guarded(&tab_sqlite),
                "CloseTab must clear running guards"
            );
        });

        // 3. MySQL: `# :note` is a line comment, so trigger_execute must NOT open SqlParameterModal
        assert!(
            SqlParameters::parse_for_dialect("SELECT 1 # :note", DbType::MySql).is_empty(),
            "MySQL # comment must not be parsed as parameter"
        );
        assert_eq!(
            SqlParameters::parse_for_dialect("SELECT '\\' AS bs, :id", DbType::Sqlite),
            vec!["id".to_string()]
        );
        cx.update_window(window.into(), |_, window, cx| {
            ws_mysql.update(cx, |w, cx| w.trigger_execute(false, window, cx));
            assert!(
                ws_mysql.read(cx).param_modal.is_none(),
                "MySQL `SELECT 1 # :note` must NOT open SqlParameterModal"
            );
            // Opening history drawer then emitting CloseTab directly must clear local overlays & cancel
            ws_mysql.update(cx, |w, cx| w.open_history(window, cx));
            assert!(state.read(cx).has_blocking_overlay());
            state.update(cx, |_, cx| {
                cx.emit(WorkbenchEvent::CloseTab(tab_mysql.clone()));
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(
                !state.read(cx).has_blocking_overlay(),
                "CloseTab must clear open local history drawer overlay"
            );
            assert!(
                !state.read(cx).is_tab_running_guarded(&tab_mysql),
                "CloseTab must clear running guards on mysql tab"
            );
        });
        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}
