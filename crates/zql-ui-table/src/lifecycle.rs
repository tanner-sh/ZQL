use crate::{
    runtime::{ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak},
    style::{
        DiffLineKind, action_bar, callout_box, constraint_toggle_pill, diff_line_row, form_row,
        group_header, labeled_field, modal_header, readonly_field_box, segmented_sm_tinted_item,
        table_head_strip,
    },
    table_designer::{TableDesignDraft, supports_column_comments},
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{DbType, StatusKind, WorkspaceStatus};
use zql_engine::{EngineHub, TableLifecycleAction};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DRAWER_BROWSE_WIDTH, FONT_MD, FONT_SM, ICON_MD,
    OVERLAY_WORKSPACE_PRIORITY, ROW_LIST, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
    ThemeTokens, WorkbenchEvent, animate_drawer_panel, inline_feedback_banner,
    segmented_text_item, segmented_trough, shortcuts::CloseModal, window_overlay,
};
use std::sync::Arc;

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
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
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
    preview_editor: Option<Entity<EditorState>>,
    preview_statements: Vec<String>,
    busy: bool,
    error_message: Option<String>,
    _app_state_sub: Subscription,
}

pub type TableLifecycleView = TableLifecyclePanel;

impl EventEmitter<TableLifecycleEvent> for TableLifecyclePanel {}

impl TableLifecyclePanel {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        engine: Arc<EngineHub>,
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

