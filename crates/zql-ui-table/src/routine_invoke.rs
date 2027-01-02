use crate::{
    editable_table::is_valid_decimal_literal,
    i18n::{
        CommonMsg, RoutineInvokeMsg,
        routine_invoke::{
            format_cmd_window_title, format_console_output_heading, format_dispatched_bg_status,
            format_invoke_done_badge, format_invoke_done_status, format_modal_title,
            format_param_list_heading, format_param_type_err, format_prod_invoke_action,
            format_result_set_tab, format_result_set_truncated, format_timeout_bg_hint,
            format_warnings_heading,
        },
    },
    runtime::{copy_text_to_clipboard, ensure_production_confirmation, update_weak},
    style::{accent_sub_tab_pill, constraint_toggle_pill},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;
use zql_client::WorkbenchClient;
use zql_core::{
    CellValue, DbType, ErrorCode, RoutineInvokeRequest, RoutineInvokeResponse, RoutineParamInput,
    RoutineParamMode, RoutineParameterMeta, RoutineParameterMode, SchemaObjectKind, SqlResult,
    StatusKind, WorkspaceStatus, i18n::Locale,
};
use zql_ui_shell::{
    AppState, CONTROL_SM, DocumentTab, DocumentTabId, DropdownOption, DropdownSelect, DropdownTone,
    FONT_GRID, FONT_SM, FONT_XS, ICON_SM, MODAL_WIDE_WIDTH, ModalShell, ROW_GRID, ROW_LIST,
    SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WorkbenchEvent,
    active_mono_font, db_type_badge_for, group_header, inline_feedback_banner, null_pill,
    object_type_badge, status_dot, table_head_strip, tinted_badge, type_chip, zql_icon_button,
    zql_tool_button,
};

/// Directional label and semantic accent for `IN` (cobalt), `OUT` (emerald), and `INOUT` (violet) parameters.
pub const fn routine_param_mode_visual(
    mode: RoutineParamMode,
    tokens: &ThemeTokens,
) -> (&'static str, u32) {
    match mode {
        RoutineParamMode::In => ("→ IN", tokens.primary),
        RoutineParamMode::Out => ("← OUT", tokens.object_sequence),
        RoutineParamMode::InOut => ("⇄ INOUT", tokens.object_routine),
    }
}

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
            let (m, ty_start) =
                if upper1 == "IN" && tokens.get(2).is_some_and(|t| t.eq_ignore_ascii_case("OUT")) {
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
            name: name
                .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
                .to_string(),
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

/// Maximum number of rows rendered inline in `RoutineInvokeModal` before showing a truncation notice.
pub const ROUTINE_RESULT_PREVIEW_LIMIT: usize = 200;

/// Convert a routine parameter's text input into a typed `CellValue` according to its declared SQL
/// `type_hint` (P2-13). Preserves exact decimals with fractional parts / >i64 as `CellValue::String`.
pub fn parse_routine_param_cell_value(
    param_name: &str,
    raw: &str,
    type_hint: &str,
    locale: Locale,
) -> Result<CellValue, String> {
    let trimmed = raw.trim();
    let ty_up = type_hint.trim().to_ascii_uppercase();
    let base_ty = ty_up.split('(').next().unwrap_or(&ty_up).trim();
    if base_ty.is_empty() {
        return Ok(CellValue::from_string(raw));
    }

    let is_unsigned_int = matches!(base_ty, "UINT8" | "UINT16" | "UINT32" | "UINT64")
        || (base_ty.contains("INT")
            && !base_ty.contains("POINT")
            && !base_ty.contains("INTERVAL")
            && ty_up.contains("UNSIGNED"));
    let is_int = matches!(
        base_ty,
        "INT"
            | "INTEGER"
            | "BIGINT"
            | "SMALLINT"
            | "TINYINT"
            | "MEDIUMINT"
            | "INT2"
            | "INT4"
            | "INT8"
            | "SERIAL"
            | "BIGSERIAL"
            | "SMALLSERIAL"
            | "INT16"
            | "INT32"
            | "INT64"
    ) || (base_ty.contains("INT")
        && !base_ty.contains("POINT")
        && !base_ty.contains("INTERVAL"));
    let is_decimal = base_ty.contains("DECIMAL")
        || base_ty.contains("NUMERIC")
        || matches!(base_ty, "DEC" | "FIXED" | "NUMBER" | "MONEY" | "SMALLMONEY");
    let is_float =
        base_ty.contains("FLOAT") || base_ty.contains("DOUBLE") || base_ty.contains("REAL");
    let is_bool = base_ty.contains("BOOL") || base_ty == "BIT";

    if trimmed.is_empty() && (is_unsigned_int || is_int || is_decimal || is_float || is_bool) {
        return Ok(CellValue::Null);
    }

    if is_unsigned_int {
        return match trimmed.parse::<u64>() {
            Ok(n) if n <= i64::MAX as u64 => Ok(CellValue::Int(n as i64)),
            Ok(_) => Ok(CellValue::from_string(trimmed)),
            Err(_) => Err(format_param_type_err(param_name, type_hint, raw, locale)),
        };
    }
    if is_int {
        return match trimmed.parse::<i64>() {
            Ok(n) => Ok(CellValue::Int(n)),
            Err(_) => Err(format_param_type_err(param_name, type_hint, raw, locale)),
        };
    }
    if is_decimal {
        if !is_valid_decimal_literal(trimmed) {
            return Err(format_param_type_err(param_name, type_hint, raw, locale));
        }
        if !trimmed.contains(['.', 'e', 'E'])
            && let Ok(n) = trimmed.parse::<i64>()
        {
            return Ok(CellValue::Int(n));
        }
        return Ok(CellValue::from_string(trimmed));
    }
    if is_float {
        return match trimmed.parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(CellValue::Float(f)),
            _ => Err(format_param_type_err(param_name, type_hint, raw, locale)),
        };
    }
    if is_bool {
        return match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "t" => Ok(CellValue::Bool(true)),
            "false" | "0" | "no" | "f" => Ok(CellValue::Bool(false)),
            _ => Err(format_param_type_err(param_name, type_hint, raw, locale)),
        };
    }
    Ok(CellValue::from_string(raw))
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
                if db_type.is_mysql_compatible() {
                    return format!("@_zql_out_{var}");
                }
                if db_type == DbType::SqlServer {
                    return format!("@{var} OUTPUT");
                }
                if db_type.is_oracle_family() {
                    return format!(":{var} /* OUT */");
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
    _subs: Vec<Subscription>,
}

/// Modal for invoking stored procedures and functions with `IN`/`OUT`/`INOUT` parameters,
/// explicit `NULL` toggles, foreground execution with cancellation, background dispatch to
/// Command Window, return value, multiple result sets, and `SQLWarning`/`DBMS_OUTPUT` output.
pub struct RoutineInvokeModal {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    instance_id: String,
    focus_handle: Option<FocusHandle>,
    was_open: bool,
    connection_id: i64,
    schema_name: Option<String>,
    kind: SchemaObjectKind,
    routine_name: String,
    expected_structure_version: Option<String>,
    open: bool,

    params: Vec<ParamRowState>,
    params_from_introspection: bool,
    next_id: usize,
    active_execution_id: Option<String>,
    running: bool,
    error: Option<String>,
    notice: Option<String>,
    suggest_background: bool,
    response: Option<RoutineInvokeResponse>,
    active_result_tab: usize,
    _app_state_sub: Option<Subscription>,
    _lang_sub: Option<Subscription>,
}

impl RoutineInvokeModal {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
    ) -> Self {
        Self {
            client,
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
            focus_handle: None,
            was_open: false,
            connection_id,
            schema_name: None,
            kind: SchemaObjectKind::Procedure,
            routine_name: String::new(),
            expected_structure_version: None,
            open: false,
            params: Vec::new(),
            params_from_introspection: false,
            next_id: 1,
            active_execution_id: None,
            running: false,
            error: None,
            notice: None,
            suggest_background: false,
            response: None,
            active_result_tab: 0,
            _app_state_sub: None,
            _lang_sub: None,
        }
    }

    fn running_guard_key(&self) -> String {
        format!("routine-invoke:{}", self.instance_id)
    }

    fn modal_guard_key(&self) -> String {
        format!("routine-modal:{}", self.instance_id)
    }

    fn sync_local_modal_guard(&self, cx: &mut Context<Self>) {
        let key = self.modal_guard_key();
        let active = self.open;
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    fn set_running_guard(&self, running: bool, cx: &mut Context<Self>) {
        let key = self.running_guard_key();
        self.app_state.update(cx, |s, _| {
            s.set_global_running_guard(key, running);
        });
    }

    pub(crate) fn clear_guards(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.sync_local_modal_guard(cx);
        if !self.running {
            self.set_running_guard(false, cx);
        }
    }

    pub(crate) fn ensure_app_state_observed(&mut self, cx: &mut Context<Self>) {
        if self._app_state_sub.is_none() {
            self._app_state_sub = Some(cx.observe(&self.app_state, |_, _, cx| cx.notify()));
        }
    }

    fn ensure_lang_subscribed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self._lang_sub.is_none() {
            self._lang_sub = Some(cx.subscribe_in(
                &self.app_state,
                window,
                |this, _, ev: &WorkbenchEvent, window, cx| {
                    if let WorkbenchEvent::LanguageChanged(locale) = ev {
                        this.refresh_input_placeholders(*locale, window, cx);
                        cx.notify();
                    }
                },
            ));
        }
    }

    fn refresh_input_placeholders(
        &self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for p in &self.params {
            p.name_input.update(cx, |inp, cx| {
                inp.set_placeholder(
                    RoutineInvokeMsg::ParamNamePlaceholder.get(locale),
                    window,
                    cx,
                );
            });
            p.value_input.update(cx, |inp, cx| {
                inp.set_placeholder(
                    RoutineInvokeMsg::ParamValuePlaceholder.get(locale),
                    window,
                    cx,
                );
            });
        }
    }

    pub fn set_expected_structure_version(&mut self, version: Option<String>) {
        self.expected_structure_version = version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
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
        self.ensure_lang_subscribed(window, cx);
        let locale = self.app_state.read(cx).locale();
        self.schema_name = schema_name;
        self.kind = kind;
        self.routine_name = routine_name;
        self.expected_structure_version = (!source_ddl.trim().is_empty())
            .then(|| zql_core::schema_object_structure_version(source_ddl));
        self.open = true;
        self.running = false;
        self.active_execution_id = None;
        self.error = None;
        self.notice = None;
        self.suggest_background = false;
        self.response = None;
        self.active_result_tab = 0;
        self.params.clear();

        let (resolved, from_introspection) = resolve_routine_params(introspected, source_ddl);
        self.params_from_introspection = from_introspection;
        for parsed in resolved {
            let id = self.alloc_id();
            let name_input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(RoutineInvokeMsg::ParamNamePlaceholder.get(locale))
                    .default_value(parsed.name)
            });
            let default_val = parsed.default_value.clone();
            let value_input = cx.new(|cx| {
                let mut st = InputState::new(window, cx)
                    .placeholder(RoutineInvokeMsg::ParamValuePlaceholder.get(locale));
                if let Some(dv) = default_val {
                    st = st.default_value(dv);
                }
                st
            });
            let sub_name = cx.subscribe_in(&name_input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
            let sub_val = cx.subscribe_in(&value_input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.params.push(ParamRowState {
                id,
                name_input,
                mode: parsed.mode,
                type_hint: parsed.type_hint,
                value_input,
                is_null: false,
                _subs: vec![sub_name, sub_val],
            });
        }
        self.sync_local_modal_guard(cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.open = false;
        self.sync_local_modal_guard(cx);
        cx.notify();
    }

    fn alloc_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn add_param(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let id = self.alloc_id();
        let idx = self.params.len() + 1;
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(RoutineInvokeMsg::ParamNamePlaceholder.get(locale))
                .default_value(format!("p_{idx}"))
        });
        let value_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(RoutineInvokeMsg::ParamValuePlaceholder.get(locale))
        });
        let sub_name = cx.subscribe_in(&name_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_val = cx.subscribe_in(&value_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.params.push(ParamRowState {
            id,
            name_input,
            mode: RoutineParamMode::In,
            type_hint: String::new(),
            value_input,
            is_null: false,
            _subs: vec![sub_name, sub_val],
        });
        cx.notify();
    }

    /// Collect typed `RoutineParamInput` for live SQL preview (falling back to String on partial typing).
    fn collect_params_for_preview(&self, cx: &gpui_kit::App) -> Vec<RoutineParamInput> {
        let locale = self.app_state.read(cx).locale();
        self.params
            .iter()
            .map(|p| {
                let name = p.name_input.read(cx).value().trim().to_string();
                let value = if p.is_null || p.mode == RoutineParamMode::Out {
                    CellValue::Null
                } else {
                    let raw = p.value_input.read(cx).value().to_string();
                    parse_routine_param_cell_value(&name, &raw, &p.type_hint, locale)
                        .unwrap_or_else(|_| CellValue::from_string(raw))
                };
                RoutineParamInput {
                    name,
                    mode: p.mode,
                    value,
                }
            })
            .collect()
    }

    /// Strictly collect and validate typed `RoutineParamInput` before invocation (P2-13).
    fn collect_params_checked(
        &self,
        cx: &gpui_kit::App,
        locale: Locale,
    ) -> Result<Vec<RoutineParamInput>, String> {
        let mut out = Vec::with_capacity(self.params.len());
        for p in &self.params {
            let name = p.name_input.read(cx).value().trim().to_string();
            let value = if p.is_null || p.mode == RoutineParamMode::Out {
                CellValue::Null
            } else {
                let raw = p.value_input.read(cx).value().to_string();
                parse_routine_param_cell_value(&name, &raw, &p.type_hint, locale)?
            };
            out.push(RoutineParamInput {
                name,
                mode: p.mode,
                value,
            });
        }
        Ok(out)
    }

    fn invoke_foreground(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let params = match self.collect_params_checked(cx, locale) {
            Ok(p) => p,
            Err(err_msg) => {
                self.error = Some(err_msg);
                self.notice = None;
                self.suggest_background = false;
                cx.notify();
                return;
            }
        };
        let exec_id = Uuid::new_v4().to_string();
        self.running = true;
        self.active_execution_id = Some(exec_id.clone());
        self.error = None;
        self.notice = None;
        self.suggest_background = false;
        self.response = None;
        self.active_result_tab = 0;
        // UI-16: Register global running guard so window close/quit warns while routine runs.
        self.set_running_guard(true, cx);
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let app_state_guard = self.app_state.clone();
        let guard_key = self.running_guard_key();
        let conn_id = self.connection_id;
        let kind = self.kind;
        let schema = self.schema_name.clone();
        let name = self.routine_name.clone();
        let expected_version = self.expected_structure_version.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_invoke_action(kind.label_for(locale), &name, locale),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    app_state_guard.update(cx, |s, _| {
                        s.set_global_running_guard(guard_key, false);
                    });
                    update_weak(&weak, cx, |this, _, cx| {
                        this.running = false;
                        this.active_execution_id = None;
                        cx.notify();
                    });
                    return;
                }
            };

            let res = client
                .metadata()
                .invoke_routine_checked(
                    RoutineInvokeRequest {
                        connection_id: conn_id,
                        kind,
                        schema_name: schema,
                        name,
                        params,
                        execution_id: Some(exec_id),
                        timeout_secs: Some(60),
                        production_confirmation: prod_confirm,
                        actor: None,
                    },
                    expected_version,
                )
                .await;

            // Always release global running guard even if the modal entity was already dropped.
            app_state_guard.update(cx, |s, _| {
                s.set_global_running_guard(guard_key, false);
            });
            update_weak(&weak, cx, |this, _, cx| {
                this.running = false;
                this.active_execution_id = None;
                let status_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format_invoke_done_status(
                                        &this.routine_name,
                                        resp.elapsed_ms,
                                        status_locale,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.response = Some(resp);
                    }
                    Err(err) if err.code == ErrorCode::SqlCancelled => {
                        // UI-04: User-initiated cancel is neutral status, never a red error.
                        let msg = RoutineInvokeMsg::StatusCancelled
                            .get(status_locale)
                            .to_string();
                        this.error = None;
                        this.notice = Some(msg.clone());
                        this.suggest_background = false;
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) if err.code == ErrorCode::SqlTimeout => {
                        // P-12: Guide user to run long-running routines asynchronously in Command Console.
                        this.error = Some(format_timeout_bg_hint(&err.message, status_locale));
                        this.notice = None;
                        this.suggest_background = true;
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                        this.notice = None;
                        this.suggest_background = false;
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
        let client = self.client.clone();
        cx.spawn_in(window, async move |_, _| {
            let _ = client.sql().cancel(exec_id).await;
        })
        .detach();
    }

    /// Dispatch a routine invocation to a Command Window tab for background execution.
    fn invoke_background(&mut self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let params = match self.collect_params_checked(cx, locale) {
            Ok(p) => p,
            Err(err_msg) => {
                self.error = Some(err_msg);
                self.notice = None;
                cx.notify();
                return;
            }
        };
        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite);
        let call_sql = build_background_call_sql(
            db_type,
            self.kind,
            self.schema_name.as_deref(),
            &self.routine_name,
            &params,
        );
        let tab = DocumentTab {
            id: DocumentTabId::CommandWindow(format!("cmd-routine-{}", Uuid::new_v4().simple())),
            title: format_cmd_window_title(&self.routine_name, locale),
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: Some(std::sync::Arc::from(call_sql)),
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
            s.set_status(
                WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: format_dispatched_bg_status(&self.routine_name, locale),
                    detail: None,
                },
                cx,
            );
        });
        self.open = false;
        self.sync_local_modal_guard(cx);
        cx.notify();
    }

    fn render_result_set(rs: &SqlResult, locale: Locale, tokens: &ThemeTokens) -> impl IntoElement {
        let total_rows = rs.rows.len();
        let truncated = total_rows > ROUTINE_RESULT_PREVIEW_LIMIT;
        let min_table_w = 36.0
            + (rs.columns.len() as f32) * 144.0
            + ((rs.columns.len() + 1) as f32) * SPACE_MD
            + SPACE_MD * 2.0;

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
            .child(
                div()
                    .w(px(36.0))
                    .flex_shrink_0()
                    .font_family(active_mono_font())
                    .text_color(ThemeTokens::color(tokens.text_disabled))
                    .child("#"),
            )
            .children(rs.columns.iter().map(|c| {
                let mut col_el = div()
                    .w(px(144.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().child(c.label.clone()));
                if let Some(ty) = c.type_name.as_deref().filter(|t| !t.is_empty()) {
                    col_el = col_el.child(type_chip(ty.to_string(), tokens));
                }
                col_el
            }));

        let body_rows = rs
            .rows
            .iter()
            .take(ROUTINE_RESULT_PREVIEW_LIMIT)
            .enumerate()
            .map(|(r_idx, row)| {
                let row_bg = if r_idx % 2 == 1 {
                    tokens.table_stripe
                } else {
                    tokens.surface
                };
                div()
                    .h(px(ROW_GRID))
                    .px(px(SPACE_MD))
                    .bg(ThemeTokens::color(row_bg))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .text_size(px(FONT_GRID))
                    .child(
                        div()
                            .w(px(36.0))
                            .flex_shrink_0()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_disabled))
                            .child(format!("{}", r_idx + 1)),
                    )
                    .children(row.iter().enumerate().map(|(c_idx, v)| {
                        let col_ty = rs
                            .columns
                            .get(c_idx)
                            .and_then(|c| c.type_name.as_deref())
                            .unwrap_or("");
                        if v.is_null() {
                            div()
                                .w(px(144.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .child(null_pill(false, tokens))
                                .into_any_element()
                        } else if let CellValue::Bool(b) = v {
                            let accent = if *b {
                                tokens.success
                            } else {
                                tokens.text_muted
                            };
                            div()
                                .w(px(144.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .child(tinted_badge(
                                    if *b { "true" } else { "false" },
                                    accent,
                                    tokens,
                                ))
                                .into_any_element()
                        } else {
                            let is_num = matches!(v, CellValue::Int(_) | CellValue::Float(_));
                            let fg = if is_num {
                                tokens.code_number
                            } else if !col_ty.is_empty() {
                                let acc = tokens.sql_type_accent(col_ty);
                                if acc == tokens.code_string || acc == tokens.code_type {
                                    tokens.text
                                } else {
                                    acc
                                }
                            } else {
                                tokens.text
                            };
                            let mut cell_el = div()
                                .w(px(144.0))
                                .flex_shrink_0()
                                .truncate()
                                .text_color(ThemeTokens::color(fg));
                            if is_num || fg != tokens.text {
                                cell_el = cell_el.font_family(active_mono_font());
                            }
                            if is_num {
                                cell_el = cell_el.text_right();
                            }
                            cell_el.child(v.as_display_string()).into_any_element()
                        }
                    }))
            });

        // P2-13: Place header AND body rows inside the same horizontal/vertical scroll container
        // so wide result sets scroll in lockstep with zero column misalignment, and show an
        // explicit truncation banner when rows exceed ROUTINE_RESULT_PREVIEW_LIMIT (200).
        div()
            .w_full()
            .border_y_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("routine-rs-scroll")
                    .w_full()
                    .max_h(px(210.0))
                    .overflow_scrollbar()
                    .child(
                        div()
                            .min_w(px(min_table_w))
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(header)
                            .children(body_rows),
                    ),
            )
            .when(truncated, |d| {
                d.child(
                    div()
                        .w_full()
                        .px(px(SPACE_MD))
                        .py(px(SPACE_XS))
                        .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                        .border_t_1()
                        .border_color(ThemeTokens::color_alpha(tokens.warning, 0.30))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.warning))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(ICON_SM))
                                .flex_shrink_0(),
                        )
                        .child(format_result_set_truncated(
                            ROUTINE_RESULT_PREVIEW_LIMIT,
                            total_rows,
                            locale,
                        )),
                )
            })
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
        self.ensure_lang_subscribed(window, cx);
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };

        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite);
        let live_params = self.collect_params_for_preview(cx);
        let live_call_sql = build_background_call_sql(
            db_type,
            self.kind,
            self.schema_name.as_deref(),
            &self.routine_name,
            &live_params,
        );
        let live_call_sql_copy = live_call_sql.clone();

        let param_head = (!self.params.is_empty()).then(|| {
            table_head_strip(&tokens)
                .px(px(SPACE_SM))
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(RoutineInvokeMsg::ColHeaderParamName.get(locale)),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(RoutineInvokeMsg::ColHeaderDirection.get(locale)),
                )
                .child(
                    div()
                        .w(px(110.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(RoutineInvokeMsg::ColHeaderType.get(locale)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(RoutineInvokeMsg::ColHeaderValue.get(locale)),
                )
                .child(
                    div()
                        .w(px(58.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(RoutineInvokeMsg::ColHeaderNull.get(locale)),
                )
                .child(div().w(px(28.0)).flex_shrink_0())
        });

        let param_empty = self.params.is_empty().then(|| {
            div()
                .py(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(RoutineInvokeMsg::EmptyParamsHint.get(locale))
        });

        let param_rows = self.params.iter().map(|p| {
            let pid = p.id;
            let mode = p.mode;
            let is_null = p.is_null;
            let is_out_only = mode == RoutineParamMode::Out;
            let (_, mode_accent) = routine_param_mode_visual(mode, &tokens);
            let (out_fg, out_bg, out_border) = tokens.badge_tint(tokens.object_sequence);

            let value_slot = if is_out_only {
                div()
                    .w_full()
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_MD))
                    .rounded(ThemeTokens::radius_md())
                    .bg(out_bg)
                    .border_1()
                    .border_color(out_border)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .italic()
                    .text_size(px(FONT_SM))
                    .text_color(out_fg)
                    .child(RoutineInvokeMsg::OutValueCaptureHint.get(locale))
                    .into_any_element()
            } else if is_null {
                div()
                    .w_full()
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_MD))
                    .rounded(ThemeTokens::radius_md())
                    .bg(ThemeTokens::color(tokens.surface_inset))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(null_pill(true, &tokens))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(RoutineInvokeMsg::ExplicitNullHint.get(locale)),
                    )
                    .into_any_element()
            } else {
                Input::new(&p.value_input)
                    .small()
                    .disabled(self.running)
                    .into_any_element()
            };

            div()
                .relative()
                .w_full()
                .min_h(px(ROW_LIST))
                .pl(px(SPACE_MD))
                .pr(px(SPACE_SM))
                .py(px(SPACE_XS))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(SPACE_XS))
                        .bottom(px(SPACE_XS))
                        .w(px(2.5))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(mode_accent)),
                )
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .child(Input::new(&p.name_input).small().disabled(self.running)),
                )
                .child(div().w(px(120.0)).flex_shrink_0().child({
                    let w_in = cx.weak_entity();
                    let w_out = cx.weak_entity();
                    let w_inout = cx.weak_entity();
                    DropdownSelect::new(("ri-mode-select", pid))
                        .sm()
                        .full_width()
                        .disabled(self.running)
                        .locale(locale)
                        .item(
                            DropdownOption::new("ri-m-in", "→ IN")
                                .selected(mode == RoutineParamMode::In)
                                .tone(DropdownTone::Tinted(tokens.primary))
                                .on_select(move |_, cx| {
                                    let _ = w_in.update(cx, |this, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::In;
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                        .item(
                            DropdownOption::new("ri-m-out", "← OUT")
                                .selected(mode == RoutineParamMode::Out)
                                .tone(DropdownTone::Tinted(tokens.object_sequence))
                                .on_select(move |_, cx| {
                                    let _ = w_out.update(cx, |this, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::Out;
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                        .item(
                            DropdownOption::new("ri-m-inout", "⇄ INOUT")
                                .selected(mode == RoutineParamMode::InOut)
                                .tone(DropdownTone::Tinted(tokens.object_routine))
                                .on_select(move |_, cx| {
                                    let _ = w_inout.update(cx, |this, cx| {
                                        if let Some(row) =
                                            this.params.iter_mut().find(|r| r.id == pid)
                                        {
                                            row.mode = RoutineParamMode::InOut;
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                }))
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
                .child(div().flex_1().min_w_0().child(value_slot))
                .child(
                    div().w(px(58.0)).flex_shrink_0().child(
                        constraint_toggle_pill(
                            ("ri-null", pid),
                            None,
                            "NULL",
                            is_null,
                            is_out_only || self.running,
                            tokens.warning,
                            &tokens,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.running {
                                return;
                            }
                            if let Some(row) = this.params.iter_mut().find(|r| r.id == pid)
                                && row.mode != RoutineParamMode::Out
                            {
                                row.is_null = !row.is_null;
                                cx.notify();
                            }
                        })),
                    ),
                )
                .child(
                    div().w(px(28.0)).flex_shrink_0().child(
                        zql_icon_button(("ri-del", pid), IconName::Trash)
                            .tooltip(RoutineInvokeMsg::RemoveParamTooltip.get(locale))
                            .disabled(self.running)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.running {
                                    return;
                                }
                                this.params.retain(|r| r.id != pid);
                                cx.notify();
                            })),
                    ),
                )
        });

        let call_sql_preview_bar = div()
            .relative()
            .w_full()
            .min_w_0()
            .pl(px(SPACE_MD + 2.0))
            .pr(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_inset))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .overflow_hidden()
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
                    .w(px(2.0))
                    .bg(ThemeTokens::color(tokens.object_routine)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .overflow_hidden()
                    .child(db_type_badge_for(db_type, locale, &tokens))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.code_keyword))
                            .child(live_call_sql),
                    ),
            )
            .child(
                zql_tool_button(
                    "ri-copy-call-sql",
                    IconName::Copy,
                    Some(RoutineInvokeMsg::BtnCopySql.get(locale).into()),
                )
                .on_click(move |_, _, cx| {
                    copy_text_to_clipboard(live_call_sql_copy.clone(), cx);
                }),
            );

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
                        .flex_wrap()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .px(px(SPACE_SM))
                                .py(px(SPACE_2XS))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(ThemeTokens::color_alpha(tokens.success, 0.14))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(tokens.success, 0.32))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .font_family(active_mono_font())
                                .text_size(px(FONT_XS))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.success))
                                .child(status_dot(tokens.success))
                                .child(format_invoke_done_badge(resp.elapsed_ms, locale)),
                        )
                        .when_some(resp.return_value.clone(), |d, rv| {
                            d.child(tinted_badge(
                                format!(
                                    "⏎ RETURN = {}",
                                    if rv.is_null() {
                                        "NULL".to_string()
                                    } else {
                                        rv.as_display_string()
                                    }
                                ),
                                tokens.warning,
                                &tokens,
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
                                            .child(format_warnings_heading(
                                                resp.warnings.len(),
                                                locale,
                                            )),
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
                            .relative()
                            .pl(px(SPACE_MD + 2.0))
                            .pr(px(SPACE_MD))
                            .py(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .overflow_hidden()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .w(px(2.0))
                                    .bg(ThemeTokens::color(tokens.object_sequence)),
                            )
                            .children(resp.out_params.iter().map(|(k, v)| {
                                div()
                                    .px(px(SPACE_SM))
                                    .py(px(SPACE_2XS))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color(tokens.surface_raised))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .font_family(active_mono_font())
                                    .text_size(px(FONT_SM))
                                    .child(
                                        div()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.object_sequence))
                                            .child(format!("← {k}")),
                                    )
                                    .child(
                                        div()
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child("="),
                                    )
                                    .child(if v.is_null() {
                                        null_pill(false, &tokens).into_any_element()
                                    } else {
                                        div()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(v.to_string())
                                            .into_any_element()
                                    })
                            })),
                    )
                })
                .when(rs_count > 0, |d| {
                    let tab_bar =
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .children((0..rs_count).map(|i| {
                                let active = self.active_result_tab == i;
                                let row_cnt = resp.result_sets.get(i).map(|r| r.rows.len());
                                accent_sub_tab_pill(
                                    ("routine-rs-tab", i),
                                    Some(IconName::Table2),
                                    format_result_set_tab(i + 1, locale),
                                    row_cnt,
                                    false,
                                    active,
                                    tokens.object_table,
                                    &tokens,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.active_result_tab = i;
                                        cx.notify();
                                    },
                                ))
                            }));

                    let mut box_el = div().flex().flex_col().gap(px(SPACE_SM));
                    if rs_count > 1 {
                        box_el = box_el.child(tab_bar);
                    }
                    if let Some(rs) = active_rs {
                        box_el = box_el.child(Self::render_result_set(rs, locale, &tokens));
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
                                        .child(format_console_output_heading(
                                            resp.output_lines.len(),
                                            locale,
                                        )),
                                )
                                .when(!console_text.is_empty(), |d| {
                                    let txt = console_text.clone();
                                    d.child(
                                        zql_tool_button(
                                            "ri-copy-out",
                                            IconName::Copy,
                                            Some(
                                                RoutineInvokeMsg::BtnCopyOutput.get(locale).into(),
                                            ),
                                        )
                                        .on_click(
                                            move |_, _, cx| {
                                                copy_text_to_clipboard(txt.clone(), cx);
                                            },
                                        ),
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
                                .font_family(active_mono_font())
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(if console_text.is_empty() {
                                    tokens.text_muted
                                } else {
                                    tokens.text
                                }))
                                .child(if console_text.is_empty() {
                                    RoutineInvokeMsg::EmptyConsoleOutput.get(locale).to_string()
                                } else {
                                    console_text
                                }),
                        ),
                )
        });

        let dismissible = !self.running && self.app_state.read(cx).pending_confirmation.is_none();
        let body =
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
                                    format_param_list_heading(self.params.len(), locale),
                                    None,
                                    Some(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(object_type_badge(
                                                Some(self.kind),
                                                self.kind.label_for(locale),
                                                &tokens,
                                            ))
                                            .child(tinted_badge(
                                                if self.params_from_introspection {
                                                    RoutineInvokeMsg::SourceIntrospected.get(locale)
                                                } else {
                                                    RoutineInvokeMsg::SourceDdlFallback.get(locale)
                                                },
                                                if self.params_from_introspection {
                                                    tokens.success
                                                } else {
                                                    tokens.text_secondary
                                                },
                                                &tokens,
                                            ))
                                            .child(
                                                zql_tool_button(
                                                    "ri-add-param",
                                                    IconName::Plus,
                                                    Some(
                                                        RoutineInvokeMsg::BtnAddParam
                                                            .get(locale)
                                                            .into(),
                                                    ),
                                                )
                                                .disabled(self.running)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.add_param(window, cx);
                                                })),
                                            )
                                            .into_any_element(),
                                    ),
                                    &tokens,
                                ))
                                .children(param_head)
                                .children(param_empty)
                                .children(param_rows),
                        )
                        .child(call_sql_preview_bar)
                        .when_some(self.notice.clone(), |d, msg| {
                            d.child(inline_feedback_banner(true, msg, &tokens))
                        })
                        .when_some(self.error.clone(), |d, err| {
                            let suggest_bg = self.suggest_background;
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_SM))
                                    .child(inline_feedback_banner(false, err, &tokens))
                                    .when(suggest_bg && !self.running, |d2| {
                                        d2.child(
                                            div().flex().justify_end().child(
                                                Button::new("ri-timeout-bg-switch")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Terminal)
                                                    .label(
                                                        RoutineInvokeMsg::BtnSwitchBgAfterTimeout
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.invoke_background(cx);
                                                    })),
                                            ),
                                        )
                                    }),
                            )
                        })
                        .when_some(response_section, |d, sec| d.child(sec)),
                );

        let footer_left = Button::new("ri-bg-invoke")
            .secondary()
            .icon(IconName::Terminal)
            .label(RoutineInvokeMsg::BtnBgInvoke.get(locale))
            .disabled(self.running)
            .on_click(cx.listener(|this, _, _, cx| {
                this.invoke_background(cx);
            }))
            .into_any_element();

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .when(self.running, |d| {
                d.child(
                    Button::new("ri-cancel-exec")
                        .danger()
                        .icon(IconName::Square)
                        .label(RoutineInvokeMsg::BtnCancelExec.get(locale))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_foreground(window, cx);
                        })),
                )
            })
            .child(
                Button::new("ri-close-btn")
                    .ghost()
                    .label(CommonMsg::Close.get(locale))
                    .disabled(self.running)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                Button::new("ri-fg-invoke")
                    .primary()
                    .icon(IconName::Play)
                    .label(RoutineInvokeMsg::BtnFgInvoke.get(locale))
                    .loading(self.running)
                    .disabled(self.running)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.invoke_foreground(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        ModalShell::new(
            "routine-invoke",
            IconName::Play,
            format_modal_title(self.kind.label_for(locale), &self.routine_name, locale),
        )
        .locale(locale)
        .width(MODAL_WIDE_WIDTH)
        .max_height(680.0)
        .focus_handle(fh)
        .dismissible(dismissible)
        .body(body)
        .footer(Some(footer_left), Some(footer_right))
        .on_close(Rc::new(move |_, cx| {
            let _ = weak_close.update(cx, |this, cx| {
                if !this.running && this.app_state.read(cx).pending_confirmation.is_none() {
                    this.close(cx);
                }
            });
        }))
        .render(window, &tokens)
        .into_any_element()
    }
}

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

    #[test]
    fn p2_13_parse_routine_param_cell_value_respects_declared_types() {
        assert_eq!(
            parse_routine_param_cell_value("p_id", "42", "BIGINT", Locale::En).unwrap(),
            CellValue::Int(42)
        );
        assert_eq!(
            parse_routine_param_cell_value(
                "p_uid",
                "18446744073709551615",
                "BIGINT UNSIGNED",
                Locale::En
            )
            .unwrap(),
            CellValue::String("18446744073709551615".into())
        );
        assert!(
            parse_routine_param_cell_value("p_uid", "-1", "BIGINT UNSIGNED", Locale::En).is_err()
        );

        // Exact DECIMAL preserves precision as String rather than lossy Float
        assert_eq!(
            parse_routine_param_cell_value(
                "p_amt",
                "12345678901234567890.123456",
                "DECIMAL(30,6)",
                Locale::En
            )
            .unwrap(),
            CellValue::String("12345678901234567890.123456".into())
        );
        assert!(
            parse_routine_param_cell_value("p_amt", "not_a_num", "DECIMAL(10,2)", Locale::En)
                .is_err()
        );

        assert_eq!(
            parse_routine_param_cell_value("p_rate", "3.25", "DOUBLE", Locale::En).unwrap(),
            CellValue::Float(3.25)
        );
        assert!(parse_routine_param_cell_value("p_rate", "NaN", "DOUBLE", Locale::En).is_err());

        assert_eq!(
            parse_routine_param_cell_value("p_flag", "true", "BOOLEAN", Locale::En).unwrap(),
            CellValue::Bool(true)
        );
        assert_eq!(
            parse_routine_param_cell_value("p_flag", "0", "BOOL", Locale::En).unwrap(),
            CellValue::Bool(false)
        );
        assert!(parse_routine_param_cell_value("p_flag", "maybe", "BOOLEAN", Locale::En).is_err());

        assert_eq!(
            parse_routine_param_cell_value("p_code", "00123", "VARCHAR(16)", Locale::En).unwrap(),
            CellValue::String("00123".into())
        );
        assert!(parse_routine_param_cell_value("p_id", "abc", "INTEGER", Locale::En).is_err());
    }

    #[test]
    fn builds_mssql_and_oracle_background_call_sql_for_out_params() {
        let params = vec![
            RoutineParamInput {
                name: "p_id".into(),
                mode: RoutineParamMode::In,
                value: CellValue::Int(9),
            },
            RoutineParamInput {
                name: "p_total".into(),
                mode: RoutineParamMode::Out,
                value: CellValue::Null,
            },
        ];
        let mssql = build_background_call_sql(
            DbType::SqlServer,
            SchemaObjectKind::Procedure,
            Some("dbo"),
            "sp_summary",
            &params,
        );
        assert_eq!(mssql, "EXEC dbo.sp_summary 9, @p_total OUTPUT;");

        let oracle = build_background_call_sql(
            DbType::Oracle,
            SchemaObjectKind::Procedure,
            Some("HR"),
            "sp_summary",
            &params,
        );
        assert_eq!(oracle, "CALL HR.sp_summary(9, :p_total /* OUT */);");
    }
}
