use crate::{
    routine_invoke::{RoutineInvokeModal, extract_routine_params, routine_param_mode_visual},
    runtime::{ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak},
    style::{
        accent_sub_tab_pill, action_bar, metadata_row, modal_header, segmented_sm_item,
        segmented_sm_tinted_item, sub_toolbar, workspace_toolbar,
    },
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{
    CompilationError, RoutineParameterMeta, RoutineParameterMode, SchemaObjectKind,
    SchemaObjectOperation, StatusKind, WorkspaceStatus,
};
use zql_engine::{
    CapabilityReport, EngineHub, SchemaObjectLifecycleRequest, SchemaObjectSummary,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DocumentTabId, ErrorBanner, FONT_MD, FONT_SM, FONT_XS,
    HeaderDockAction, HeaderDockState, ICON_SM, MODAL_FORM_WIDTH, OVERLAY_WORKSPACE_PRIORITY,
    PanelEmpty, PanelLoading, ROW_LIST, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent, active_mono_font,
    animate_modal_card, db_type_badge, hairline_v, inline_feedback_banner, key_badge, matched_text,
    object_type_badge, segmented_trough, shortcuts::CloseModal, status_dot, tinted_badge,
    type_chip, window_overlay,
};
use std::sync::Arc;

pub const ALL_SCHEMA_OBJECT_KINDS: &[SchemaObjectKind] = &[
    SchemaObjectKind::View,
    SchemaObjectKind::MaterializedView,
    SchemaObjectKind::Sequence,
    SchemaObjectKind::Trigger,
    SchemaObjectKind::Procedure,
    SchemaObjectKind::Function,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectStatusFilter {
    All,
    Valid,
    Invalid,
}

impl ObjectStatusFilter {
    pub fn as_api_filter(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Valid => Some("VALID"),
            Self::Invalid => Some("INVALID"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部状态",
            Self::Valid => "VALID",
            Self::Invalid => "INVALID",
        }
    }

    fn short_label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Valid => "有效",
            Self::Invalid => "失效",
        }
    }
}

