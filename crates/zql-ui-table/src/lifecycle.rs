use crate::{
    i18n::{
        CommonMsg, LifecycleMsg,
        lifecycle::{
            format_columns_heading, format_completed_status, format_danger_drop_heading,
            format_ddl_preview_heading, format_drop_confirm_desc, format_drop_confirm_title,
            format_drop_title, format_indexes_heading, format_prod_create_action,
            format_prod_drop_action, format_prod_rename_action, format_rename_title,
        },
    },
    runtime::{ensure_production_confirmation, request_confirmation, update_weak},
    style::constraint_toggle_pill,
    table_designer::{TableDesignDraft, supports_column_comments},
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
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
use zql_core::{DbType, StatusKind, TableLifecycleAction, WorkspaceStatus, i18n::Locale};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DRAWER_BROWSE_WIDTH, DiffLineKind, DrawerShell, DropdownOption,
    DropdownSelect, DropdownTone, FONT_MD, FONT_SM, ICON_MD, ROW_LIST, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WorkbenchEvent, callout_box, diff_line_row,
    form_row, group_header, inline_feedback_banner, labeled_field, readonly_field_box,
    table_head_strip, zql_icon_button, zql_tool_button,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableLifecycleMode {
    Create,
    Rename,
    Drop,
}

#[derive(Clone, Debug)]
pub enum TableLifecycleEvent {
    Completed {
        mode: TableLifecycleMode,
        table_name: String,
    },
    Closed,
}

struct CreateColInputs {
    id: usize,
    name: Entity<InputState>,
    type_name: Entity<InputState>,
    default_value: Entity<InputState>,
    comment: Entity<InputState>,
}

struct CreateIdxInputs {
    id: usize,
    name: Entity<InputState>,
    columns_csv: Entity<InputState>,
}

/// Drawer/modal for Create Table (visual column & index builder), Rename Table, and Drop Table —
/// all with exact DDL preview and production / destructive typed confirmation.
pub struct TableLifecyclePanel {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    instance_id: String,
    focus_handle: FocusHandle,
    was_open: bool,
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    mode: TableLifecycleMode,
    open: bool,

    // Create Table visual builder
    create_table_input: Entity<InputState>,
    draft: TableDesignDraft,
    col_inputs: Vec<CreateColInputs>,
    idx_inputs: Vec<CreateIdxInputs>,

    // Rename Table
    rename_input: Entity<InputState>,

    // Shared preview & status
    preview_revision: u64,
    version_revision: u64,
    loaded_structure_version: Option<String>,
    preview_editor: Option<Entity<EditorState>>,
    preview_statements: Vec<String>,
    busy: bool,
    error_message: Option<String>,
    _subs: Vec<Subscription>,
}

/// Pure helper checking whether a lifecycle preview callback still matches `(revision, mode)` (P2-10).
fn is_lifecycle_preview_current(
    current_rev: u64,
    req_rev: u64,
    current_mode: TableLifecycleMode,
    req_mode: TableLifecycleMode,
) -> bool {
    current_rev == req_rev && current_mode == req_mode
}

impl EventEmitter<TableLifecycleEvent> for TableLifecyclePanel {}

impl TableLifecyclePanel {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        table_name: String,
        mode: TableLifecycleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let db_type = app_state
            .read(cx)
            .connection_by_id(connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite);
        let initial_new_name = if mode == TableLifecycleMode::Create {
            if table_name.is_empty() {
                "new_table".to_string()
            } else {
                table_name.clone()
            }
        } else {
            format!("{table_name}_new")
        };

        let locale = app_state.read(cx).locale();
        let create_table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(LifecycleMsg::CreateTablePlaceholder.get(locale))
                .default_value(initial_new_name.clone())
        });
        let rename_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(LifecycleMsg::RenameTablePlaceholder.get(locale))
                .default_value(initial_new_name.clone())
        });
        let draft = TableDesignDraft::new_empty(db_type, schema_name.clone(), initial_new_name);
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.refresh_input_placeholders(*locale, window, cx);
                    cx.notify();
                }
            },
        );

        let mut panel = Self {
            client,
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
            focus_handle: cx.focus_handle(),
            was_open: false,
            connection_id,
            schema_name,
            table_name,
            mode,
            open: true,
            create_table_input,
            draft,
            col_inputs: Vec::new(),
            idx_inputs: Vec::new(),
            rename_input,
            preview_revision: 0,
            version_revision: 0,
            loaded_structure_version: None,
            preview_editor: None,
            preview_statements: Vec::new(),
            busy: false,
            error_message: None,
            _subs: vec![app_state_sub, lang_sub],
        };
        panel.sync_local_modal_guard(cx);
        panel.rebuild_create_inputs(window, cx);
        if matches!(mode, TableLifecycleMode::Rename | TableLifecycleMode::Drop) {
            panel.load_target_structure_version(window, cx);
        }
        panel
    }

    /// Seed the target table's optimistic-concurrency `structure_version` captured when the table
    /// detail was originally loaded so `RENAME`/`DROP` preserve server-side 409 stale checks.
    pub fn set_expected_structure_version(&mut self, version: Option<String>) {
        self.version_revision = self.version_revision.wrapping_add(1);
        self.loaded_structure_version = version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
    }

    fn load_target_structure_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_name.trim().is_empty()
            || !matches!(self.mode, TableLifecycleMode::Rename | TableLifecycleMode::Drop)
        {
            self.loaded_structure_version = None;
            return;
        }
        self.version_revision = self.version_revision.wrapping_add(1);
        let rev = self.version_revision;
        let client = self.client.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(detail) = client.metadata().object_detail(conn_id, schema, table).await {
                update_weak(&weak, cx, |this, _, _| {
                    if this.version_revision == rev && !detail.structure_version.is_empty() {
                        this.loaded_structure_version = Some(detail.structure_version);
                    }
                });
            }
        })
        .detach();
    }

    fn sync_local_modal_guard(&self, cx: &mut Context<Self>) {
        let key = format!("table-lifecycle:{}", self.instance_id);
        let active = self.open;
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    pub(crate) fn clear_local_modal_guard(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.sync_local_modal_guard(cx);
    }

    fn refresh_input_placeholders(
        &self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_table_input.update(cx, |inp, cx| {
            inp.set_placeholder(LifecycleMsg::CreateTablePlaceholder.get(locale), window, cx);
        });
        self.rename_input.update(cx, |inp, cx| {
            inp.set_placeholder(LifecycleMsg::RenameTablePlaceholder.get(locale), window, cx);
        });
        for col in &self.col_inputs {
            col.name.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::ColNamePlaceholder.get(locale), window, cx);
            });
            col.type_name.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::ColTypePlaceholder.get(locale), window, cx);
            });
            col.default_value.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::ColDefaultPlaceholder.get(locale), window, cx);
            });
            col.comment.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::ColCommentPlaceholder.get(locale), window, cx);
            });
        }
        for idx in &self.idx_inputs {
            idx.name.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::IdxNamePlaceholder.get(locale), window, cx);
            });
            idx.columns_csv.update(cx, |inp, cx| {
                inp.set_placeholder(LifecycleMsg::IdxColumnsPlaceholder.get(locale), window, cx);
            });
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open_mode(
        &mut self,
        mode: TableLifecycleMode,
        table_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.preview_revision = self.preview_revision.wrapping_add(1);
        self.mode = mode;
        self.table_name = table_name.clone();
        self.loaded_structure_version = None;
        self.open = true;
        self.preview_editor = None;
        self.preview_statements.clear();
        self.error_message = None;
        if mode == TableLifecycleMode::Rename {
            self.rename_input.update(cx, |inp, cx| {
                inp.set_value(format!("{table_name}_new"), window, cx);
            });
            self.load_target_structure_version(window, cx);
        } else if mode == TableLifecycleMode::Drop {
            self.load_target_structure_version(window, cx);
        } else if mode == TableLifecycleMode::Create {
            let db_type = self
                .app_state
                .read(cx)
                .connection_by_id(self.connection_id)
                .map(|c| c.db_type)
                .unwrap_or(DbType::Sqlite);
            self.draft =
                TableDesignDraft::new_empty(db_type, self.schema_name.clone(), "new_table".into());
            self.create_table_input.update(cx, |inp, cx| {
                inp.set_value("new_table", window, cx);
            });
            self.rebuild_create_inputs(window, cx);
        }
        self.sync_local_modal_guard(cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.preview_revision = self.preview_revision.wrapping_add(1);
        self.open = false;
        self.sync_local_modal_guard(cx);
        cx.emit(TableLifecycleEvent::Closed);
        cx.notify();
    }

    fn rebuild_create_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.col_inputs.clear();
        for col in &self.draft.columns {
            let id = col.id;
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::ColNamePlaceholder.get(locale))
                    .default_value(col.name.clone())
            });
            let type_name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::ColTypePlaceholder.get(locale))
                    .default_value(col.type_name.clone())
            });
            let default_value = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::ColDefaultPlaceholder.get(locale))
                    .default_value(col.default_value.clone().unwrap_or_default())
            });
            let comment = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::ColCommentPlaceholder.get(locale))
                    .default_value(col.comment_value.clone())
            });
            self.col_inputs.push(CreateColInputs {
                id,
                name,
                type_name,
                default_value,
                comment,
            });
        }
        self.idx_inputs.clear();
        for idx in &self.draft.indexes {
            let id = idx.id;
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::IdxNamePlaceholder.get(locale))
                    .default_value(idx.name.clone())
            });
            let columns_csv = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LifecycleMsg::IdxColumnsPlaceholder.get(locale))
                    .default_value(idx.columns.join(", "))
            });
            self.idx_inputs.push(CreateIdxInputs {
                id,
                name,
                columns_csv,
            });
        }
    }

    fn sync_create_inputs(&mut self, cx: &gpui_kit::App) {
        self.draft.table_name = self.create_table_input.read(cx).value().trim().to_string();
        let include_comments = supports_column_comments(self.draft.db_type);
        for inp in &self.col_inputs {
            if let Some(col) = self.draft.columns.iter_mut().find(|c| c.id == inp.id) {
                col.name = inp.name.read(cx).value().to_string();
                col.type_name = inp.type_name.read(cx).value().to_string();
                let def = inp.default_value.read(cx).value().to_string();
                col.default_value = if def.trim().is_empty() {
                    None
                } else {
                    Some(def)
                };
            }
            if include_comments {
                self.draft
                    .set_column_comment(inp.id, inp.comment.read(cx).value().to_string());
            }
        }
        for inp in &self.idx_inputs {
            if let Some(idx) = self.draft.indexes.iter_mut().find(|i| i.id == inp.id) {
                idx.name = inp.name.read(cx).value().to_string();
                idx.columns = inp
                    .columns_csv
                    .read(cx)
                    .value()
                    .split([',', '\u{FF0C}'])
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }

    fn build_action(
        &mut self,
        cx: &gpui_kit::App,
    ) -> Result<(TableLifecycleAction, String), String> {
        let locale = self.app_state.read(cx).locale();
        match self.mode {
            TableLifecycleMode::Create => {
                self.sync_create_inputs(cx);
                let req = self.draft.to_request(None);
                if req.table_name.is_empty() {
                    return Err(LifecycleMsg::ErrTableNameEmpty.get(locale).into());
                }
                if req.columns.is_empty() {
                    return Err(LifecycleMsg::ErrMinOneColumn.get(locale).into());
                }
                let name = req.table_name.clone();
                Ok((TableLifecycleAction::Create { design: req }, name))
            }
            TableLifecycleMode::Rename => {
                let new_name = self.rename_input.read(cx).value().trim().to_string();
                if new_name.is_empty() {
                    return Err(LifecycleMsg::ErrNewTableNameEmpty.get(locale).into());
                }
                Ok((
                    TableLifecycleAction::Rename {
                        schema_name: self.schema_name.clone(),
                        table_name: self.table_name.clone(),
                        new_table_name: new_name.clone(),
                    },
                    new_name,
                ))
            }
            TableLifecycleMode::Drop => Ok((
                TableLifecycleAction::Drop {
                    schema_name: self.schema_name.clone(),
                    table_name: self.table_name.clone(),
                },
                self.table_name.clone(),
            )),
        }
    }

    fn preview_ddl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (action, _) = match self.build_action(cx) {
            Ok(a) => a,
            Err(e) => {
                self.error_message = Some(e);
                cx.notify();
                return;
            }
        };
        self.preview_revision = self.preview_revision.wrapping_add(1);
        let rev = self.preview_revision;
        let req_mode = self.mode;
        self.busy = true;
        self.error_message = None;
        cx.notify();

        let client = self.client.clone();
        let conn_id = self.connection_id;
        let expected_version = self.loaded_structure_version.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .preview_table_lifecycle_checked(conn_id, action, expected_version)
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if !is_lifecycle_preview_current(this.preview_revision, rev, this.mode, req_mode) {
                    return;
                }
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.preview_statements = resp.statements.clone();
                        let sql = resp.statements.join(";\n") + ";";
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(this.connection_id)
                            .map(|c| c.db_type);
                        this.preview_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
                            .line_number(true)
                            .soft_wrap(true)
                            .default_value(sql)
                        }));
                    }
                    Err(err) => {
                        this.error_message = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (action, target_name) = match self.build_action(cx) {
            Ok(a) => a,
            Err(e) => {
                self.error_message = Some(e);
                cx.notify();
                return;
            }
        };
        let mode = self.mode;
        self.preview_revision = self.preview_revision.wrapping_add(1);
        self.busy = true;
        self.error_message = None;
        let guard_key = format!("table-lifecycle-exec:{}", self.instance_id);
        self.app_state.update(cx, |s, _| {
            s.set_global_running_guard(guard_key.clone(), true);
        });
        cx.notify();

        let locale = self.app_state.read(cx).locale();
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let app_state_guard = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let expected_version = self.loaded_structure_version.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            // Destructive Drop always requires typed table-name confirmation
            if mode == TableLifecycleMode::Drop {
                let confirmed = request_confirmation(
                    app_state.clone(),
                    ConfirmationPrompt::DangerAction {
                        title: format_drop_confirm_title(&target_name, locale),
                        description: format_drop_confirm_desc(&target_name, locale),
                        confirm_text: target_name.clone(),
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    app_state_guard.update(cx, |s, _| {
                        s.set_global_running_guard(guard_key, false);
                    });
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            }

            let action_label = match mode {
                TableLifecycleMode::Create => format_prod_create_action(&target_name, locale),
                TableLifecycleMode::Rename => format_prod_rename_action(&target_name, locale),
                TableLifecycleMode::Drop => format_prod_drop_action(&target_name, locale),
            };
            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                profile,
                action_label,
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
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };

            let res = client
                .metadata()
                .execute_table_lifecycle_checked(conn_id, action, prod_confirm, expected_version)
                .await;

            app_state_guard.update(cx, |s, _| {
                s.set_global_running_guard(guard_key, false);
            });
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(_) => {
                        this.open = false;
                        this.sync_local_modal_guard(cx);
                        let status_locale = this.app_state.read(cx).locale();
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format_completed_status(&target_name, status_locale),
                                    detail: None,
                                },
                                cx,
                            );
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: conn_id,
                                schema: schema.clone(),
                            });
                        });
                        cx.emit(TableLifecycleEvent::Completed {
                            mode,
                            table_name: target_name,
                        });
                    }
                    Err(err) => {
                        this.error_message = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for TableLifecyclePanel {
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
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let show_comments = supports_column_comments(self.draft.db_type);
        let is_busy = self.busy;

        let title = match self.mode {
            TableLifecycleMode::Create => LifecycleMsg::TitleCreate.get(locale).to_string(),
            TableLifecycleMode::Rename => format_rename_title(&self.table_name, locale),
            TableLifecycleMode::Drop => format_drop_title(&self.table_name, locale),
        };

        let is_create = self.mode == TableLifecycleMode::Create;
        let is_rename = self.mode == TableLifecycleMode::Rename;
        let is_drop = self.mode == TableLifecycleMode::Drop;

        let mode_tabs = (!self.table_name.is_empty()).then(|| {
            let w_create = cx.weak_entity();
            let w_rename = cx.weak_entity();
            let w_drop = cx.weak_entity();
            div().w(px(200.0)).flex_shrink_0().child(
                DropdownSelect::new("lc-mode-select")
                    .md()
                    .full_width()
                    .disabled(self.busy)
                    .locale(locale)
                    .item(
                        DropdownOption::new("lc-tab-create", LifecycleMsg::TabCreate.get(locale))
                            .icon(IconName::Plus)
                            .selected(is_create)
                            .on_select(move |window, cx| {
                                let _ = w_create.update(cx, |this, cx| {
                                    let name = this.table_name.clone();
                                    this.open_mode(TableLifecycleMode::Create, name, window, cx);
                                });
                            }),
                    )
                    .item(
                        DropdownOption::new("lc-tab-rename", LifecycleMsg::TabRename.get(locale))
                            .icon(IconName::Pencil)
                            .selected(is_rename)
                            .on_select(move |window, cx| {
                                let _ = w_rename.update(cx, |this, cx| {
                                    let name = this.table_name.clone();
                                    this.open_mode(TableLifecycleMode::Rename, name, window, cx);
                                });
                            }),
                    )
                    .item(
                        DropdownOption::new("lc-tab-drop", LifecycleMsg::TabDrop.get(locale))
                            .icon(IconName::Trash)
                            .selected(is_drop)
                            .tone(DropdownTone::Danger)
                            .on_select(move |window, cx| {
                                let _ = w_drop.update(cx, |this, cx| {
                                    let name = this.table_name.clone();
                                    this.open_mode(TableLifecycleMode::Drop, name, window, cx);
                                });
                            }),
                    ),
            )
        });

        let schema_display = self
            .schema_name
            .clone()
            .unwrap_or_else(|| CommonMsg::DefaultSchema.get(locale).into());

        let body_content = match self.mode {
            TableLifecycleMode::Create => {
                let col_head = table_head_strip(&tokens)
                    .px(px(SPACE_SM))
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .w(px(128.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(LifecycleMsg::ColHeaderName.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(116.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(LifecycleMsg::ColHeaderType.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(LifecycleMsg::ColHeaderPk.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(LifecycleMsg::ColHeaderNotNull.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(112.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(LifecycleMsg::ColHeaderDefault.get(locale)),
                    )
                    .when(show_comments, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(LifecycleMsg::ColHeaderComment.get(locale)),
                        )
                    })
                    .when(!show_comments, |d| d.child(div().flex_1().min_w_0()))
                    .child(div().w(px(28.0)).flex_shrink_0());

                let col_rows =
                    self.draft
                        .columns
                        .iter()
                        .zip(self.col_inputs.iter())
                        .map(|(col, inp)| {
                            let id = col.id;
                            let is_pk = col.primary_key;
                            let is_null = col.nullable;
                            let mut r = div()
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
                                        .w(px(128.0))
                                        .flex_shrink_0()
                                        .child(Input::new(&inp.name).small()),
                                )
                                .child(
                                    div()
                                        .w(px(116.0))
                                        .flex_shrink_0()
                                        .child(Input::new(&inp.type_name).small()),
                                )
                                .child(
                                    div().w(px(64.0)).flex_shrink_0().child(
                                        constraint_toggle_pill(
                                            ("lc-pk", id),
                                            Some(IconName::Key),
                                            "PK",
                                            is_pk,
                                            is_busy,
                                            tokens.warning,
                                            &tokens,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if this.busy {
                                                    return;
                                                }
                                                this.sync_create_inputs(cx);
                                                if let Some(c) = this
                                                    .draft
                                                    .columns
                                                    .iter_mut()
                                                    .find(|c| c.id == id)
                                                {
                                                    c.primary_key = !c.primary_key;
                                                    if c.primary_key {
                                                        c.nullable = false;
                                                    }
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                                )
                                .child(
                                    div().w(px(76.0)).flex_shrink_0().child(
                                        constraint_toggle_pill(
                                            ("lc-null", id),
                                            None,
                                            if is_null && !is_pk {
                                                LifecycleMsg::ToggleNullable.get(locale)
                                            } else {
                                                LifecycleMsg::ToggleNotNull.get(locale)
                                            },
                                            !is_null || is_pk,
                                            is_pk || is_busy,
                                            tokens.danger,
                                            &tokens,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if is_pk || this.busy {
                                                    return;
                                                }
                                                this.sync_create_inputs(cx);
                                                if let Some(c) = this
                                                    .draft
                                                    .columns
                                                    .iter_mut()
                                                    .find(|c| c.id == id)
                                                {
                                                    c.nullable = !c.nullable;
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                                )
                                .child(
                                    div()
                                        .w(px(112.0))
                                        .flex_shrink_0()
                                        .child(Input::new(&inp.default_value).small()),
                                );
                            if show_comments {
                                r = r.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&inp.comment).small()),
                                );
                            } else {
                                r = r.child(div().flex_1().min_w_0());
                            }
                            r.child(
                                div().w(px(28.0)).flex_shrink_0().child(
                                    zql_icon_button(("lc-del-col", id), IconName::Trash)
                                        .tooltip(LifecycleMsg::RemoveColumnTooltip.get(locale))
                                        .disabled(is_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.busy {
                                                return;
                                            }
                                            this.sync_create_inputs(cx);
                                            this.draft.drop_column(id);
                                            this.col_inputs.retain(|x| x.id != id);
                                            cx.notify();
                                        })),
                                ),
                            )
                        });

                let idx_rows =
                    self.draft
                        .indexes
                        .iter()
                        .zip(self.idx_inputs.iter())
                        .map(|(idx, inp)| {
                            let id = idx.id;
                            let is_u = idx.unique;
                            let w_norm = cx.weak_entity();
                            let w_uniq = cx.weak_entity();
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
                                        .w(px(164.0))
                                        .flex_shrink_0()
                                        .child(Input::new(&inp.name).small()),
                                )
                                .child(
                                    div().w(px(120.0)).flex_shrink_0().child(
                                        DropdownSelect::new(("lc-idx-type-select", id))
                                            .sm()
                                            .full_width()
                                            .disabled(is_busy)
                                            .locale(locale)
                                            .item(
                                                DropdownOption::new(
                                                    "lc-idx-norm",
                                                    LifecycleMsg::IdxNormal.get(locale),
                                                )
                                                .selected(!is_u)
                                                .on_select(move |_, cx| {
                                                    let _ = w_norm.update(cx, |this, cx| {
                                                        if this.busy {
                                                            return;
                                                        }
                                                        this.sync_create_inputs(cx);
                                                        if let Some(i) = this
                                                            .draft
                                                            .indexes
                                                            .iter_mut()
                                                            .find(|i| i.id == id)
                                                        {
                                                            i.unique = false;
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                            )
                                            .item(
                                                DropdownOption::new(
                                                    "lc-idx-uniq",
                                                    LifecycleMsg::IdxUnique.get(locale),
                                                )
                                                .selected(is_u)
                                                .tone(DropdownTone::Tinted(tokens.object_routine))
                                                .on_select(move |_, cx| {
                                                    let _ = w_uniq.update(cx, |this, cx| {
                                                        if this.busy {
                                                            return;
                                                        }
                                                        this.sync_create_inputs(cx);
                                                        if let Some(i) = this
                                                            .draft
                                                            .indexes
                                                            .iter_mut()
                                                            .find(|i| i.id == id)
                                                        {
                                                            i.unique = true;
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                            ),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&inp.columns_csv).small()),
                                )
                                .child(
                                    zql_icon_button(("lc-del-idx", id), IconName::Trash)
                                        .tooltip(LifecycleMsg::RemoveIndexTooltip.get(locale))
                                        .disabled(is_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.busy {
                                                return;
                                            }
                                            this.sync_create_inputs(cx);
                                            this.draft.drop_index(id);
                                            this.idx_inputs.retain(|x| x.id != id);
                                            cx.notify();
                                        })),
                                )
                        });

                let idx_empty = self.draft.indexes.is_empty().then(|| {
                    div()
                        .py(px(SPACE_SM))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(LifecycleMsg::IdxEmptyHint.get(locale))
                });

                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        form_row()
                            .child(labeled_field(
                                LifecycleMsg::LabelNewTableName.get(locale),
                                Input::new(&self.create_table_input).into_any_element(),
                                None,
                                &tokens,
                            ))
                            .child(labeled_field(
                                LifecycleMsg::LabelTargetSchema.get(locale),
                                readonly_field_box(schema_display, &tokens).into_any_element(),
                                None,
                                &tokens,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(group_header(
                                format_columns_heading(self.draft.columns.len(), locale),
                                None,
                                Some(
                                    zql_tool_button(
                                        "lc-add-col",
                                        IconName::Plus,
                                        Some(LifecycleMsg::BtnAddColumn.get(locale).into()),
                                    )
                                    .disabled(is_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.busy {
                                            return;
                                        }
                                        this.sync_create_inputs(cx);
                                        this.draft.add_column();
                                        this.rebuild_create_inputs(window, cx);
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .child(
                                div()
                                    .id("lc-cols-xscroll")
                                    .w_full()
                                    .min_w_0()
                                    .overflow_x_scrollbar()
                                    .child(
                                        div()
                                            .min_w(px(if show_comments { 720.0 } else { 580.0 }))
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .child(col_head)
                                            .children(col_rows),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(group_header(
                                format_indexes_heading(self.draft.indexes.len(), locale),
                                None,
                                Some(
                                    zql_tool_button(
                                        "lc-add-idx",
                                        IconName::Plus,
                                        Some(LifecycleMsg::BtnAddIndex.get(locale).into()),
                                    )
                                    .disabled(is_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.busy {
                                            return;
                                        }
                                        this.sync_create_inputs(cx);
                                        this.draft.add_index();
                                        this.rebuild_create_inputs(window, cx);
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .children(idx_empty)
                            .children(idx_rows),
                    )
                    .into_any_element()
            }
            TableLifecycleMode::Rename => div()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(
                    form_row()
                        .child(labeled_field(
                            LifecycleMsg::LabelCurrentTableName.get(locale),
                            readonly_field_box(self.table_name.clone(), &tokens).into_any_element(),
                            None,
                            &tokens,
                        ))
                        .child(labeled_field(
                            LifecycleMsg::LabelRenamedTableName.get(locale),
                            Input::new(&self.rename_input).into_any_element(),
                            None,
                            &tokens,
                        )),
                )
                .into_any_element(),
            TableLifecycleMode::Drop => div()
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(
                    form_row()
                        .child(labeled_field(
                            LifecycleMsg::LabelTargetSchema.get(locale),
                            readonly_field_box(schema_display, &tokens).into_any_element(),
                            None,
                            &tokens,
                        ))
                        .child(labeled_field(
                            LifecycleMsg::LabelDropTableName.get(locale),
                            readonly_field_box(self.table_name.clone(), &tokens).into_any_element(),
                            None,
                            &tokens,
                        )),
                )
                .child(
                    callout_box(tokens.danger)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(ICON_MD))
                                        .flex_shrink_0()
                                        .text_color(ThemeTokens::color(tokens.danger)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.danger))
                                        .child(format_danger_drop_heading(
                                            &self.table_name,
                                            locale,
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(LifecycleMsg::DangerDropDescription.get(locale)),
                        ),
                )
                .into_any_element(),
        };

        let dismissible = !self.busy && self.app_state.read(cx).pending_confirmation.is_none();
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(mode_tabs, |d, tabs| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_MD))
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(LifecycleMsg::LabelMode.get(locale)),
                        )
                        .child(tabs),
                )
            })
            .child(
                div()
                    .id("lc-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XL))
                            .child(body_content)
                            .when_some(self.error_message.clone(), |d, err| {
                                d.child(inline_feedback_banner(false, err, &tokens))
                            })
                            .when_some(self.preview_editor.clone(), |d, ed| {
                                let diff_kind = if self.mode == TableLifecycleMode::Drop {
                                    DiffLineKind::Remove
                                } else {
                                    DiffLineKind::Add
                                };
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(format_ddl_preview_heading(
                                                    self.preview_statements.len(),
                                                    locale,
                                                )),
                                        )
                                        .when(!self.preview_statements.is_empty(), |d2| {
                                            d2.child(
                                                div()
                                                    .rounded(ThemeTokens::radius_md())
                                                    .border_1()
                                                    .border_color(ThemeTokens::color(
                                                        tokens.border_subtle,
                                                    ))
                                                    .overflow_hidden()
                                                    .flex()
                                                    .flex_col()
                                                    .children(self.preview_statements.iter().map(
                                                        |s| {
                                                            diff_line_row(
                                                                diff_kind,
                                                                format!("{s};"),
                                                                &tokens,
                                                            )
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            div()
                                                .h(px(160.0))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(ThemeTokens::color(tokens.surface))
                                                .border_1()
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
                                                .overflow_hidden()
                                                .child(
                                                    Editor::new(&ed)
                                                        .h_full()
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .readonly(true),
                                                ),
                                        ),
                                )
                            }),
                    ),
            );

        let footer_left = Button::new("lc-preview-btn")
            .secondary()
            .icon(IconName::Eye)
            .label(LifecycleMsg::BtnPreviewDdl.get(locale))
            .loading(self.busy)
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.preview_ddl(window, cx);
            }))
            .into_any_element();

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("lc-cancel-btn")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                Button::new("lc-exec-btn")
                    .when(self.mode == TableLifecycleMode::Drop, |b| b.danger())
                    .when(self.mode != TableLifecycleMode::Drop, |b| b.primary())
                    .icon(if self.mode == TableLifecycleMode::Drop {
                        IconName::Trash
                    } else {
                        IconName::Check
                    })
                    .label(match self.mode {
                        TableLifecycleMode::Create => LifecycleMsg::BtnExecCreate.get(locale),
                        TableLifecycleMode::Rename => LifecycleMsg::BtnExecRename.get(locale),
                        TableLifecycleMode::Drop => LifecycleMsg::BtnExecDrop.get(locale),
                    })
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.execute(window, cx);
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        DrawerShell::new("table-lifecycle", IconName::Table, title)
            .locale(locale)
            .width(DRAWER_BROWSE_WIDTH)
            .focus_handle(self.focus_handle.clone())
            .dismissible(dismissible)
            .body(body)
            .footer(Some(footer_left), Some(footer_right))
            .on_close(Rc::new(move |_, cx| {
                let _ = weak_close.update(cx, |this, cx| {
                    if !this.busy && this.app_state.read(cx).pending_confirmation.is_none() {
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
    fn p2_10_lifecycle_preview_guard_requires_matching_revision_and_mode() {
        assert!(is_lifecycle_preview_current(
            1,
            1,
            TableLifecycleMode::Create,
            TableLifecycleMode::Create
        ));
        assert!(!is_lifecycle_preview_current(
            2,
            1,
            TableLifecycleMode::Create,
            TableLifecycleMode::Create
        ));
        assert!(!is_lifecycle_preview_current(
            1,
            1,
            TableLifecycleMode::Drop,
            TableLifecycleMode::Create
        ));
    }
}
