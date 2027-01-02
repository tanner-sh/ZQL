use crate::{
    i18n::{
        CommonMsg, SchemaObjectMsg,
        schema_objects::{
            format_create_replace_title, format_diag_heading, format_diag_line_col,
            format_drop_confirm_desc, format_drop_confirm_title, format_drop_kind_menu,
            format_drop_kind_title, format_empty_kind_list, format_exec_success_status,
            format_exec_with_errors_status, format_preview_modal_title, format_sub_tab_deps,
            format_sub_tab_params,
        },
    },
    routine_invoke::{RoutineInvokeModal, extract_routine_params, routine_param_mode_visual},
    runtime::{ensure_production_confirmation, request_confirmation, update_weak},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;
use zql_client::WorkbenchClient;
use zql_core::{
    CapabilityReport, CompilationError, RoutineParameterMeta, RoutineParameterMode,
    SchemaObjectKind, SchemaObjectLifecycleRequest, SchemaObjectOperation, SchemaObjectSummary,
    StatusKind, WorkspaceStatus,
    i18n::{Locale, current_locale},
};
use zql_ui_shell::{
    AppState, CONTROL_SM, ConfirmationPrompt, DockBadgeTone, DocumentTabId, DropdownOption,
    DropdownSelect, DropdownTone, ErrorBanner, FONT_MD, FONT_SM, FONT_XS, HeaderDockAction,
    HeaderDockState, ICON_SM, MODAL_FORM_WIDTH, ModalShell, PanelEmpty, PanelLoading, ROW_LIST,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, SegmentedControl, SegmentedOption,
    ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent, active_mono_font, bind_sql_editor_actions,
    db_type_badge_for, hairline_v, inline_feedback_banner, key_badge, matched_text, metadata_row,
    object_type_badge,
    status_dot, sub_toolbar, tinted_badge, type_chip, workspace_toolbar, zql_icon_button,
    zql_tool_button,
};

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

    pub fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::All => SchemaObjectMsg::StatusAll.get(locale),
            Self::Valid => "VALID",
            Self::Invalid => "INVALID",
        }
    }

    pub fn label(self) -> &'static str {
        self.label_for(current_locale())
    }

    fn short_label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::All => SchemaObjectMsg::StatusAllShort.get(locale),
            Self::Valid => SchemaObjectMsg::StatusValidShort.get(locale),
            Self::Invalid => SchemaObjectMsg::StatusInvalidShort.get(locale),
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
    /// Immutable request snapshot frozen at preview time to prevent TOCTOU (P1-03).
    request: SchemaObjectLifecycleRequest,
    target_table: Option<String>,
    expected_structure_version: Option<String>,
    title: String,
    statements: Vec<String>,
    editor: Entity<EditorState>,
    executing: bool,
    error: Option<String>,
}

/// Pure helper evaluating whether an async detail/list response is still current (P1-03).
fn is_detail_response_current(
    current_rev: u64,
    req_rev: u64,
    current_kind: SchemaObjectKind,
    req_kind: SchemaObjectKind,
    current_selected: &str,
    req_name: &str,
) -> bool {
    current_rev == req_rev && current_kind == req_kind && current_selected == req_name
}

fn is_list_response_current(
    current_rev: u64,
    req_rev: u64,
    current_kind: SchemaObjectKind,
    req_kind: SchemaObjectKind,
) -> bool {
    current_rev == req_rev && current_kind == req_kind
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
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    instance_id: String,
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
    filtered_indices: Vec<usize>,
    list_scroll_handle: UniformListScrollHandle,
    selected_name: String,
    selected_status: Option<String>,
    selected_target_table: Option<String>,
    loaded_structure_version: Option<String>,
    saved_name: String,
    saved_source: String,
    dirty: bool,
    suppress_dirty_events: bool,
    name_input: Entity<InputState>,
    source_editor: Entity<EditorState>,
    introspected_params: Vec<RoutineParameterMeta>,
    dependencies: Vec<String>,
    compilation_errors: Vec<CompilationError>,
    sub_tab: InspectorSubTab,

    list_revision: u64,
    detail_revision: u64,
    preview_revision: u64,
    loading_list: bool,
    loading_detail: bool,
    error: Option<String>,

    preview_modal: Option<LifecyclePreviewModal>,
    invoke_modal: Entity<RoutineInvokeModal>,
    _subs: Vec<Subscription>,
}

