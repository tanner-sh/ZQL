use crate::{
    runtime::{ensure_production_confirmation, run_on_tokio, update_weak},
    style::{
        action_bar, group_header, modal_header, segmented_sm_item, sub_tab_pill, table_head_strip,
    },
};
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
use zql_core::{
    CellValue, DbType, RoutineParameterMeta, RoutineParameterMode, SchemaObjectKind, SqlResult,
    StatusKind, WorkspaceStatus,
};
use zql_engine::{
    EngineHub, RoutineInvokeRequest, RoutineInvokeResponse, RoutineParamInput, RoutineParamMode,
};
use zql_ui_shell::{
    AppState, DocumentTab, DocumentTabId, FONT_GRID, FONT_SM, ICON_SM, MODAL_WIDE_WIDTH, ROW_GRID,
    ROW_LIST, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    inline_feedback_banner, null_pill, pill_badge, segmented_trough, shortcuts::CloseModal,
    type_chip,
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedRoutineParam {
    pub name: String,
    pub mode: RoutineParamMode,
    pub type_hint: String,
    pub default_value: Option<String>,
}

/// Prefer server-introspected `RoutineParameterMeta` (excluding `RETURN` slots from callable
/// parameters) and fall back to best-effort DDL header parsing only when introspection returned
/// no metadata. Returns `(params, from_introspection)`.
pub fn resolve_routine_params(
    introspected: &[RoutineParameterMeta],
    source_ddl: &str,
) -> (Vec<ParsedRoutineParam>, bool) {
    if !introspected.is_empty() {
        let mut sorted = introspected.to_vec();
        sorted.sort_by_key(|p| p.ordinal_position);
        let mapped = sorted
            .into_iter()
            .filter(|p| p.mode != RoutineParameterMode::Return)
            .map(|p| {
                let mode = match p.mode {
                    RoutineParameterMode::Out => RoutineParamMode::Out,
                    RoutineParameterMode::InOut => RoutineParamMode::InOut,
                    RoutineParameterMode::In | RoutineParameterMode::Return => RoutineParamMode::In,
                };
                ParsedRoutineParam {
                    name: p.name,
                    mode,
                    type_hint: p.data_type,
                    default_value: p.default_value,
                }
            })
            .collect();
        return (mapped, true);
    }
    (extract_routine_params(source_ddl), false)
}

/// Best-effort extraction of `IN` / `OUT` / `INOUT` parameter declarations from a routine DDL header.
pub fn extract_routine_params(ddl: &str) -> Vec<ParsedRoutineParam> {
    let Some(open) = ddl.find('(') else {
        return Vec::new();
    };
    let rest = &ddl[open + 1..];
    let mut depth = 1usize;
    let mut close_pos = None;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close_pos = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = close_pos else {
        return Vec::new();
    };
    let inside = rest[..end].trim();
    if inside.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    for raw_part in split_top_level_commas(inside) {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = part.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let upper0 = tokens[0].to_ascii_uppercase();
        let (mode, name, type_tokens) = if matches!(upper0.as_str(), "IN" | "OUT" | "INOUT") {
            let m = match upper0.as_str() {
                "OUT" => RoutineParamMode::Out,
                "INOUT" => RoutineParamMode::InOut,
                _ => RoutineParamMode::In,
            };
            let name = tokens.get(1).copied().unwrap_or("param").to_string();
            let ty = tokens.get(2..).unwrap_or(&[]).join(" ");
            (m, name, ty)
        } else if tokens.len() >= 2
            && matches!(
                tokens[1].to_ascii_uppercase().as_str(),
                "IN" | "OUT" | "INOUT"
            )
        {
            // Oracle style: `p_id IN NUMBER` or `p_out IN OUT VARCHAR2`
            let upper1 = tokens[1].to_ascii_uppercase();
            let (m, ty_start) = if upper1 == "IN"
                && tokens
                    .get(2)
                    .is_some_and(|t| t.eq_ignore_ascii_case("OUT"))
            {
                (RoutineParamMode::InOut, 3)
            } else if upper1 == "OUT" {
                (RoutineParamMode::Out, 2)
            } else if upper1 == "INOUT" {
                (RoutineParamMode::InOut, 2)
            } else {
                (RoutineParamMode::In, 2)
            };
            let name = tokens[0].to_string();
            let ty = tokens.get(ty_start..).unwrap_or(&[]).join(" ");
            (m, name, ty)
        } else {
            let name = tokens[0].to_string();
            let ty = tokens.get(1..).unwrap_or(&[]).join(" ");
            (RoutineParamMode::In, name, ty)
        };

        out.push(ParsedRoutineParam {
            name: name.trim_matches(|c| matches!(c, '`' | '"' | '[' | ']')).to_string(),
            mode,
            type_hint: type_tokens,
            default_value: None,
        });
    }
    out
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Build an invocation SQL script for dispatching a long-running routine to Command Window.
pub fn build_background_call_sql(
    db_type: DbType,
    kind: SchemaObjectKind,
    schema: Option<&str>,
    name: &str,
    params: &[RoutineParamInput],
) -> String {
    let target = match schema.filter(|s| !s.is_empty()) {
        Some(sc) => format!("{sc}.{name}"),
        None => name.to_string(),
    };
    let args = params
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            if p.mode == RoutineParamMode::Out {
                if db_type.is_mysql_compatible() {
                    let clean: String = p
                        .name
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    let var = if clean.is_empty() {
                        format!("out_{idx}")
                    } else {
                        clean
                    };
                    return format!("@_zql_out_{var}");
                }
                return "NULL".to_string();
            }
            match &p.value {
                CellValue::Null => "NULL".to_string(),
                CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
                CellValue::Int(n) => n.to_string(),
                CellValue::Float(n) => n.to_string(),
                CellValue::String(s) => format!("'{}'", s.replace('\'', "''")),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    match kind {
        SchemaObjectKind::Function => {
            if db_type.is_oracle_family() {
                format!("SELECT {target}({args}) AS return_value FROM DUAL;")
            } else {
                format!("SELECT {target}({args}) AS return_value;")
            }
        }
        _ => match db_type {
            DbType::SqlServer => format!("EXEC {target} {args};"),
            _ => format!("CALL {target}({args});"),
        },
    }
}

struct ParamRowState {
    id: usize,
    name_input: Entity<InputState>,
    mode: RoutineParamMode,
    type_hint: String,
    value_input: Entity<InputState>,
    is_null: bool,
}

/// Modal for invoking stored procedures and functions with `IN`/`OUT`/`INOUT` parameters,
/// explicit `NULL` toggles, foreground execution with cancellation, background dispatch to
/// Command Window, return value, multiple result sets, and `SQLWarning`/`DBMS_OUTPUT` output.
pub struct RoutineInvokeModal {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    focus_handle: Option<FocusHandle>,
    was_open: bool,
    connection_id: i64,
    schema_name: Option<String>,
    kind: SchemaObjectKind,
    routine_name: String,
    open: bool,

    params: Vec<ParamRowState>,
    params_from_introspection: bool,
    next_id: usize,
    active_execution_id: Option<String>,
    running: bool,
    error: Option<String>,
    response: Option<RoutineInvokeResponse>,
    active_result_tab: usize,
    _app_state_sub: Option<Subscription>,
}

impl RoutineInvokeModal {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
    ) -> Self {
        Self {
            engine,
            app_state,
            focus_handle: None,
            was_open: false,
            connection_id,
            schema_name: None,
            kind: SchemaObjectKind::Procedure,
            routine_name: String::new(),
            open: false,
            params: Vec::new(),
            params_from_introspection: false,
            next_id: 1,
            active_execution_id: None,
            running: false,
            error: None,
            response: None,
            active_result_tab: 0,
            _app_state_sub: None,
        }
    }

    pub(crate) fn ensure_app_state_observed(&mut self, cx: &mut Context<Self>) {
        if self._app_state_sub.is_none() {
            self._app_state_sub = Some(cx.observe(&self.app_state, |_, _, cx| cx.notify()));
        }
    }

    pub fn open_for(
        &mut self,
        schema_name: Option<String>,
        kind: SchemaObjectKind,
        routine_name: String,
        source_ddl: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_for_with_metadata(schema_name, kind, routine_name, &[], source_ddl, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_for_with_metadata(
        &mut self,
        schema_name: Option<String>,
        kind: SchemaObjectKind,
        routine_name: String,
        introspected: &[RoutineParameterMeta],
        source_ddl: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_app_state_observed(cx);
        self.schema_name = schema_name;
        self.kind = kind;
        self.routine_name = routine_name;
        self.open = true;
        self.running = false;
        self.active_execution_id = None;
        self.error = None;
        self.response = None;
        self.active_result_tab = 0;
        self.params.clear();

        let (resolved, from_introspection) = resolve_routine_params(introspected, source_ddl);
        self.params_from_introspection = from_introspection;
        for parsed in resolved {
            let id = self.alloc_id();
            let name_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("参数名")
                    .default_value(parsed.name)
            });
            let default_val = parsed.default_value.clone();
            let value_input = cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder("输入参数值...");
                if let Some(dv) = default_val {
                    st = st.default_value(dv);
                }
                st
            });
            self.params.push(ParamRowState {
                id,
                name_input,
                mode: parsed.mode,
                type_hint: parsed.type_hint,
                value_input,
                is_null: false,
            });
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn add_param(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.alloc_id();
        let idx = self.params.len() + 1;
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("参数名")
                .default_value(format!("p_{idx}"))
        });
        let value_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入参数值..."));
        self.params.push(ParamRowState {
            id,
            name_input,
            mode: RoutineParamMode::In,
            type_hint: String::new(),
            value_input,
            is_null: false,
        });
        cx.notify();
    }

    fn collect_params(&self, cx: &gpui_kit::App) -> Vec<RoutineParamInput> {
        self.params
            .iter()
            .map(|p| {
                let name = p.name_input.read(cx).value().trim().to_string();
                let value = if p.is_null || p.mode == RoutineParamMode::Out {
                    CellValue::Null
                } else {
                    CellValue::String(p.value_input.read(cx).value().to_string())
                };
                RoutineParamInput {
                    name,
                    mode: p.mode,
                    value,
                }
            })
            .collect()
    }

    fn invoke_foreground(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let exec_id = Uuid::new_v4().to_string();
        let params = self.collect_params(cx);
        self.running = true;
        self.active_execution_id = Some(exec_id.clone());
        self.error = None;
        self.response = None;
        self.active_result_tab = 0;
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let kind = self.kind;
        let schema = self.schema_name.clone();
        let name = self.routine_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("调用{} ({name})", kind.label()),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.running = false;
                        this.active_execution_id = None;
                        cx.notify();
                    });
                    return;
                }
            };

            let res = run_on_tokio(async move {
                engine
                    .routines
                    .invoke(&RoutineInvokeRequest {
                        connection_id: conn_id,
                        kind,
                        schema_name: schema,
                        name,
                        params,
                        execution_id: Some(exec_id),
                        timeout_secs: Some(60),
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.running = false;
                this.active_execution_id = None;
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format!(
                                        "{}调用完成（{} ms）",
                                        this.routine_name, resp.elapsed_ms
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.response = Some(resp);
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_foreground(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exec_id) = self.active_execution_id.clone() else {
            return;
        };
        let engine = self.engine.clone();
        cx.spawn_in(window, async move |_, _| {
            run_on_tokio(async move {
                let _ = engine.executions.cancel(&exec_id).await;
            })
            .await;
        })
        .detach();
    }

    /// Dispatch a routine invocation to a Command Window tab for background execution.
    fn invoke_background(&mut self, cx: &mut Context<Self>) {
        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite);
        let params = self.collect_params(cx);
        let call_sql = build_background_call_sql(
            db_type,
            self.kind,
            self.schema_name.as_deref(),
            &self.routine_name,
            &params,
        );
        let tab = DocumentTab {
            id: DocumentTabId::CommandWindow(format!("cmd-routine-{}", Uuid::new_v4().simple())),
            title: format!("命令窗口: {}", self.routine_name),
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: Some(call_sql),
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: format!("已派发 {} 至后台命令窗口执行", self.routine_name),
                    detail: None,
                },
                cx,
            );
        });
        self.open = false;
        cx.notify();
    }

    fn render_result_set(rs: &SqlResult, tokens: &ThemeTokens) -> impl IntoElement {
        let header = div()
            .h(px(ROW_GRID))
            .px(px(SPACE_MD))
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .text_size(px(FONT_SM))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(ThemeTokens::color(tokens.text_secondary))
            .children(
                rs.columns
                    .iter()
                    .map(|c| div().w(px(130.0)).flex_shrink_0().truncate().child(c.label.clone())),
            );

        let body_rows = rs.rows.iter().take(200).map(|row| {
            div()
                .h(px(ROW_GRID))
                .px(px(SPACE_MD))
                .bg(ThemeTokens::color(tokens.surface))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .text_size(px(FONT_GRID))
                .children(row.iter().map(|v| {
                    if v.is_null() {
                        div()
                            .w(px(130.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .child(null_pill(false, tokens))
                            .into_any_element()
                    } else {
                        div()
                            .w(px(130.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(v.as_display_string())
                            .into_any_element()
                    }
                }))
        });

        div()
            .w_full()
            .border_y_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("routine-rs-scroll")
                    .max_h(px(180.0))
                    .overflow_scrollbar()
                    .child(div().flex().flex_col().children(body_rows)),
            )
    }
}

impl Render for RoutineInvokeModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        let fh = self
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if !self.was_open {
            self.was_open = true;
            window.focus(&fh, cx);
        }
        let tokens = self.app_state.read(cx).tokens();

        let param_head = (!self.params.is_empty()).then(|| {
            table_head_strip(&tokens)
                .px(px(SPACE_SM))
                .gap(px(SPACE_SM))
                .child(div().w(px(140.0)).flex_shrink_0().child("参数名"))
                .child(div().w(px(148.0)).flex_shrink_0().child("参数方向"))
                .child(div().w(px(110.0)).flex_shrink_0().child("数据类型"))
                .child(div().flex_1().min_w_0().child("参数值"))
                .child(div().w(px(56.0)).flex_shrink_0().child("置空"))
                .child(div().w(px(28.0)).flex_shrink_0())
        });

        let param_empty = self.params.is_empty().then(|| {
            div()
                .py(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child("当前例程无入参签名，可直接调用，或点击右上角「添加参数」手动添加。")
        });

        let param_rows = self.params.iter().map(|p| {
            let pid = p.id;
            let mode = p.mode;
            let is_null = p.is_null;
            let is_out_only = mode == RoutineParamMode::Out;
            div()
                .w_full()
                .min_h(px(ROW_LIST))
                .px(px(SPACE_SM))
                .py(px(SPACE_XS))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .child(Input::new(&p.name_input).small()),
                )
                .child(
                    div().w(px(148.0)).flex_shrink_0().child(
                        segmented_trough(&tokens)
                            .child(
                                segmented_sm_item(
                                    ("ri-m-in", pid),
                                    "IN",
                                    mode == RoutineParamMode::In,
                                    false,
                                    &tokens,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::In;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                segmented_sm_item(
                                    ("ri-m-out", pid),
                                    "OUT",
                                    mode == RoutineParamMode::Out,
                                    false,
                                    &tokens,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::Out;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .child(
                                segmented_sm_item(
                                    ("ri-m-inout", pid),
                                    "INOUT",
                                    mode == RoutineParamMode::InOut,
                                    false,
                                    &tokens,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::InOut;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ),
                    ),
                )
                .child(
                    div()
                        .w(px(110.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .child(if p.type_hint.is_empty() {
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child("-")
                                .into_any_element()
                        } else {
                            type_chip(p.type_hint.clone(), &tokens).into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&p.value_input).small().disabled(is_null || is_out_only)),
                )
                .child(
                    div().w(px(56.0)).flex_shrink_0().child(
                        Button::new(("ri-null", pid))
                            .small()
                            .w_full()
                            .label("NULL")
                            .disabled(is_out_only)
                            .when(is_null, |b| b.warning())
                            .when(!is_null, |b| b.ghost())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(row) = this.params.iter_mut().find(|r| r.id == pid) {
                                    row.is_null = !row.is_null;
                                    cx.notify();
                                }
                            })),
                    ),
                )
                .child(
                    div().w(px(28.0)).flex_shrink_0().child(
                        Button::new(("ri-del", pid))
                            .ghost()
                            .small()
                            .icon(IconName::Trash)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.params.retain(|r| r.id != pid);
                                cx.notify();
                            })),
                    ),
                )
        });

        let response_section = self.response.as_ref().map(|resp| {
            let console_text = resp.output_lines.join("\n");
            let rs_count = resp.result_sets.len();
            let active_rs = resp.result_sets.get(self.active_result_tab);

            div()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .child(pill_badge(
                            format!("执行耗时 {} ms", resp.elapsed_ms),
                            tokens.success,
                            tokens.surface_inset,
                        ))
                        .when_some(resp.return_value.clone(), |d, rv| {
                            d.child(pill_badge(
                                format!(
                                    "返回值：{}",
                                    if rv.is_null() {
                                        "NULL".to_string()
                                    } else {
                                        rv.as_display_string()
                                    }
                                ),
                                tokens.primary,
                                tokens.primary_soft,
                            ))
                        }),
                )
                .when(!resp.warnings.is_empty(), |d| {
                    d.child(
                        div()
                            .p(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                            .border_1()
                            .border_color(ThemeTokens::color_alpha(tokens.warning, 0.35))
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        Icon::new(IconName::TriangleAlert)
                                            .size(px(ICON_SM))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.warning)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(format!("执行警告 ({})", resp.warnings.len())),
                                    ),
                            )
                            .children(resp.warnings.iter().map(|w| {
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!("• {w}"))
                            })),
                    )
                })
                .when(!resp.out_params.is_empty(), |d| {
                    d.child(
                        div()
                            .p(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .flex()
                            .flex_wrap()
                            .gap(px(SPACE_MD))
                            .children(resp.out_params.iter().map(|(k, v)| {
                                pill_badge(
                                    format!("{k} = {v}"),
                                    tokens.text,
                                    tokens.surface,
                                )
                            })),
                    )
                })
                .when(rs_count > 0, |d| {
                    let tab_bar = div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .children((0..rs_count).map(|i| {
                            let active = self.active_result_tab == i;
                            sub_tab_pill(
                                ("routine-rs-tab", i),
                                format!("结果集 {}", i + 1),
                                active,
                                &tokens,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.active_result_tab = i;
                                    cx.notify();
                                }),
                            )
                        }));

                    let mut box_el = div().flex().flex_col().gap(px(SPACE_SM));
                    if rs_count > 1 {
                        box_el = box_el.child(tab_bar);
                    }
                    if let Some(rs) = active_rs {
                        box_el = box_el.child(Self::render_result_set(rs, &tokens));
                    }
                    d.child(box_el)
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_XS))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "控制台输出 / SQLWarning / DBMS_OUTPUT ({})",
                                            resp.output_lines.len()
                                        )),
                                )
                                .when(!console_text.is_empty(), |d| {
                                    let txt = console_text.clone();
                                    d.child(
                                        Button::new("ri-copy-out")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label("复制输出")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    txt.clone(),
                                                ));
                                            }),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("ri-console-scroll")
                                .min_h_0()
                                .max_h(px(120.0))
                                .p(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .overflow_y_scrollbar()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(if console_text.is_empty() {
                                    tokens.text_muted
                                } else {
                                    tokens.text
                                }))
                                .child(if console_text.is_empty() {
                                    "（无警告或 DBMS_OUTPUT 输出）".to_string()
                                } else {
                                    console_text
                                }),
                        ),
                )
        });

        div()
            .id("routine-invoke-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&fh)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if !this.running {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && !this.running {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if !this.running {
                        this.close(cx);
                    }
                }),
            )
            .child(
                div()
                    .id("routine-invoke-card")
                    .w(px(MODAL_WIDE_WIDTH))
                    .max_h(px(680.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(modal_header(
                        IconName::Play,
                        format!("调用{} — {}", self.kind.label(), self.routine_name),
                        Button::new("ri-close")
                            .ghost()
                            .small()
                            .icon(ComponentIconName::Close)
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .into_any_element(),
                        &tokens,
                    ))
                    .child(
                        div()
                            .id("ri-body-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(SPACE_XL))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XL))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(group_header(
                                                format!("参数列表 ({})", self.params.len()),
                                                None,
                                                Some(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .child(pill_badge(
                                                            if self.params_from_introspection {
                                                                "服务端自省"
                                                            } else {
                                                                "DDL 解析"
                                                            },
                                                            if self.params_from_introspection {
                                                                tokens.success
                                                            } else {
                                                                tokens.text_secondary
                                                            },
                                                            tokens.surface_inset,
                                                        ))
                                                        .child(
                                                            Button::new("ri-add-param")
                                                                .ghost()
                                                                .small()
                                                                .icon(IconName::Plus)
                                                                .label("添加参数")
                                                                .disabled(self.running)
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.add_param(window, cx);
                                                                    },
                                                                )),
                                                        )
                                                        .into_any_element(),
                                                ),
                                                &tokens,
                                            ))
                                            .children(param_head)
                                            .children(param_empty)
                                            .children(param_rows),
                                    )
                                    .when_some(self.error.clone(), |d, err| {
                                        d.child(inline_feedback_banner(false, err, &tokens))
                                    })
                                    .when_some(response_section, |d, sec| d.child(sec)),
                            ),
                    )
                    .child(
                        action_bar(&tokens)
                            .child(
                                Button::new("ri-bg-invoke")
                                    .outline()
                                    .icon(IconName::Terminal)
                                    .label("后台调用（派发至命令窗口）")
                                    .disabled(self.running)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.invoke_background(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .when(self.running, |d| {
                                        d.child(
                                            Button::new("ri-cancel-exec")
                                                .danger()
                                                .icon(IconName::Square)
                                                .label("取消执行")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.cancel_foreground(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("ri-close-btn")
                                            .ghost()
                                            .label("关闭")
                                            .disabled(self.running)
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    )
                                    .child(
                                        Button::new("ri-fg-invoke")
                                            .primary()
                                            .icon(IconName::Play)
                                            .label("前台立即调用")
                                            .loading(self.running)
                                            .disabled(self.running)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.invoke_foreground(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

trait RoutineWhenExt: Sized {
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

impl RoutineWhenExt for gpui_kit::Div {}
impl RoutineWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_mysql_pg_and_oracle_routine_parameters() {
        let mysql = "CREATE PROCEDURE calc_total(IN p_user INT, INOUT p_sum DECIMAL(10,2), OUT p_msg VARCHAR(64)) BEGIN END";
        let params = extract_routine_params(mysql);
        assert_eq!(params.len(), 3);
        assert_eq!(params[0].name, "p_user");
        assert_eq!(params[0].mode, RoutineParamMode::In);
        assert_eq!(params[1].mode, RoutineParamMode::InOut);
        assert_eq!(params[2].mode, RoutineParamMode::Out);

        let oracle = "CREATE OR REPLACE PROCEDURE proc_demo(v_id IN NUMBER, v_res IN OUT VARCHAR2) AS BEGIN NULL; END;";
        let op = extract_routine_params(oracle);
        assert_eq!(op.len(), 2);
        assert_eq!(op[0].name, "v_id");
        assert_eq!(op[0].mode, RoutineParamMode::In);
        assert_eq!(op[1].name, "v_res");
        assert_eq!(op[1].mode, RoutineParamMode::InOut);
    }

    #[test]
    fn builds_dialect_aware_background_call_sql() {
        let sql = build_background_call_sql(
            DbType::Oracle,
            SchemaObjectKind::Function,
            Some("HR"),
            "calc_bonus",
            &[RoutineParamInput {
                name: "emp_id".into(),
                mode: RoutineParamMode::In,
                value: CellValue::Int(101),
            }],
        );
        assert_eq!(sql, "SELECT HR.calc_bonus(101) AS return_value FROM DUAL;");

        // Procedures with OUT parameters preserve positional placeholders
        let mysql_call = build_background_call_sql(
            DbType::MySql,
            SchemaObjectKind::Procedure,
            None,
            "sp_summary",
            &[
                RoutineParamInput {
                    name: "p_id".into(),
                    mode: RoutineParamMode::In,
                    value: CellValue::Int(7),
                },
                RoutineParamInput {
                    name: "p_total".into(),
                    mode: RoutineParamMode::Out,
                    value: CellValue::Null,
                },
            ],
        );
        assert_eq!(mysql_call, "CALL sp_summary(7, @_zql_out_p_total);");

        let pg_call = build_background_call_sql(
            DbType::PostgreSql,
            SchemaObjectKind::Procedure,
            Some("public"),
            "sp_summary",
            &[
                RoutineParamInput {
                    name: "p_id".into(),
                    mode: RoutineParamMode::In,
                    value: CellValue::Int(7),
                },
                RoutineParamInput {
                    name: "p_total".into(),
                    mode: RoutineParamMode::Out,
                    value: CellValue::Null,
                },
            ],
        );
        assert_eq!(pg_call, "CALL public.sp_summary(7, NULL);");
    }

    #[test]
    fn prefers_server_introspected_params_over_ddl_fallback() {
        let introspected = vec![
            RoutineParameterMeta {
                name: "RETURN_VALUE".into(),
                mode: RoutineParameterMode::Return,
                data_type: "INTEGER".into(),
                nullable: false,
                default_value: None,
                ordinal_position: 0,
                specific_name: None,
                remarks: None,
            },
            RoutineParameterMeta {
                name: "p_id".into(),
                mode: RoutineParameterMode::In,
                data_type: "BIGINT".into(),
                nullable: false,
                default_value: Some("42".into()),
                ordinal_position: 1,
                specific_name: None,
                remarks: None,
            },
            RoutineParameterMeta {
                name: "p_out".into(),
                mode: RoutineParameterMode::Out,
                data_type: "VARCHAR(128)".into(),
                nullable: true,
                default_value: None,
                ordinal_position: 2,
                specific_name: None,
                remarks: None,
            },
        ];
        let (params, from_introspection) =
            resolve_routine_params(&introspected, "CREATE FUNCTION foo(x INT) RETURNS INT");
        assert!(from_introspection);
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].name, "p_id");
        assert_eq!(params[0].mode, RoutineParamMode::In);
        assert_eq!(params[0].type_hint, "BIGINT");
        assert_eq!(params[0].default_value.as_deref(), Some("42"));
        assert_eq!(params[1].name, "p_out");
        assert_eq!(params[1].mode, RoutineParamMode::Out);

        // Falls back to DDL parsing when introspection is empty
        let (fallback, from_introspection) = resolve_routine_params(
            &[],
            "CREATE PROCEDURE p_fallback(IN a INT, OUT b TEXT) BEGIN END",
        );
        assert!(!from_introspection);
        assert_eq!(fallback.len(), 2);
        assert_eq!(fallback[0].name, "a");
        assert_eq!(fallback[1].mode, RoutineParamMode::Out);
    }
}