        let create_table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入新表名称...")
                .default_value(initial_new_name.clone())
        });
        let rename_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入重命名后的表名...")
                .default_value(initial_new_name.clone())
        });
        let draft = TableDesignDraft::new_empty(db_type, schema_name.clone(), initial_new_name);
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut panel = Self {
            engine,
            app_state,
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
            preview_editor: None,
            preview_statements: Vec::new(),
            busy: false,
            error_message: None,
            _app_state_sub,
        };
        panel.rebuild_create_inputs(window, cx);
        panel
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
        self.mode = mode;
        self.table_name = table_name.clone();
        self.open = true;
        self.preview_editor = None;
        self.preview_statements.clear();
        self.error_message = None;
        if mode == TableLifecycleMode::Rename {
            self.rename_input.update(cx, |inp, cx| {
                inp.set_value(format!("{table_name}_new"), window, cx);
            });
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
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.emit(TableLifecycleEvent::Closed);
        cx.notify();
    }

    fn rebuild_create_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.col_inputs.clear();
        for col in &self.draft.columns {
            let id = col.id;
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名")
                    .default_value(col.name.clone())
            });
            let type_name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("数据类型")
                    .default_value(col.type_name.clone())
            });
            let default_value = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("默认值")
                    .default_value(col.default_value.clone().unwrap_or_default())
            });
            let comment = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("注释")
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
                    .placeholder("索引名")
                    .default_value(idx.name.clone())
            });
            let columns_csv = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("列名（逗号分隔）")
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
                col.default_value = if def.trim().is_empty() { None } else { Some(def) };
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
                    .split([',', '，'])
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }

    fn build_action(&mut self, cx: &gpui_kit::App) -> Result<(TableLifecycleAction, String), String> {
        match self.mode {
            TableLifecycleMode::Create => {
                self.sync_create_inputs(cx);
                let req = self.draft.to_request(None);
                if req.table_name.is_empty() {
                    return Err("表名不能为空。".into());
                }
                if req.columns.is_empty() {
                    return Err("至少需要定义一个列。".into());
                }
                let name = req.table_name.clone();
                Ok((TableLifecycleAction::Create { design: req }, name))
            }
            TableLifecycleMode::Rename => {
                let new_name = self.rename_input.read(cx).value().trim().to_string();
                if new_name.is_empty() {
                    return Err("新表名不能为空。".into());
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
        let (action, _) = match self.build_action(cx) {
            Ok(a) => a,
            Err(e) => {
                self.error_message = Some(e);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error_message = None;
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { engine.design.preview_lifecycle(conn_id, &action).await })
                    .await;
            update_weak(&weak, cx, |this, window, cx| {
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
        let (action, target_name) = match self.build_action(cx) {
            Ok(a) => a,
            Err(e) => {
                self.error_message = Some(e);
                cx.notify();
                return;
            }
        };
        let mode = self.mode;
        self.busy = true;
        self.error_message = None;
        cx.notify();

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
            // Destructive Drop always requires typed table-name confirmation
            if mode == TableLifecycleMode::Drop {
                let confirmed = request_confirmation(
                    app_state.clone(),
                    ConfirmationPrompt::DangerAction {
                        title: format!("确认删除表 {target_name}"),
                        description: format!(
                            "删除表 {target_name} 将永久清除表结构及全部数据，无法恢复。"
                        ),
                        confirm_text: target_name.clone(),
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            }

            let action_label = match mode {
                TableLifecycleMode::Create => format!("新建表 ({target_name})"),
                TableLifecycleMode::Rename => format!("重命名表 → {target_name}"),
                TableLifecycleMode::Drop => format!("删除表 ({target_name})"),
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
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };

            let res = run_on_tokio(async move {
                engine
                    .design
                    .execute_lifecycle(conn_id, &action, prod_confirm.as_deref(), "desktop")
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(_) => {
                        this.open = false;
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format!("表生命周期操作已完成：{target_name}"),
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
        let tokens = self.app_state.read(cx).tokens();
        let show_comments = supports_column_comments(self.draft.db_type);

        let title = match self.mode {
            TableLifecycleMode::Create => "新建表（可视化建表）".to_string(),
            TableLifecycleMode::Rename => format!("重命名表 — {}", self.table_name),
            TableLifecycleMode::Drop => format!("删除表 — {}", self.table_name),
        };

        let is_create = self.mode == TableLifecycleMode::Create;
        let is_rename = self.mode == TableLifecycleMode::Rename;
        let is_drop = self.mode == TableLifecycleMode::Drop;

        let mode_tabs = (!self.table_name.is_empty()).then(|| {
            segmented_trough(&tokens)
                .child(
                    segmented_text_item("lc-tab-create", "新建表", is_create, false, &tokens)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                let name = this.table_name.clone();
                                this.open_mode(TableLifecycleMode::Create, name, window, cx);
                            }),
                        ),
                )
                .child(
                    segmented_text_item("lc-tab-rename", "重命名", is_rename, false, &tokens)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                let name = this.table_name.clone();
                                this.open_mode(TableLifecycleMode::Rename, name, window, cx);
                            }),
                        ),
                )
                .child(
                    segmented_text_item("lc-tab-drop", "删除表", is_drop, true, &tokens)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                let name = this.table_name.clone();
                                this.open_mode(TableLifecycleMode::Drop, name, window, cx);
                            }),
                        ),
                )
        });

        let schema_display = self
            .schema_name
            .clone()
            .unwrap_or_else(|| "默认 Schema".into());

        let body_content = match self.mode {
            TableLifecycleMode::Create => {
                let col_head = table_head_strip(&tokens)
                    .px(px(SPACE_SM))
                    .gap(px(SPACE_SM))
                    .child(div().w(px(136.0)).flex_shrink_0().child("列名"))
                    .child(div().w(px(124.0)).flex_shrink_0().child("数据类型"))
                    .child(div().w(px(54.0)).flex_shrink_0().child("主键"))
                    .child(div().w(px(64.0)).flex_shrink_0().child("非空"))
                    .child(div().w(px(96.0)).flex_shrink_0().child("默认值"))
                    .when(show_comments, |d| {
                        d.child(div().flex_1().min_w_0().child("注释"))
                    })
                    .when(!show_comments, |d| d.child(div().flex_1().min_w_0()))
                    .child(div().w(px(28.0)).flex_shrink_0());

                let col_rows = self
                    .draft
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
                                    .w(px(136.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&inp.name).small()),
                            )
                            .child(
                                div()
                                    .w(px(124.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&inp.type_name).small()),
                            )
                            .child(
                                div().w(px(54.0)).flex_shrink_0().child(
                                    constraint_toggle_pill(
                                        ("lc-pk", id),
                                        Some(IconName::Key),
                                        "PK",
                                        is_pk,
                                        false,
                                        tokens.warning,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.sync_create_inputs(cx);
                                            if let Some(c) =
                                                this.draft.columns.iter_mut().find(|c| c.id == id)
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
                                div().w(px(64.0)).flex_shrink_0().child(
                                    constraint_toggle_pill(
                                        ("lc-null", id),
                                        None,
                                        if is_null && !is_pk { "可空" } else { "NN 非空" },
                                        !is_null || is_pk,
                                        is_pk,
                                        tokens.danger,
                                        &tokens,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if is_pk {
                                                return;
                                            }
                                            this.sync_create_inputs(cx);
                                            if let Some(c) =
                                                this.draft.columns.iter_mut().find(|c| c.id == id)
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
                                    .w(px(96.0))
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
                                Button::new(("lc-del-col", id))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Trash)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.sync_create_inputs(cx);
                                        this.draft.drop_column(id);
                                        this.col_inputs.retain(|x| x.id != id);
                                        cx.notify();
                                    })),
                            ),
                        )
                    });

                let idx_rows = self
                    .draft
                    .indexes
                    .iter()
                    .zip(self.idx_inputs.iter())
                    .map(|(idx, inp)| {
                        let id = idx.id;
                        let is_u = idx.unique;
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
                                segmented_trough(&tokens)
                                    .child(
                                        segmented_sm_tinted_item(
                                            ("lc-idx-norm", id),
                                            "普通",
                                            !is_u,
                                            None,
                                            &tokens,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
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
                                            }),
                                        ),
                                    )
                                    .child(
                                        segmented_sm_tinted_item(
                                            ("lc-idx-uniq", id),
                                            "UQ 唯一",
                                            is_u,
                                            Some(tokens.object_routine),
                                            &tokens,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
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
                                Button::new(("lc-del-idx", id))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Trash)
                                    .on_click(cx.listener(move |this, _, _, cx| {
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
                        .child("尚未添加二级索引，可点击右上角「添加索引」按需创建。")
                });

                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        form_row()
                            .child(labeled_field(
                                "新表名称 *",
                                Input::new(&self.create_table_input).into_any_element(),
                                None,
                                &tokens,
                            ))
                            .child(labeled_field(
                                "目标 Schema",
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
                                format!("列定义 ({})", self.draft.columns.len()),
                                None,
                                Some(
                                    Button::new("lc-add-col")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label("添加列")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.sync_create_inputs(cx);
                                            this.draft.add_column();
                                            this.rebuild_create_inputs(window, cx);
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .child(col_head)
                            .children(col_rows),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(group_header(
                                format!("索引定义 ({})", self.draft.indexes.len()),
                                None,
                                Some(
                                    Button::new("lc-add-idx")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label("添加索引")
                                        .on_click(cx.listener(|this, _, window, cx| {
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
                            "当前表名",
                            readonly_field_box(self.table_name.clone(), &tokens).into_any_element(),
                            None,
                            &tokens,
                        ))
                        .child(labeled_field(
                            "重命名后的新表名 *",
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
                            "目标 Schema",
                            readonly_field_box(schema_display, &tokens).into_any_element(),
                            None,
                            &tokens,
                        ))
                        .child(labeled_field(
                            "待删除表名",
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
                                        .child(format!(
                                            "危险操作：永久删除表 {}",
                                            self.table_name
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child("删除后将永久清除该表结构与全部数据且不可撤销。建议先点击下方「预览 DDL」核对 DROP TABLE 语句，执行前须完整输入表名二次确认。"),
                        ),
                )
                .into_any_element(),
        };

        let backdrop = div()
            .id("table-lifecycle-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.app_state.read(cx).pending_confirmation.is_some() {
                    cx.propagate();
                } else {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && this.app_state.read(cx).pending_confirmation.is_none()
                {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(animate_drawer_panel(
                "table-lifecycle-anim",
                div()
                    .id("table-lifecycle-drawer")
                    .w(px(DRAWER_BROWSE_WIDTH))
                    .h_full()
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_l_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(modal_header(
                        IconName::Table,
                        title,
                        Button::new("lc-close-x")
                            .ghost()
                            .small()
                            .icon(ComponentIconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .into_any_element(),
                        &tokens,
                    ))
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
                                                        .child(format!(
                                                            "DDL 预览（{} 条语句）",
                                                            self.preview_statements.len()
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
                                                            .children(
                                                                self.preview_statements.iter().map(
                                                                    |s| {
                                                                        diff_line_row(
                                                                            diff_kind,
                                                                            format!("{s};"),
                                                                            &tokens,
                                                                        )
                                                                    },
                                                                ),
                                                            ),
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
                    )
                    .child(
                        action_bar(&tokens)
                            .child(
                                Button::new("lc-preview-btn")
                                    .outline()
                                    .icon(IconName::Eye)
                                    .label("预览 DDL")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.preview_ddl(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Button::new("lc-cancel-btn")
                                            .ghost()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    )
                                    .child(
                                        Button::new("lc-exec-btn")
                                            .when(self.mode == TableLifecycleMode::Drop, |b| {
                                                b.danger()
                                            })
                                            .when(self.mode != TableLifecycleMode::Drop, |b| {
                                                b.primary()
                                            })
                                            .icon(if self.mode == TableLifecycleMode::Drop {
                                                IconName::Trash
                                            } else {
                                                IconName::Check
                                            })
                                            .label(match self.mode {
                                                TableLifecycleMode::Create => "执行建表",
                                                TableLifecycleMode::Rename => "执行重命名",
                                                TableLifecycleMode::Drop => "确认删除表",
                                            })
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.execute(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            ));

        window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop).into_any_element()
    }
}

trait LifecycleWhenExt: Sized {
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

impl LifecycleWhenExt for gpui_kit::Div {}
impl LifecycleWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}
impl LifecycleWhenExt for Button {}