impl SchemaObjectManagerView {
    pub fn source_editor(&self) -> Entity<EditorState> {
        self.source_editor.clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        initial_kind: SchemaObjectKind,
        initial_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let keyword_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SchemaObjectMsg::FilterPlaceholder.get(locale))
                .clean_on_escape()
        });
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SchemaObjectMsg::ObjectNamePlaceholder.get(locale))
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
            let mut modal =
                RoutineInvokeModal::new(client.clone(), app_state.clone(), connection_id);
            modal.ensure_app_state_observed(cx);
            modal
        });

        let sub_kw = cx.subscribe_in(
            &keyword_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.load_list(window, cx);
                } else if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let sub_source =
            cx.subscribe_in(&source_editor, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && !this.suppress_dirty_events
                    && !this.loading_detail
                {
                    this.recompute_dirty(cx);
                }
            });
        let sub_name = cx.subscribe_in(&name_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change)
                && !this.suppress_dirty_events
                && !this.loading_detail
            {
                this.recompute_dirty(cx);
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
                WorkbenchEvent::CloseTab(id) if *id == this.tab_id => {
                    this.preview_modal = None;
                    this.sync_preview_modal_guard(cx);
                    this.invoke_modal.update(cx, |m, cx| m.clear_guards(cx));
                }
                WorkbenchEvent::LanguageChanged(locale) => {
                    this.keyword_input.update(cx, |inp, cx| {
                        inp.set_placeholder(
                            SchemaObjectMsg::FilterPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    this.name_input.update(cx, |inp, cx| {
                        inp.set_placeholder(
                            SchemaObjectMsg::ObjectNamePlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id) =>
                {
                    let locale = this.app_state.read(cx).locale();
                    match action_id.as_str() {
                        "so.template" => this.request_load_starter_template(window, cx),
                        "so.run" => this.open_invoke_modal(window, cx),
                        "so.refresh_mv" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Refresh,
                            SchemaObjectMsg::ActionRefreshMv.get(locale),
                            window,
                            cx,
                        ),
                        "so.enable" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Enable,
                            SchemaObjectMsg::ActionEnableTrigger.get(locale),
                            window,
                            cx,
                        ),
                        "so.disable" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Disable,
                            SchemaObjectMsg::ActionDisableTrigger.get(locale),
                            window,
                            cx,
                        ),
                        "so.save" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Replace,
                            format_create_replace_title(this.active_kind.label_for(locale), locale),
                            window,
                            cx,
                        ),
                        "so.drop" => this.open_lifecycle_preview(
                            SchemaObjectOperation::Drop,
                            format_drop_kind_title(this.active_kind.label_for(locale), locale),
                            window,
                            cx,
                        ),
                        "so.refresh_list" => {
                            if this.single_object_mode && !this.selected_name.is_empty() {
                                let name = this.selected_name.clone();
                                this.request_load_detail(name, window, cx);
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
            client,
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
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
            filtered_indices: Vec::new(),
            list_scroll_handle: UniformListScrollHandle::new(),
            selected_name: initial_name.clone(),
            selected_status: None,
            selected_target_table: None,
            loaded_structure_version: None,
            saved_name: initial_name.clone(),
            saved_source: String::new(),
            dirty: false,
            suppress_dirty_events: false,
            name_input,
            source_editor,
            introspected_params: Vec::new(),
            dependencies: Vec::new(),
            compilation_errors: Vec::new(),
            sub_tab: InspectorSubTab::Source,
            list_revision: 0,
            detail_revision: 0,
            preview_revision: 0,
            loading_list: false,
            loading_detail: false,
            error: None,
            preview_modal: None,
            invoke_modal,
            _subs: vec![sub_kw, sub_source, sub_name, sub_app_state, sub_events],
        };
        view.sync_header_dock(cx);
        view.load_capabilities_and_list(window, cx);
        if !initial_name.is_empty() {
            view.load_detail(initial_name, window, cx);
        }
        view
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        let locale = {
            let state = self.app_state.read(cx);
            if state.active_tab_id.as_ref() != Some(&self.tab_id) {
                return;
            }
            state.locale()
        };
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
        let can_invoke =
            matches!(
                active_kind,
                SchemaObjectKind::Procedure | SchemaObjectKind::Function
            ) && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Invoke);

        let mut actions = Vec::new();
        if can_create {
            actions.push(HeaderDockAction {
                id: "so.template".into(),
                label: SchemaObjectMsg::ActionLoadTemplate.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_invoke {
            actions.push(HeaderDockAction {
                id: "so.run".into(),
                label: SchemaObjectMsg::ActionInvoke.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_refresh {
            actions.push(HeaderDockAction {
                id: "so.refresh_mv".into(),
                label: SchemaObjectMsg::ActionRefreshMv.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_toggle {
            actions.push(HeaderDockAction {
                id: "so.enable".into(),
                label: SchemaObjectMsg::ActionEnable.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "so.disable".into(),
                label: SchemaObjectMsg::ActionDisable.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        if can_create {
            actions.push(HeaderDockAction {
                id: "so.save".into(),
                label: SchemaObjectMsg::DockActionSave.get(locale).into(),
                shortcut: None,
                primary: true,
                danger: false,
                disabled: false,
            });
        }
        let _ = can_drop;
        actions.push(HeaderDockAction {
            id: "so.refresh_list".into(),
            label: CommonMsg::Refresh.get(locale).into(),
            shortcut: None,
            primary: false,
            danger: false,
            disabled: self.loading_list || self.loading_detail,
        });

        self.app_state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(
                HeaderDockState {
                    actions,
                    badge_text: None,
                },
                DockBadgeTone::Default,
                cx,
            );
        });
    }

    fn sync_preview_modal_guard(&self, cx: &mut Context<Self>) {
        let key = format!("schema-obj-preview:{}", self.instance_id);
        let active = self.preview_modal.is_some();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    fn sync_dirty_flag(&mut self, dirty: bool, cx: &mut Context<Self>) {
        if self.dirty != dirty {
            self.dirty = dirty;
            let id = self.tab_id.clone();
            self.app_state
                .update(cx, |s, cx| s.set_tab_dirty(&id, dirty, cx));
            cx.notify();
        }
    }

    fn recompute_dirty(&mut self, cx: &mut Context<Self>) {
        let cur_source = self.source_editor.read(cx).value();
        let cur_name = self.name_input.read(cx).value();
        if let Some(dirty) = compute_editor_dirty(
            self.suppress_dirty_events,
            self.loading_detail,
            cur_name.as_ref(),
            &self.saved_name,
            cur_source.as_ref(),
            &self.saved_source,
        ) {
            self.sync_dirty_flag(dirty, cx);
        }
    }

    fn confirm_discard_if_dirty(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        proceed: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty {
            proceed(self, window, cx);
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: SchemaObjectMsg::DiscardSourceTitle.get(locale).into(),
            description: SchemaObjectMsg::DiscardSourceDesc.get(locale).into(),
            confirm_label: SchemaObjectMsg::DiscardSourceConfirm.get(locale).into(),
            danger: false,
        };
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if request_confirmation(app_state, prompt, cx).await.is_some() {
                update_weak(&weak, cx, |this, window, cx| {
                    proceed(this, window, cx);
                });
            }
        })
        .detach();
    }

    fn request_load_detail(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if name == self.selected_name && !self.dirty {
            self.load_detail(name, window, cx);
            return;
        }
        self.confirm_discard_if_dirty(window, cx, move |this, window, cx| {
            this.load_detail(name, window, cx);
        });
    }

    fn request_switch_kind(
        &mut self,
        kind: SchemaObjectKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_kind == kind {
            return;
        }
        self.confirm_discard_if_dirty(window, cx, move |this, window, cx| {
            this.detail_revision = this.detail_revision.wrapping_add(1);
            this.loading_detail = false;
            this.active_kind = kind;
            this.selected_name.clear();
            this.selected_status = None;
            this.selected_target_table = None;
            this.loaded_structure_version = None;
            this.saved_name.clear();
            this.saved_source.clear();
            this.suppress_dirty_events = true;
            this.name_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            this.source_editor
                .update(cx, |ed, cx| ed.set_value("", window, cx));
            this.suppress_dirty_events = false;
            this.sync_dirty_flag(false, cx);
            this.introspected_params.clear();
            this.compilation_errors.clear();
            this.dependencies.clear();
            this.load_list(window, cx);
        });
    }

    fn request_load_starter_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard_if_dirty(window, cx, |this, window, cx| {
            this.load_starter_template(window, cx);
        });
    }

    fn load_capabilities_and_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let conn_id = self.connection_id;
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let cap = client.connections().capabilities(conn_id).await.ok();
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
        self.list_revision = self.list_revision.wrapping_add(1);
        let rev = self.list_revision;
        self.loading_list = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let client = self.client.clone();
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
            let res = client
                .metadata()
                .list_schema_objects(conn_id, schema, Some(kind), kw)
                .await
                .map(|mut items| {
                    if let Some(ref sf) = status_f
                        && !sf.is_empty()
                    {
                        items.retain(|it| it.status.eq_ignore_ascii_case(sf));
                    }
                    items
                });

            update_weak(&weak, cx, |this, _, cx| {
                if !is_list_response_current(this.list_revision, rev, this.active_kind, kind) {
                    return;
                }
                this.loading_list = false;
                match res {
                    Ok(items) => {
                        if let Some(found) = items.iter().find(|o| o.name == this.selected_name) {
                            this.selected_status = Some(found.status.clone());
                        }
                        this.objects = items;
                    }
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
        self.detail_revision = self.detail_revision.wrapping_add(1);
        let rev = self.detail_revision;
        self.loading_detail = true;
        self.selected_name = name.clone();
        self.selected_status = self
            .objects
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.status.clone());
        // Keep `saved_name` aligned and clear dirty before updating `name_input`, so deferred
        // `InputEvent::Change` events emitted during/after async load cannot mark the editor dirty (P1-03).
        self.saved_name = name.clone();
        self.sync_dirty_flag(false, cx);
        self.suppress_dirty_events = true;
        self.name_input
            .update(cx, |inp, cx| inp.set_value(name.clone(), window, cx));
        self.suppress_dirty_events = false;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let client = self.client.clone();
        let conn_id = self.connection_id;
        let kind = self.active_kind;
        let schema = self.schema_name.clone();
        let fetch_status = self.single_object_mode || self.selected_status.is_none();
        let expected_name = name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = async {
                let detail = client
                    .metadata()
                    .schema_object_detail(conn_id, kind, schema.clone(), name.clone())
                    .await?;
                let status_opt = if fetch_status {
                    client
                        .metadata()
                        .list_schema_objects(conn_id, schema, Some(kind), Some(name.clone()))
                        .await
                        .ok()
                        .and_then(|items| {
                            items
                                .into_iter()
                                .find(|o| o.name.eq_ignore_ascii_case(&name))
                                .map(|o| o.status)
                        })
                } else {
                    None
                };
                Ok::<_, zql_core::ZqlError>((detail, status_opt))
            }
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                // Guard against slow async detail overwriting a newly selected object (P1-03).
                if !is_detail_response_current(
                    this.detail_revision,
                    rev,
                    this.active_kind,
                    kind,
                    &this.selected_name,
                    &expected_name,
                ) {
                    return;
                }
                this.loading_detail = false;
                match res {
                    Ok((detail, status_opt)) => {
                        this.selected_target_table = detail.target_table;
                        this.loaded_structure_version = Some(
                            zql_core::schema_object_structure_version(&detail.source),
                        );
                        this.introspected_params = detail.parameters;
                        this.dependencies = detail.dependencies;
                        this.compilation_errors = detail.compilation_errors;
                        if let Some(st) = status_opt {
                            this.selected_status = Some(st);
                        } else if !this.compilation_errors.is_empty() {
                            this.selected_status = Some("INVALID".into());
                        }
                        this.saved_name = expected_name;
                        this.saved_source = detail.source.clone();
                        this.suppress_dirty_events = true;
                        this.source_editor.update(cx, |ed, cx| {
                            ed.set_value(detail.source, window, cx);
                        });
                        this.suppress_dirty_events = false;
                        this.sync_dirty_flag(false, cx);
                    }
                    Err(err) => {
                        this.introspected_params.clear();
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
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
        self.detail_revision = self.detail_revision.wrapping_add(1);
        let rev = self.detail_revision;
        let kind = self.active_kind;
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .schema_object_template(conn_id, kind, schema, name.clone())
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.detail_revision != rev || this.active_kind != kind {
                    return;
                }
                match res {
                    Ok(tpl) => {
                        this.loading_detail = false;
                        this.error = None;
                        this.selected_target_table = None;
                        this.loaded_structure_version = None;
                        this.introspected_params.clear();
                        this.compilation_errors.clear();
                        this.selected_status = None;
                        this.suppress_dirty_events = true;
                        this.name_input
                            .update(cx, |inp, cx| inp.set_value(name.clone(), window, cx));
                        this.selected_name = name;
                        this.source_editor
                            .update(cx, |ed, cx| ed.set_value(tpl, window, cx));
                        this.suppress_dirty_events = false;
                        this.recompute_dirty(cx);
                        this.sub_tab = InspectorSubTab::Source;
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
        let title = title.into();
        let same_selected = req.name.eq_ignore_ascii_case(&self.selected_name);
        let target_table = if same_selected {
            self.selected_target_table.clone()
        } else {
            None
        };
        let expected_version = if operation != SchemaObjectOperation::Create && same_selected {
            self.loaded_structure_version.clone()
        } else {
            None
        };
        self.preview_revision = self.preview_revision.wrapping_add(1);
        let rev = self.preview_revision;
        let conn_id = self.connection_id;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .preview_schema_object_lifecycle_checked(
                    conn_id,
                    req.clone(),
                    target_table.clone(),
                    expected_version.clone(),
                )
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.preview_revision != rev {
                    return;
                }
                match res {
                    Ok(resp) => {
                        let sql = resp.statements.join(";\n");
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(this.connection_id)
                            .map(|c| c.db_type);
                        let editor = cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
                            .line_number(true)
                            .soft_wrap(true)
                            .default_value(sql)
                        });
                        this.preview_modal = Some(LifecyclePreviewModal {
                            request: req,
                            target_table,
                            expected_structure_version: expected_version,
                            title,
                            statements: resp.statements,
                            editor,
                            executing: false,
                            error: None,
                        });
                        this.sync_preview_modal_guard(cx);
                        window.focus(&this.preview_focus, cx);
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

    fn execute_previewed_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (mut req, target_table, expected_version, op_title) = {
            let Some(ref mut modal) = self.preview_modal else {
                return;
            };
            if modal.executing {
                return;
            }
            modal.executing = true;
            modal.error = None;
            // Execute the exact frozen request snapshot from preview (eliminates TOCTOU — P1-03).
            (
                modal.request.clone(),
                modal.target_table.clone(),
                modal.expected_structure_version.clone(),
                modal.title.clone(),
            )
        };
        cx.notify();

        let locale = self.app_state.read(cx).locale();
        let operation = req.operation;
        let obj_name = req.name.clone();
        let saved_ddl = req.ddl.clone();
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            if operation == SchemaObjectOperation::Drop {
                let confirmed = request_confirmation(
                    app_state.clone(),
                    ConfirmationPrompt::DangerAction {
                        title: format_drop_confirm_title(&obj_name, locale),
                        description: format_drop_confirm_desc(&obj_name, locale),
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

            let res = client
                .metadata()
                .execute_schema_object_lifecycle_checked(
                    conn_id,
                    req,
                    target_table,
                    expected_version,
                )
                .await;

            update_weak(&weak, cx, |this, window, cx| {
                match res {
                    Ok(resp) => {
                        // Preserve editor open and display ALL_ERRORS compilation diagnostics inline!
                        this.preview_modal = None;
                        this.sync_preview_modal_guard(cx);
                        this.compilation_errors = resp.compilation_errors;
                        if matches!(
                            operation,
                            SchemaObjectOperation::Create | SchemaObjectOperation::Replace
                        ) {
                            this.saved_name = obj_name.clone();
                            if let Some(ddl) = saved_ddl {
                                this.loaded_structure_version =
                                    Some(zql_core::schema_object_structure_version(&ddl));
                                this.saved_source = ddl;
                            }
                            this.sync_dirty_flag(false, cx);
                        }
                        let status_locale = this.app_state.read(cx).locale();
                        let status_text = if this.compilation_errors.is_empty() {
                            format_exec_success_status(&obj_name, status_locale)
                        } else {
                            format_exec_with_errors_status(
                                &obj_name,
                                this.compilation_errors.len(),
                                status_locale,
                            )
                        };
                        let tab_id = this.tab_id.clone();
                        this.app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tab_id,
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
                        if this.single_object_mode {
                            if operation == SchemaObjectOperation::Drop {
                                // P2-11: Drop in single_object_mode closes the object tab cleanly.
                                this.sync_dirty_flag(false, cx);
                                this.app_state.update(cx, |s, cx| {
                                    s.close_tab(&tab_id, cx);
                                });
                                return;
                            }
                            // P2-11: Replace/Refresh/Enable/Disable reloads detail & status badge.
                            this.load_detail(obj_name, window, cx);
                        } else {
                            if operation == SchemaObjectOperation::Drop
                                && this.selected_name == obj_name
                            {
                                this.sync_dirty_flag(false, cx);
                            }
                            this.load_list(window, cx);
                        }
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
        let loaded_ver = if name.eq_ignore_ascii_case(&self.selected_name) {
            self.loaded_structure_version.clone()
        } else {
            None
        };
        self.invoke_modal.update(cx, |m, cx| {
            m.open_for_with_metadata(schema, kind, name, &introspected, &ddl, window, cx);
            if loaded_ver.is_some() {
                m.set_expected_structure_version(loaded_ver);
            }
        });
        cx.notify();
    }

    fn render_preview_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.preview_modal.as_ref()?;
        let editor = modal.editor.clone();
        let title = modal.title.clone();
        let stmt_cnt = modal.statements.len();
        let executing = modal.executing;
        let err = modal.error.clone();
        let is_drop = modal.request.operation == SchemaObjectOperation::Drop;
        let dismissible = !executing && self.app_state.read(cx).pending_confirmation.is_none();

        let body = div()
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
            );

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("so-prev-cancel")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .disabled(executing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_modal = None;
                        this.sync_preview_modal_guard(cx);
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
                    .label(SchemaObjectMsg::BtnConfirmExec.get(locale))
                    .loading(executing)
                    .disabled(executing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.execute_previewed_operation(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        let mut shell = ModalShell::new(
            "so-preview",
            IconName::FileCode,
            format_preview_modal_title(&title, stmt_cnt, locale),
        )
        .locale(locale)
        .width(MODAL_FORM_WIDTH)
        .height(440.0)
        .focus_handle(self.preview_focus.clone())
        .dismissible(dismissible)
        .body(body)
        .footer(None, Some(footer_right))
        .on_close(Rc::new(move |_, cx| {
            let _ = weak_close.update(cx, |this, cx| {
                if this.app_state.read(cx).pending_confirmation.is_none()
                    && this.preview_modal.as_ref().is_some_and(|m| !m.executing)
                {
                    this.preview_modal = None;
                    this.sync_preview_modal_guard(cx);
                    cx.notify();
                }
            });
        }));
        if let Some(msg) = err {
            shell = shell.banner(
                div()
                    .flex_shrink_0()
                    .mx(px(SPACE_XL))
                    .mt(px(SPACE_MD))
                    .child(inline_feedback_banner(false, msg, tokens)),
            );
        }
        Some(shell.render(window, tokens))
    }
}

impl Render for SchemaObjectManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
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
        let can_invoke =
            matches!(
                active_kind,
                SchemaObjectKind::Procedure | SchemaObjectKind::Function
            ) && supports_schema_object_op(cap, active_kind, SchemaObjectOperation::Invoke);

        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type);
        let (_, active_kind_color) = kind_icon_and_color(active_kind, &tokens);
        let kind_bar = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                DropdownSelect::new("so-kind-select")
                    .sm()
                    .locale(locale)
                    .placeholder(active_kind.label_for(locale))
                    .items(kinds.iter().enumerate().map(|(ix, &k)| {
                        let active = k == active_kind;
                        let (k_icon, k_color) = kind_icon_and_color(k, &tokens);
                        let weak = cx.weak_entity();
                        DropdownOption::new(format!("so-kind-opt-{ix}"), k.label_for(locale))
                            .icon(k_icon)
                            .selected(active)
                            .tone(DropdownTone::Tinted(k_color))
                            .on_select(move |window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.request_switch_kind(k, window, cx);
                                });
                            })
                    })),
            )
            .child(tinted_badge(
                self.objects.len().to_string(),
                active_kind_color,
                &tokens,
            ))
            .into_any_element();

        // Left list sidebar (hairline master-detail split, no boxed cards)
        let kw_raw = self.keyword_input.read(cx).value().trim().to_string();
        let kw_lower = kw_raw.to_lowercase();
        self.filtered_indices.clear();
        for (ix, o) in self.objects.iter().enumerate() {
            if kw_lower.is_empty() || o.name.to_lowercase().contains(&kw_lower) {
                self.filtered_indices.push(ix);
            }
        }
        let filtered_count = self.filtered_indices.len();

        let (item_icon, item_icon_color) = kind_icon_and_color(active_kind, &tokens);
        let (_, sel_item_bg, sel_item_border) = tokens.badge_tint(item_icon_color);
        let selected_obj_status = self
            .objects
            .iter()
            .find(|o| o.name == self.selected_name)
            .map(|o| o.status.clone())
            .or_else(|| self.selected_status.clone())
            .or_else(|| (!self.compilation_errors.is_empty()).then(|| "INVALID".to_string()));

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
                                div().flex_1().min_w_0().child(
                                    DropdownSelect::new("so-status-select")
                                        .sm()
                                        .full_width()
                                        .locale(locale)
                                        .items(
                                            [
                                                ObjectStatusFilter::All,
                                                ObjectStatusFilter::Valid,
                                                ObjectStatusFilter::Invalid,
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(
                                                |(i, sf)| {
                                                    let active = self.status_filter == sf;
                                                    let tone = match sf {
                                                        ObjectStatusFilter::All => {
                                                            DropdownTone::Normal
                                                        }
                                                        ObjectStatusFilter::Valid => {
                                                            DropdownTone::Tinted(tokens.success)
                                                        }
                                                        ObjectStatusFilter::Invalid => {
                                                            DropdownTone::Tinted(tokens.danger)
                                                        }
                                                    };
                                                    let weak = cx.weak_entity();
                                                    DropdownOption::new(
                                                        format!("so-sf-{i}"),
                                                        sf.short_label_for(locale),
                                                    )
                                                    .selected(active)
                                                    .tone(tone)
                                                    .on_select(move |window, cx| {
                                                        let _ = weak.update(cx, |this, cx| {
                                                            this.status_filter = sf;
                                                            this.load_list(window, cx);
                                                        });
                                                    })
                                                },
                                            ),
                                        ),
                                ),
                            )
                            .child(
                                zql_icon_button("so-refresh-list", IconName::RefreshCw)
                                    .tooltip(SchemaObjectMsg::TooltipRefreshList.get(locale))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_list(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(if self.loading_list {
                PanelLoading::render(SchemaObjectMsg::LoadingList.get(locale), &tokens)
                    .into_any_element()
            } else if filtered_count == 0 {
                PanelEmpty::render(
                    IconName::Code,
                    format_empty_kind_list(active_kind.label_for(locale), locale),
                    None,
                    &tokens,
                )
                .into_any_element()
            } else {
                let kw_for_list = kw_raw.clone();
                let list = uniform_list(
                    "so-list-scroll",
                    filtered_count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let tokens = this.app_state.read(cx).tokens();
                        let hover_bg = ThemeTokens::color(tokens.surface_hover);
                        range
                            .filter_map(|vis_ix| {
                                let obj_ix = *this.filtered_indices.get(vis_ix)?;
                                let item = this.objects.get(obj_ix)?;
                                Some((vis_ix, item))
                            })
                            .map(|(i, item)| {
                                let is_sel = item.name == this.selected_name;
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
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.request_load_detail(name_click.clone(), window, cx);
                                    }))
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
                                                &kw_for_list,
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
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.list_scroll_handle)
                .size_full();

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .p(px(SPACE_SM))
                    .child(list)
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
            (
                InspectorSubTab::Source,
                SchemaObjectMsg::SubTabSource.get(locale).to_string(),
            ),
            (
                InspectorSubTab::Parameters,
                format_sub_tab_params(param_count, locale),
            ),
            (
                InspectorSubTab::Dependencies,
                format_sub_tab_deps(self.dependencies.len(), locale),
            ),
        ];
        let sub_tab_bar = SegmentedControl::new("so-sub-tab-seg").sm().items(
            sub_tabs.into_iter().enumerate().map(|(ix, (tab, label))| {
                let active = self.sub_tab == tab;
                let weak = cx.weak_entity();
                SegmentedOption::new(("so-sub-tab", ix), label)
                    .selected(active)
                    .on_select(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.sub_tab = tab;
                            cx.notify();
                        });
                    })
            }),
        );

        let inspector_body = match self.sub_tab {
            InspectorSubTab::Source => bind_sql_editor_actions(
                div()
                    .id("so-source-editor-host")
                    .flex_1()
                    .min_h_0()
                    .bg(ThemeTokens::color(tokens.surface))
                    .overflow_hidden(),
                self.source_editor.clone(),
                self.app_state.clone(),
            )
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
                                            SchemaObjectMsg::ParamsSourceIntrospected.get(locale),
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
                    PanelEmpty::render(
                        IconName::Braces,
                        SchemaObjectMsg::EmptyParams.get(locale),
                        None,
                        &tokens,
                    )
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
                                            SchemaObjectMsg::ParamsSourceDdlFallback.get(locale),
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
                    PanelEmpty::render(
                        IconName::Link,
                        SchemaObjectMsg::EmptyDependencies.get(locale),
                        None,
                        &tokens,
                    )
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
                                    .child(format_diag_heading(errs.len(), locale)),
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
                            .child(div().flex().flex_col().children(errs.into_iter().map(|e| {
                                div()
                                    .py(px(SPACE_XS))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .child(tinted_badge(
                                        format_diag_line_col(e.line, e.position, locale),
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
                            }))),
                    ),
            )
        };

        let entity_for_menu = cx.entity().clone();
        let drop_kind_label = active_kind.label_for(locale);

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
                                    .size(px(CONTROL_SM))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(hdr_bg)
                                    .border_1()
                                    .border_color(hdr_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(item_icon).size(px(ICON_SM)).text_color(hdr_fg),
                                    ),
                            )
                            .child(object_type_badge(
                                Some(active_kind),
                                active_kind.label_for(locale),
                                &tokens,
                            ))
                            .child(
                                div()
                                    .w(px(210.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.name_input).small()),
                            )
                            .when(self.single_object_mode, |d| {
                                d.when_some(db_type, |d, dt| {
                                    d.child(db_type_badge_for(dt, locale, &tokens))
                                })
                                .child(tinted_badge(
                                    self.schema_name.clone().unwrap_or_else(|| {
                                        CommonMsg::DefaultSchema.get(locale).into()
                                    }),
                                    tokens.text_secondary,
                                    &tokens,
                                ))
                            })
                            .when_some(status_pill_opt, |d, pill| d.child(pill))
                            .when(!is_docked && can_create, |d| {
                                d.child(
                                    zql_tool_button(
                                        "so-load-template",
                                        IconName::FileCode,
                                        Some(
                                            SchemaObjectMsg::ActionLoadTemplate.get(locale).into(),
                                        ),
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.request_load_starter_template(window, cx);
                                        },
                                    )),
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
                                            .label(SchemaObjectMsg::ActionInvoke.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_invoke_modal(window, cx);
                                            })),
                                    )
                                })
                                .when(can_refresh, |d| {
                                    d.child(
                                        zql_tool_button(
                                            "so-refresh-mv",
                                            IconName::RefreshCw,
                                            Some(
                                                SchemaObjectMsg::ActionRefreshMv.get(locale).into(),
                                            ),
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                let loc = this.app_state.read(cx).locale();
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Refresh,
                                                    SchemaObjectMsg::ActionRefreshMv.get(loc),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                })
                                .when(can_toggle, |d| {
                                    d.child(
                                        Button::new("so-enable-trg")
                                            .ghost()
                                            .small()
                                            .label(SchemaObjectMsg::ActionEnable.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let loc = this.app_state.read(cx).locale();
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Enable,
                                                    SchemaObjectMsg::ActionEnableTrigger.get(loc),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("so-disable-trg")
                                            .ghost()
                                            .small()
                                            .label(SchemaObjectMsg::ActionDisable.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let loc = this.app_state.read(cx).locale();
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Disable,
                                                    SchemaObjectMsg::ActionDisableTrigger.get(loc),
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
                                            .label(
                                                SchemaObjectMsg::InlineActionCreateReplace
                                                    .get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let loc = this.app_state.read(cx).locale();
                                                this.open_lifecycle_preview(
                                                    SchemaObjectOperation::Replace,
                                                    format_create_replace_title(
                                                        this.active_kind.label_for(loc),
                                                        loc,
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
                                    zql_icon_button("so-more-menu", IconName::Ellipsis)
                                        .tooltip(SchemaObjectMsg::TooltipMoreActions.get(locale))
                                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                            menu = menu.min_w(px(212.0));
                                            if can_create {
                                                let e_tpl = ent.clone();
                                                menu = menu.item(
                                                    PopupMenuItem::new(
                                                        SchemaObjectMsg::MenuLoadStarterDdl
                                                            .get(locale),
                                                    )
                                                    .icon(IconName::FileCode)
                                                    .on_click(move |_, window, cx| {
                                                        e_tpl.update(cx, |this, cx| {
                                                            this.request_load_starter_template(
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
                                                    PopupMenuItem::new(format_drop_kind_menu(
                                                        drop_kind_label,
                                                        locale,
                                                    ))
                                                    .icon(IconName::Trash)
                                                    .danger()
                                                    .on_click(move |_, window, cx| {
                                                        e_drop.update(cx, |this, cx| {
                                                            let loc =
                                                                this.app_state.read(cx).locale();
                                                            this.open_lifecycle_preview(
                                                                SchemaObjectOperation::Drop,
                                                                format_drop_kind_title(
                                                                    this.active_kind.label_for(loc),
                                                                    loc,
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
                    div()
                        .flex_shrink_0()
                        .p(px(SPACE_MD))
                        .child(ErrorBanner::render_for(
                            "so-retry",
                            err,
                            Some(cx.listener(|this, _, window, cx| {
                                if this.single_object_mode && !this.selected_name.is_empty() {
                                    let name = this.selected_name.clone();
                                    this.load_detail(name, window, cx);
                                } else {
                                    this.load_list(window, cx);
                                }
                            })),
                            locale,
                            &tokens,
                        )),
                )
            })
            .child(if self.loading_detail {
                PanelLoading::render(SchemaObjectMsg::LoadingDetail.get(locale), &tokens)
                    .into_any_element()
            } else {
                inspector_body
            })
            .when_some(diagnostics_panel, |d, panel| d.child(panel));

        let preview_modal = self.render_preview_modal(window, &tokens, locale, cx);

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
                    workspace_toolbar(&tokens).child(kind_bar).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .when_some(db_type, |d, dt| {
                                d.child(db_type_badge_for(dt, locale, &tokens))
                            })
                            .child(tinted_badge(
                                self.schema_name
                                    .clone()
                                    .unwrap_or_else(|| CommonMsg::DefaultSchema.get(locale).into()),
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

/// Compute dirty state from current vs saved object name/source. Returns `None` while
/// programmatic updates are suppressed or an async `load_detail` is in flight so deferred GPUI
/// `InputEvent::Change` callbacks never falsely mark the editor dirty (P1-03).
pub fn compute_editor_dirty(
    suppress_dirty_events: bool,
    loading_detail: bool,
    cur_name: &str,
    saved_name: &str,
    cur_source: &str,
    saved_source: &str,
) -> Option<bool> {
    if suppress_dirty_events || loading_detail {
        return None;
    }
    Some(cur_source != saved_source || cur_name.trim() != saved_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_filter_maps_valid_and_invalid_cleanly() {
        assert_eq!(ObjectStatusFilter::All.as_api_filter(), None);
        assert_eq!(ObjectStatusFilter::Valid.as_api_filter(), Some("VALID"));
        assert_eq!(ObjectStatusFilter::Invalid.as_api_filter(), Some("INVALID"));
        for sf in [
            ObjectStatusFilter::All,
            ObjectStatusFilter::Valid,
            ObjectStatusFilter::Invalid,
        ] {
            for &loc in Locale::ALL {
                let short = sf.short_label_for(loc);
                assert!(!short.is_empty());
                if loc == Locale::En {
                    assert!(
                        !zql_core::i18n::contains_cjk(short),
                        "English status filter label should not contain CJK: {short}"
                    );
                }
            }
        }
    }

    #[test]
    fn supported_schema_object_kinds_handles_default_single_and_empty_capabilities() {
        assert_eq!(supported_schema_object_kinds(None), ALL_SCHEMA_OBJECT_KINDS);

        let make_report = |kinds: &[SchemaObjectKind]| -> CapabilityReport {
            let schema_objects: Vec<serde_json::Value> = kinds
                .iter()
                .map(|kind| {
                    serde_json::json!({
                        "kind": kind,
                        "operations": [SchemaObjectOperation::List],
                        "supportsStatusFilter": false,
                        "supportsParameters": false,
                        "supportsDependencies": false,
                        "supportsDiagnostics": false
                    })
                })
                .collect();
            serde_json::from_value(serde_json::json!({
                "connectionId": 1,
                "dbType": zql_core::DbType::Sqlite,
                "capabilities": {
                    "tableBrowse": true,
                    "tableEdit": true,
                    "tableDesign": true,
                    "explain": true,
                    "nativeBackupMethods": [],
                    "nativeRestoreMethods": [],
                    "schemaObjects": schema_objects
                },
                "serverInfo": null
            }))
            .expect("valid CapabilityReport fixture")
        };

        let single = make_report(&[SchemaObjectKind::Trigger]);
        assert_eq!(
            supported_schema_object_kinds(Some(&single)),
            vec![SchemaObjectKind::Trigger]
        );

        let empty = make_report(&[]);
        assert_eq!(
            supported_schema_object_kinds(Some(&empty)),
            vec![SchemaObjectKind::View]
        );
    }

    #[test]
    fn p1_03_revision_and_target_guards_reject_stale_async_responses() {
        assert!(is_detail_response_current(
            2,
            2,
            SchemaObjectKind::Procedure,
            SchemaObjectKind::Procedure,
            "proc_b",
            "proc_b"
        ));
        // Stale revision rejected
        assert!(!is_detail_response_current(
            3,
            2,
            SchemaObjectKind::Procedure,
            SchemaObjectKind::Procedure,
            "proc_b",
            "proc_b"
        ));
        // Switched object rejected even if revision somehow matched
        assert!(!is_detail_response_current(
            2,
            2,
            SchemaObjectKind::Procedure,
            SchemaObjectKind::Procedure,
            "proc_b",
            "proc_a"
        ));
        // Switched kind rejected
        assert!(!is_detail_response_current(
            2,
            2,
            SchemaObjectKind::Function,
            SchemaObjectKind::Procedure,
            "proc_b",
            "proc_b"
        ));
        assert!(is_list_response_current(
            5,
            5,
            SchemaObjectKind::View,
            SchemaObjectKind::View
        ));
        assert!(!is_list_response_current(
            6,
            5,
            SchemaObjectKind::View,
            SchemaObjectKind::View
        ));
        assert!(!is_list_response_current(
            5,
            5,
            SchemaObjectKind::Trigger,
            SchemaObjectKind::View
        ));
    }

    #[test]
    fn p1_03_loading_detail_ignores_deferred_change_events_without_false_dirty() {
        // Deferred `InputEvent::Change` flushing after `suppress_dirty_events` resets while
        // `loading_detail == true` must be ignored (never mark dirty on object switch).
        assert_eq!(
            compute_editor_dirty(
                false,
                true,
                "proc_b",
                "proc_a",
                "CREATE PROC a",
                "CREATE PROC a"
            ),
            None
        );
        assert_eq!(
            compute_editor_dirty(
                true,
                false,
                "proc_b",
                "proc_a",
                "CREATE PROC a",
                "CREATE PROC a"
            ),
            None
        );
        // Once detail finishes loading or fails cleanly, matching saved snapshot evaluates clean.
        assert_eq!(
            compute_editor_dirty(
                false,
                false,
                "proc_b",
                "proc_b",
                "CREATE PROC b",
                "CREATE PROC b"
            ),
            Some(false)
        );
        // Real user edits mark dirty; reverting clears dirty.
        assert_eq!(
            compute_editor_dirty(
                false,
                false,
                "proc_b",
                "proc_b",
                "CREATE PROC b -- edited",
                "CREATE PROC b"
            ),
            Some(true)
        );
        assert_eq!(
            compute_editor_dirty(
                false,
                false,
                "proc_b_renamed",
                "proc_b",
                "CREATE PROC b",
                "CREATE PROC b"
            ),
            Some(true)
        );
    }
}