fn kind_icon_and_color(kind: SchemaObjectKind, tokens: &ThemeTokens) -> (IconName, u32) {
    match kind {
        SchemaObjectKind::View => (IconName::Eye, tokens.object_view),
        SchemaObjectKind::MaterializedView => (IconName::Layers, tokens.object_matview),
        SchemaObjectKind::Sequence => (IconName::Hash, tokens.object_sequence),
        SchemaObjectKind::Trigger => (IconName::Zap, tokens.object_trigger),
        SchemaObjectKind::Procedure | SchemaObjectKind::Function => {
            (IconName::Braces, tokens.object_routine)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorSubTab {
    Source,
    Parameters,
    Dependencies,
}

struct LifecyclePreviewModal {
    operation: SchemaObjectOperation,
    title: String,
    statements: Vec<String>,
    editor: Entity<EditorState>,
    executing: bool,
    error: Option<String>,
}

/// Helper checking whether a capability report allows a given `(kind, operation)`.
pub fn supports_schema_object_op(
    report: Option<&CapabilityReport>,
    kind: SchemaObjectKind,
    op: SchemaObjectOperation,
) -> bool {
    let Some(rep) = report else {
        return true;
    };
    rep.capabilities
        .schema_objects
        .iter()
        .find(|c| c.kind == kind)
        .is_some_and(|c| c.operations.contains(&op))
}

/// Supported `SchemaObjectKind`s from a capability report.
pub fn supported_schema_object_kinds(report: Option<&CapabilityReport>) -> Vec<SchemaObjectKind> {
    let Some(rep) = report else {
        return ALL_SCHEMA_OBJECT_KINDS.to_vec();
    };
    let mut kinds: Vec<SchemaObjectKind> = rep
        .capabilities
        .schema_objects
        .iter()
        .map(|c| c.kind)
        .collect();
    if kinds.is_empty() {
        kinds.push(SchemaObjectKind::View);
    }
    kinds
}

/// Programmable Schema Object Manager: Views, Materialized Views, Sequences, Triggers,
/// Procedures, and Functions (dialect-capability gated), status filter (`INVALID` etc.),
/// SQL source editor, parameter & dependency inspector, starter DDL templates,
/// lifecycle SQL preview & execution, Oracle `ALL_ERRORS` diagnostics, and `RoutineInvokeModal`.
pub struct SchemaObjectManagerView {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    preview_focus: FocusHandle,
    tab_id: DocumentTabId,
    connection_id: i64,
    schema_name: Option<String>,
    /// When opened for a specific object from the sidebar (`!initial_name.is_empty()`),
    /// render a focused single-object workspace without the 6-kind switcher bar or sibling list.
    single_object_mode: bool,

    capabilities: Option<CapabilityReport>,
    active_kind: SchemaObjectKind,
    status_filter: ObjectStatusFilter,
    keyword_input: Entity<InputState>,

    objects: Vec<SchemaObjectSummary>,
    selected_name: String,
    name_input: Entity<InputState>,
    source_editor: Entity<EditorState>,
    introspected_params: Vec<RoutineParameterMeta>,
    dependencies: Vec<String>,
    compilation_errors: Vec<CompilationError>,
    sub_tab: InspectorSubTab,

    loading_list: bool,
    loading_detail: bool,
    error: Option<String>,

    preview_modal: Option<LifecyclePreviewModal>,
    invoke_modal: Entity<RoutineInvokeModal>,
    _subs: Vec<Subscription>,
}

pub type SchemaObjectView = SchemaObjectManagerView;

impl SchemaObjectManagerView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        initial_kind: SchemaObjectKind,
        initial_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let keyword_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤对象名...")
                .clean_on_escape()
        });
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("对象名称...")
                .default_value(initial_name.clone())
        });
        let db_type = app_state
            .read(cx)
            .connection_by_id(connection_id)
            .map(|c| c.db_type);
        let source_editor = cx.new(|cx| {
            zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), db_type)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
                .default_value("")
        });
        let invoke_modal = cx.new(|cx| {
            let mut modal = RoutineInvokeModal::new(engine.clone(), app_state.clone(), connection_id);
            modal.ensure_app_state_observed(cx);
            modal
        });

        let sub_kw = cx.subscribe_in(&keyword_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.load_list(window, cx);
            } else if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());
        let tab_id = DocumentTabId::SchemaObject {
            connection_id,
            schema: schema_name.clone(),
            kind: initial_kind,
            name: initial_name.clone(),
        };
        let sub_events = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if *id == this.tab_id => {
                    this.sync_header_dock(cx);
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id) =>
                {
                    match action_id.as_str() {
                        "so.template" => this.load_starter_template(window, cx),
                        "so.run" => this.open_invoke_modal(window, cx),
                        "so.refresh_mv" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Refresh,
                            "刷新物化视图",
                            window,
                            cx,
                        ),
                        "so.enable" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Enable,
                            "启用触发器",
                            window,
                            cx,
                        ),
                        "so.disable" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Disable,
                            "禁用触发器",
                            window,
                            cx,
                        ),
                        "so.save" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Replace,
                            format!("创建 / 替换{}", this.active_kind.label()),
                            window,
                            cx,
                        ),
                        "so.drop" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Drop,
                            format!("删除{}", this.active_kind.label()),
                            window,
                            cx,
                        ),
                        "so.refresh_list" => {
                            if this.single_object_mode && !this.selected_name.is_empty() {
                                let name = this.selected_name.clone();
                                this.load_detail(name, window, cx);
                            } else {
                                this.load_list(window, cx);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        let single_object_mode = !initial_name.trim().is_empty();
        let mut view = Self {
            engine,
            app_state,
            preview_focus: cx.focus_handle(),
            tab_id,
            connection_id,
            schema_name,
            single_object_mode,
            capabilities: None,
            active_kind: initial_kind,
            status_filter: ObjectStatusFilter::All,
            keyword_input,
            objects: Vec::new(),
            selected_name: initial_name.clone(),
            name_input,
            source_editor,
            introspected_params: Vec::new(),
            dependencies: Vec::new(),
            compilation_errors: Vec::new(),
            sub_tab: InspectorSubTab::Source,
            loading_list: false,
            loading_detail: false,
            error: None,
            preview_modal: None,
            invoke_modal,
            _subs: vec![sub_kw, sub_app_state, sub_events],
        };
        view.sync_header_dock(cx);
        view.load_capabilities_and_list(window, cx);
        if !initial_name.is_empty() {
            view.load_detail(initial_name, window, cx);
        }
        view
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        if self.app_state.read(cx).active_tab_id.as_ref() != Some(&self.tab_id) {
            return;
        }
        let active_kind = self.active_kind;
        let cap = self.capabilities.as_ref();
        let can_create = supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Create)
            || supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Replace);
        let can_drop = supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Drop);
        let can_refresh = active_kind == SchemaObjectKind::MaterializedView
            && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Refresh);
        let can_toggle = active_kind == SchemaObjectKind::Trigger
            && (supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Enable)
                || supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Disable));
        let can_invoke = matches!(
            active_kind,
            SchemaObjectKind::Procedure | SchemaObjectKind::Function
        ) && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Invoke);

        let mut actions = Vec::new();
        if can_create {
            actions.push(HeaderDockAction {
                id: "so.template".into(),
                label: "载入模板".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_invoke {
            actions.push(HeaderDockAction {
                id: "so.run".into(),
                label: "调用".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_refresh {
            actions.push(HeaderDockAction {
                id: "so.refresh_mv".into(),
                label: "刷新物化视图".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_toggle {
            actions.push(HeaderDockAction {
                id: "so.enable".into(),
                label: "启用".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "so.disable".into(),
                label: "禁用".into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_create {
            actions.push(HeaderDockAction {
                id: "so.save".into(),
                label: "创建 / 替换".into(),
                shortcut: None,
                primary: true,
                danger: false,
                disabled: false,
            });
        }
        let _ = can_drop;
        actions.push(HeaderDockAction {
            id: "so.refresh_list".into(),
            label: "刷新".into(),
            shortcut: None,
            primary: false,
            danger: false,
            disabled: self.loading_list || self.loading_detail,
        });

        self.app_state.update(cx, |s, cx| {
            s.set_header_dock(
                HeaderDockState {
                    actions,
                    badge_text: None,
                },
                cx,
            );
        });
    }

    fn load_capabilities_and_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let cap = run_on_tokio(async move { engine.capability_report(conn_id).await.ok() }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.capabilities = cap;
                if this.single_object_mode {
                    this.sync_header_dock(cx);
                    cx.notify();
                } else {
                    let supported = supported_schema_object_kinds(this.capabilities.as_ref());
                    if !supported.contains(&this.active_kind)
                        && let Some(&first) = supported.first()
                    {
                        this.active_kind = first;
                    }
                    this.load_list(window, cx);
                }
            });
        })
        .detach();
    }

    pub fn load_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading_list = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let kind = self.active_kind;
        let schema = self.schema_name.clone();
        let kw = {
            let v = self.keyword_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let status_f = self.status_filter.as_api_filter().map(ToString::to_string);
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                engine
                    .schema_objects
                    .list(
                        conn_id,
                        kind,
                        schema.as_deref(),
                        kw.as_deref(),
                        status_f.as_deref(),
                    )
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.loading_list = false;
                match res {
                    Ok(items) => this.objects = items,
                    Err(err) => {
                        this.objects.clear();
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load_detail(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_name = name.clone();
        self.name_input
            .update(cx, |inp, cx| inp.set_value(name.clone(), window, cx));
        self.loading_detail = true;
        self.error = None;
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let kind = self.active_kind;
        let schema = self.schema_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                engine
                    .schema_objects
                    .detail(conn_id, kind, schema.as_deref(), &name)
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                this.loading_detail = false;
                match res {
                    Ok(detail) => {
                        this.introspected_params = detail.parameters;
                        this.dependencies = detail.dependencies;
                        this.compilation_errors = detail.compilation_errors;
                        this.source_editor.update(cx, |ed, cx| {
                            ed.set_value(detail.source, window, cx);
                        });
                    }
                    Err(err) => {
                        this.introspected_params.clear();
                        this.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_starter_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = {
            let n = self.name_input.read(cx).value().trim().to_string();
            if n.is_empty() {
                format!("new_{}", format!("{:?}", self.active_kind).to_lowercase())
            } else {
                n
            }
        };
        match self.engine.schema_objects.template(
            self.connection_id,
            self.active_kind,
            self.schema_name.as_deref(),
            &name,
        ) {
            Ok(tpl) => {
                self.error = None;
                self.introspected_params.clear();
                self.compilation_errors.clear();
                self.name_input
                    .update(cx, |inp, cx| inp.set_value(name.clone(), window, cx));
                self.selected_name = name;
                self.source_editor
                    .update(cx, |ed, cx| ed.set_value(tpl, window, cx));
                self.sub_tab = InspectorSubTab::Source;
            }
            Err(err) => {
                self.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn build_lifecycle_request(
        &self,
        operation: SchemaObjectOperation,
        cx: &Context<Self>,
    ) -> SchemaObjectLifecycleRequest {
        let name = self.name_input.read(cx).value().trim().to_string();
        let ddl = if matches!(
            operation,
            SchemaObjectOperation::Create | SchemaObjectOperation::Replace
        ) {
            Some(self.source_editor.read(cx).value().to_string())
        } else {
            None
        };
        SchemaObjectLifecycleRequest {
            kind: self.active_kind,
            operation,
            schema_name: self.schema_name.clone(),
            name,
            ddl,
            production_confirmation: None,
        }
    }

    fn open_lifecycle_preview(
        &mut self,
        operation: SchemaObjectOperation,
        title: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let req = self.build_lifecycle_request(operation, cx);
        match self
            .engine
            .schema_objects
            .preview_lifecycle(self.connection_id, &req)
        {
            Ok(resp) => {
                let sql = resp.statements.join(";\n");
                let db_type = self
                    .app_state
                    .read(cx)
                    .connection_by_id(self.connection_id)
                    .map(|c| c.db_type);
                let editor = cx.new(|cx| {
                    zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), db_type)
                        .line_number(true)
                        .soft_wrap(true)
                        .default_value(sql)
                });
                self.preview_modal = Some(LifecyclePreviewModal {
                    operation,
                    title: title.into(),
                    statements: resp.statements,
                    editor,
                    executing: false,
                    error: None,
                });
            }
            Err(err) => {
                self.error = Some(err.message);
            }
        }
        cx.notify();
    }

    fn execute_previewed_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref mut modal) = self.preview_modal else {
            return;
        };
        let operation = modal.operation;
        let op_title = modal.title.clone();
        modal.executing = true;
        modal.error = None;
        cx.notify();

        let mut req = self.build_lifecycle_request(operation, cx);
        let obj_name = req.name.clone();
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            if operation == SchemaObjectOperation::Drop {
                let confirmed = request_confirmation(
                    app_state.clone(),
                    ConfirmationPrompt::DangerAction {
                        title: format!("确认删除对象 {obj_name}"),
                        description: format!("此操作将永久删除 {obj_name}，请输入对象名称确认。"),
                        confirm_text: obj_name.clone(),
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.preview_modal {
                            m.executing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            }

            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                profile,
                op_title,
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.preview_modal {
                            m.executing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            req.production_confirmation = prod_confirm;

            let res = run_on_tokio(async move {
                engine
                    .schema_objects
                    .execute_lifecycle(conn_id, &req, "desktop")
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                match res {
                    Ok(resp) => {
                        // Preserve editor open and display ALL_ERRORS compilation diagnostics inline!
                        this.preview_modal = None;
                        this.compilation_errors = resp.compilation_errors;
                        let status_text = if this.compilation_errors.is_empty() {
                            format!("已执行对象操作：{obj_name}")
                        } else {
                            format!(
                                "已执行 {obj_name}，但存在 {} 条编译诊断错误（见下方 ALL_ERRORS 面板）",
                                this.compilation_errors.len()
                            )
                        };
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: if this.compilation_errors.is_empty() {
                                        StatusKind::Success
                                    } else {
                                        StatusKind::Error
                                    },
                                    text: status_text,
                                    detail: None,
                                },
                                cx,
                            );
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: conn_id,
                                schema: schema.clone(),
                            });
                        });
                        this.load_list(window, cx);
                    }
                    Err(err) => {
                        if let Some(ref mut m) = this.preview_modal {
                            m.executing = false;
                            m.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_invoke_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let ddl = self.source_editor.read(cx).value().to_string();
        let schema = self.schema_name.clone();
        let kind = self.active_kind;
        let introspected = self.introspected_params.clone();
        self.invoke_modal.update(cx, |m, cx| {
            m.open_for_with_metadata(schema, kind, name, &introspected, &ddl, window, cx);
        });
        cx.notify();
    }

    fn render_preview_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let modal = self.preview_modal.as_ref()?;
        let editor = modal.editor.clone();
        let title = modal.title.clone();
        let stmt_cnt = modal.statements.len();
        let executing = modal.executing;
        let err = modal.error.clone();
        let is_drop = modal.operation == SchemaObjectOperation::Drop;

        let backdrop = div()
            .id("so-preview-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.preview_focus)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.app_state.read(cx).pending_confirmation.is_some() {
                    cx.propagate();
                } else if this.preview_modal.as_ref().is_some_and(|m| !m.executing) {
                    this.preview_modal = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && this.app_state.read(cx).pending_confirmation.is_none()
                    && this.preview_modal.as_ref().is_some_and(|m| !m.executing)
                {
                    cx.stop_propagation();
                    this.preview_modal = None;
                    cx.notify();
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.preview_modal.as_ref().is_some_and(|m| !m.executing) {
                    this.preview_modal = None;
                    cx.notify();
                }
            }))
            .child(animate_modal_card(
                "so-preview-anim",
                div()
                    .id("so-preview-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .h(px(440.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                        .child(modal_header(
                            IconName::FileCode,
                            format!("SQL 预览 — {title}（{stmt_cnt} 条）"),
                            Button::new("so-prev-close")
                                .ghost()
                                .small()
                                .icon(ComponentIconName::Close)
                                .disabled(executing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_modal = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                            tokens,
                        ))
                        .when_some(err, |d, msg| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .mx(px(SPACE_XL))
                                    .mt(px(SPACE_MD))
                                    .child(inline_feedback_banner(false, msg, tokens)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .bg(ThemeTokens::color(tokens.surface))
                                .overflow_hidden()
                                .child(
                                    Editor::new(&editor)
                                        .h_full()
                                        .appearance(false)
                                        .bordered(false)
                                        .readonly(true),
                                ),
                        )
                        .child(
                            action_bar(tokens)
                                .child(div())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Button::new("so-prev-cancel")
                                                .ghost()
                                                .label("取消")
                                                .disabled(executing)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.preview_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("so-prev-exec")
                                                .when(is_drop, |b| b.danger())
                                                .when(!is_drop, |b| b.primary())
                                                .icon(if is_drop {
                                                    IconName::Trash
                                                } else {
                                                    IconName::Check
                                                })
                                                .label("确认执行")
                                                .loading(executing)
                                                .disabled(executing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.execute_previewed_operation(window, cx);
                                                })),
                                        ),
                                ),
                        ),
            ));
        Some(window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop))
    }
}

impl Render for SchemaObjectManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let kinds = supported_schema_object_kinds(self.capabilities.as_ref());
        let active_kind = self.active_kind;
        let cap = self.capabilities.as_ref();

        let can_create = supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Create)
            || supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Replace);
        let can_drop = supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Drop);
        let can_refresh = active_kind == SchemaObjectKind::MaterializedView
            && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Refresh);
        let can_toggle = active_kind == SchemaObjectKind::Trigger
            && (supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Enable)
                || supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Disable));
        let can_invoke = matches!(
            active_kind,
            SchemaObjectKind::Procedure | SchemaObjectKind::Function
        ) && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Invoke);

        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type);
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let kind_bar = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .children(kinds.iter().enumerate().map(|(ix, &k)| {
                let active = k == active_kind;
                let (k_icon, k_color) = kind_icon_and_color(k, &tokens);
                accent_sub_tab_pill(
                    ("so-kind-tab", ix),
                    Some(k_icon),
                    k.label(),
                    active.then_some(self.objects.len()),
                    false,
                    active,
                    k_color,
                    &tokens,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.active_kind = k;
                        this.selected_name.clear();
                        this.introspected_params.clear();
                        this.compilation_errors.clear();
                        this.dependencies.clear();
                        this.load_list(window, cx);
                    }),
                )
            }))
            .into_any_element();

        // Left list sidebar (hairline master-detail split, no boxed cards)
        let kw_raw = self.keyword_input.read(cx).value().trim().to_string();
        let kw_lower = kw_raw.to_lowercase();
        let filtered_objects: Vec<SchemaObjectSummary> = self
            .objects
            .iter()
            .filter(|o| kw_lower.is_empty() || o.name.to_lowercase().contains(&kw_lower))
            .cloned()
            .collect();

        let (item_icon, item_icon_color) = kind_icon_and_color(active_kind, &tokens);
        let (_, sel_item_bg, sel_item_border) = tokens.badge_tint(item_icon_color);
        let selected_obj_status = self
            .objects
            .iter()
            .find(|o| o.name == self.selected_name)
            .map(|o| o.status.clone());

        let object_list = div()
            .w(px(268.0))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(SPACE_MD))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_SM))
                    .child(Input::new(&self.keyword_input).small().cleanable(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_XS))
                            .child(
                                segmented_trough(&tokens).children(
                                    [
                                        ObjectStatusFilter::All,
                                        ObjectStatusFilter::Valid,
                                        ObjectStatusFilter::Invalid,
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, sf)| {
                                        let active = self.status_filter == sf;
                                        let sf_accent = match sf {
                                            ObjectStatusFilter::All => None,
                                            ObjectStatusFilter::Valid => Some(tokens.success),
                                            ObjectStatusFilter::Invalid => Some(tokens.danger),
                                        };
                                        segmented_sm_tinted_item(
                                            ("so-sf", i),
                                            sf.short_label(),
                                            active,
                                            sf_accent,
                                            &tokens,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.status_filter = sf;
                                                this.load_list(window, cx);
                                            }),
                                        )
                                    }),
                                ),
                            )
                            .child(
                                Button::new("so-refresh-list")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("刷新列表")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_list(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(if self.loading_list {
                PanelLoading::render("加载对象列表...", &tokens).into_any_element()
            } else if filtered_objects.is_empty() {
                PanelEmpty::render(
                    IconName::Code,
                    format!("暂无{}", active_kind.label()),
                    None,
                    &tokens,
                )
                .into_any_element()
            } else {
                div()
                    .id("so-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2XS))
                            .children(filtered_objects.into_iter().enumerate().map(|(i, item)| {
                                let is_sel = item.name == self.selected_name;
                                let status_up = item.status.trim().to_ascii_uppercase();
                                let is_invalid = status_up == "INVALID";
                                let is_disabled = status_up.contains("DISABLE");
                                let name_click = item.name.clone();
                                let mut row_el = div()
                                    .id(("so-item", i))
                                    .relative()
                                    .h(px(ROW_LIST))
                                    .px(px(SPACE_MD))
                                    .rounded(ThemeTokens::radius_md())
                                    .cursor_pointer()
                                    .bg(if is_sel {
                                        sel_item_bg
                                    } else {
                                        ThemeTokens::transparent()
                                    })
                                    .border_1()
                                    .border_color(if is_sel {
                                        sel_item_border
                                    } else {
                                        ThemeTokens::transparent()
                                    })
                                    .hover(move |s| {
                                        s.bg(if is_sel { sel_item_bg } else { hover_bg })
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.load_detail(name_click.clone(), window, cx);
                                        }),
                                    )
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_SM));

                                if is_sel {
                                    row_el = row_el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top(px(SPACE_XS))
                                            .bottom(px(SPACE_XS))
                                            .w(px(2.5))
                                            .rounded(px(1.5))
                                            .bg(ThemeTokens::color(item_icon_color)),
                                    );
                                }

                                row_el
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_hidden()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(
                                                Icon::new(item_icon)
                                                    .size(px(ICON_SM))
                                                    .flex_shrink_0()
                                                    .text_color(ThemeTokens::color(
                                                        item_icon_color,
                                                    )),
                                            )
                                            .child(matched_text(
                                                &item.name,
                                                &kw_raw,
                                                tokens.text,
                                                &tokens,
                                                FONT_MD,
                                                is_sel,
                                            )),
                                    )
                                    .child(if is_invalid {
                                        tinted_badge("INVALID", tokens.danger, &tokens)
                                            .into_any_element()
                                    } else if is_disabled {
                                        tinted_badge("DISABLED", tokens.warning, &tokens)
                                            .into_any_element()
                                    } else {
                                        status_dot(tokens.success).into_any_element()
                                    })
                            })),
                    )
                    .into_any_element()
            });

        // Right editor & inspector
        let source_text = self.source_editor.read(cx).value().to_string();
        let using_introspected = !self.introspected_params.is_empty();
        let parsed_params = if using_introspected {
            Vec::new()
        } else {
            extract_routine_params(&source_text)
        };
        let param_count = if using_introspected {
            self.introspected_params.len()
        } else {
            parsed_params.len()
        };

        let sub_tabs = [
            (InspectorSubTab::Source, "SQL 源码".to_string()),
            (InspectorSubTab::Parameters, format!("参数列表 ({param_count})")),
            (
                InspectorSubTab::Dependencies,
                format!("依赖关系 ({})", self.dependencies.len()),
            ),
        ];
        let sub_tab_bar = segmented_trough(&tokens).children(sub_tabs.into_iter().enumerate().map(
            |(ix, (tab, label))| {
                let active = self.sub_tab == tab;
                segmented_sm_item(("so-sub-tab", ix), label, active, false, &tokens).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.sub_tab = tab;
                        cx.notify();
                    }),
                )
            },
        ));

        let inspector_body = match self.sub_tab {
            InspectorSubTab::Source => div()
                .flex_1()
                .min_h_0()
                .bg(ThemeTokens::color(tokens.surface))
                .overflow_hidden()
                .child(
                    Editor::new(&self.source_editor)
                        .h_full()
                        .appearance(false)
                        .bordered(false),
                )
                .into_any_element(),
            InspectorSubTab::Parameters => {
                if using_introspected {
                    let mut sorted = self.introspected_params.clone();
                    sorted.sort_by_key(|p| p.ordinal_position);
                    div()
                        .id("so-params-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(px(SPACE_LG))
                                        .py(px(SPACE_SM))
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            "服务端元数据自省",
                                            tokens.success,
                                            &tokens,
                                        )),
                                )
                                .children(sorted.into_iter().map(|p| {
                                    let (m_lbl, m_accent) = match p.mode {
                                        RoutineParameterMode::In => ("→ IN", tokens.primary),
                                        RoutineParameterMode::Out => {
                                            ("← OUT", tokens.object_sequence)
                                        }
                                        RoutineParameterMode::InOut => {
                                            ("⇄ INOUT", tokens.object_routine)
                                        }
                                        RoutineParameterMode::Return => {
                                            ("⏎ RETURN", tokens.warning)
                                        }
                                    };
                                    metadata_row(&tokens)
                                        .flex_wrap()
                                        .child(tinted_badge(m_lbl, m_accent, &tokens))
                                        .child(
                                            div()
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(p.name),
                                        )
                                        .child(type_chip(p.data_type, &tokens))
                                        .when(!p.nullable, |d| d.child(key_badge("NN", &tokens)))
                                        .when_some(p.default_value, |d, dv| {
                                            d.child(
                                                div()
                                                    .font_family(active_mono_font())
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.code_string,
                                                    ))
                                                    .child(format!("= {dv}")),
                                            )
                                        })
                                        .when_some(p.remarks, |d, r| {
                                            d.child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_muted,
                                                    ))
                                                    .child(r),
                                            )
                                        })
                                })),
                        )
                        .into_any_element()
                } else if parsed_params.is_empty() {
                    PanelEmpty::render(IconName::Braces, "未解析到参数签名", None, &tokens)
                        .into_any_element()
                } else {
                    div()
                        .id("so-params-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(px(SPACE_LG))
                                        .py(px(SPACE_SM))
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            "DDL 源码解析回退",
                                            tokens.text_secondary,
                                            &tokens,
                                        )),
                                )
                                .children(parsed_params.into_iter().map(|p| {
                                    let (m_lbl, m_accent) =
                                        routine_param_mode_visual(p.mode, &tokens);
                                    metadata_row(&tokens)
                                        .child(tinted_badge(m_lbl, m_accent, &tokens))
                                        .child(
                                            div()
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(p.name),
                                        )
                                        .child(type_chip(p.type_hint, &tokens))
                                })),
                        )
                        .into_any_element()
                }
            }
            InspectorSubTab::Dependencies => {
                if self.dependencies.is_empty() {
                    PanelEmpty::render(IconName::Link, "暂无依赖对象信息", None, &tokens)
                        .into_any_element()
                } else {
                    div()
                        .id("so-deps-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(div().flex().flex_col().children(
                            self.dependencies.iter().enumerate().map(|(ix, dep)| {
                                metadata_row(&tokens)
                                    .child(
                                        Icon::new(IconName::Link)
                                            .size(px(ICON_SM))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.object_table)),
                                    )
                                    .child(
                                        div()
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child(format!("#{}", ix + 1)),
                                    )
                                    .child(
                                        div()
                                            .font_family(active_mono_font())
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(dep.clone()),
                                    )
                            }),
                        ))
                        .into_any_element()
                }
            }
        };

        // Oracle / OceanBase-Oracle ALL_ERRORS compilation diagnostics panel
        let diagnostics_panel = if self.compilation_errors.is_empty() {
            None
        } else {
            let errs = self.compilation_errors.clone();
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .max_h(px(160.0))
                    .border_t_1()
                    .border_color(ThemeTokens::color_alpha(tokens.danger, 0.45))
                    .bg(ThemeTokens::color_alpha(tokens.danger, 0.06))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .py(px(SPACE_SM))
                            .border_b_1()
                            .border_color(ThemeTokens::color_alpha(tokens.danger, 0.25))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .size(px(ICON_SM))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.danger)),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.danger))
                                    .child(format!(
                                        "编译诊断 (ALL_ERRORS · {} 条错误)",
                                        errs.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("so-diag-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .px(px(SPACE_LG))
                            .py(px(SPACE_SM))
                            .child(div().flex().flex_col().children(
                                errs.into_iter().map(|e| {
                                    div()
                                        .py(px(SPACE_XS))
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .text_size(px(FONT_SM))
                                        .child(tinted_badge(
                                            format!("第 {} 行, 列 {}", e.line, e.position),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(e.text),
                                        )
                                }),
                            )),
                    ),
            )
        };

        let entity_for_menu = cx.entity().clone();
        let drop_kind_label = active_kind.label();

        let (hdr_fg, hdr_bg, hdr_border) = tokens.badge_tint(item_icon_color);
        let status_pill_opt = selected_obj_status.as_deref().map(|st| {
            let up = st.trim().to_ascii_uppercase();
            if up == "INVALID" || !self.compilation_errors.is_empty() {
                tinted_badge("● INVALID", tokens.danger, &tokens)
            } else if up.contains("DISABLE") {
                tinted_badge("○ DISABLED", tokens.warning, &tokens)
            } else if active_kind == SchemaObjectKind::Trigger {
                tinted_badge("● ENABLED", tokens.success, &tokens)
            } else {
                tinted_badge("● VALID", tokens.success, &tokens)
            }
        });

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .h_full()
            .flex()
            .flex_col()
            // Object identity & action bar (`TOOLBAR_HEIGHT = 36px`, destructive Drop tucked inside `…` menu)
            .child(
                workspace_toolbar(&tokens)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .size(px(22.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(hdr_bg)
                                    .border_1()
                                    .border_color(hdr_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(item_icon)
                                            .size(px(ICON_SM))
                                            .text_color(hdr_fg),
                                    ),
                            )
                            .child(object_type_badge(
                                Some(active_kind),
                                active_kind.label(),
                                &tokens,
                            ))
                            .child(
                                div()
                                    .w(px(210.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.name_input).small()),
                            )
                            .when(self.single_object_mode, |d| {
                                d.when_some(db_type, |d, dt| d.child(db_type_badge(dt, &tokens)))
                                    .child(tinted_badge(
                                        self.schema_name
                                            .clone()
                                            .unwrap_or_else(|| "默认 Schema".into()),
                                        tokens.text_secondary,
                                        &tokens,
                                    ))
                            })
                            .when_some(status_pill_opt, |d, pill| d.child(pill))
                            .when(!is_docked && can_create, |d| {
                                d.child(
                                    Button::new("so-load-template")
                                        .ghost()
                                        .small()
                                        .icon(IconName::FileCode)
                                        .label("载入模板")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.load_starter_template(window, cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .when(!is_docked, |d| {
                                d.when(can_invoke, |d| {
                                    d.child(
                                        Button::new("so-invoke-btn")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("调用")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_invoke_modal(window, cx);
                                            })),
                                    )
                                })
                                .when(can_refresh, |d| {
                                    d.child(
                                        Button::new("so-refresh-mv")
                                            .ghost()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label("刷新物化视图")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Refresh,
                                                    "刷新物化视图",
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .when(can_toggle, |d| {
                                    d.child(
                                        Button::new("so-enable-trg")
                                            .ghost()
                                            .small()
                                            .label("启用")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Enable,
                                                    "启用触发器",
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("so-disable-trg")
                                            .ghost()
                                            .small()
                                            .label("禁用")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Disable,
                                                    "禁用触发器",
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .when(
                                    (can_invoke || can_refresh || can_toggle) && can_create,
                                    |d| d.child(hairline_v(14.0, &tokens)),
                                )
                                .when(can_create, |d| {
                                    d.child(
                                        Button::new("so-create-replace")
                                            .primary()
                                            .small()
                                            .icon(IconName::Save)
                                            .label("创建 / 替换")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Replace,
                                                    format!(
                                                        "创建 / 替换{}",
                                                        this.active_kind.label()
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                            })
                            .when(can_create || can_drop, |d| {
                                let ent = entity_for_menu.clone();
                                d.child(
                                    Button::new("so-more-menu")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Ellipsis)
                                        .tooltip("更多对象操作")
                                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                            menu = menu.min_w(px(176.0));
                                            if can_create {
                                                let e_tpl = ent.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new("载入初始 DDL 模板")
                                                        .icon(IconName::FileCode)
                                                        .on_click(move |_, window, cx| {
                                                            e_tpl.update(cx, |this, cx| {
                                                                this.load_starter_template(
                                                                    window, cx,
                                                                );
                                                            });
                                                        }),
                                                );
                                            }
                                            if can_create && can_drop {
                                                menu = menu.separator();
                                            }
                                            if can_drop {
                                                let e_drop = ent.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(format!(
                                                        "删除{drop_kind_label}…"
                                                    ))
                                                    .icon(IconName::Trash)
                                                    .danger()
                                                    .on_click(move |_, window, cx| {
                                                        e_drop.update(cx, |this, cx| {
                                                            this.open_lifecycle_preview(
                                                                SchemaObjectOperation::Drop,
                                                                format!(
                                                                    "删除{}",
                                                                    this.active_kind.label()
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                                );
                                            }
                                            menu
                                        }),
                                )
                            }),
                    ),
            )
            .child(sub_toolbar(&tokens).child(sub_tab_bar))
            .when_some(self.error.clone(), |d, err| {
                d.child(
                    div().flex_shrink_0().p(px(SPACE_MD)).child(ErrorBanner::render(
                        "so-retry",
                        err,
                        Some(cx.listener(|this, _, window, cx| this.load_list(window, cx))),
                        &tokens,
                    )),
                )
            })
            .child(if self.loading_detail {
                PanelLoading::render("正在加载对象源码...", &tokens).into_any_element()
            } else {
                inspector_body
            })
            .when_some(diagnostics_panel, |d, panel| d.child(panel));

        let preview_modal = self.render_preview_modal(window, &tokens, cx);

        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .when(!self.single_object_mode, |d| {
                d.child(
                    workspace_toolbar(&tokens)
                        .child(kind_bar)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .when_some(db_type, |d, dt| d.child(db_type_badge(dt, &tokens)))
                                .child(tinted_badge(
                                    self.schema_name
                                        .clone()
                                        .unwrap_or_else(|| "默认 Schema".into()),
                                    tokens.text_secondary,
                                    &tokens,
                                )),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .when(!self.single_object_mode, |d| d.child(object_list))
                    .child(right_pane),
            )
            .when_some(preview_modal, |d, m| d.child(m))
            .child(self.invoke_modal.clone())
    }
}

trait SchemaWhenExt: Sized {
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

impl SchemaWhenExt for gpui_kit::Div {}
impl SchemaWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}
impl SchemaWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_filter_maps_valid_and_invalid_cleanly() {
        assert_eq!(ObjectStatusFilter::All.as_api_filter(), None);
        assert_eq!(ObjectStatusFilter::Valid.as_api_filter(), Some("VALID"));
        assert_eq!(ObjectStatusFilter::Invalid.as_api_filter(), Some("INVALID"));
    }
}
