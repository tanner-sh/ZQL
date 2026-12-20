use crate::{
    primitives::{PanelEmpty, kbd_chip},
    shortcuts::CloseModal,
    state::{AppState, CatalogObjectItem, DocumentTab, DocumentTabId, WorkbenchEvent},
    theme::{FONT_SM, FONT_XS, MODAL_FORM_WIDTH, ThemeTokens},
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    assets::IconName,
    prelude::FluentBuilder as _,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::command_palette::{
    PaletteCommand, ScoredCommand, filter_commands, group_commands, move_command_selection,
};
use zql_core::ManagementSection;
use zql_store::ObjectRef;

/// Build the default workbench command catalog for `CommandPaletteModal`.
pub fn default_workbench_commands(has_connection: bool) -> Vec<PaletteCommand> {
    let need_conn = (!has_connection).then(|| "请先选择数据库连接".to_string());
    vec![
        PaletteCommand {
            id: "sql.new_tab".into(),
            title: "新建 SQL 查询标签页".into(),
            section: "SQL 工作区".into(),
            keywords: Some("new query sql tab".into()),
            hint: Some("Alt+N".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.execute".into(),
            title: "执行当前 SQL".into(),
            section: "SQL 工作区".into(),
            keywords: Some("run execute query".into()),
            hint: Some("⌘↵".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.format".into(),
            title: "格式化 SQL".into(),
            section: "SQL 工作区".into(),
            keywords: Some("format beautify sql".into()),
            hint: Some("⌘⇧F".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "view.object_search".into(),
            title: "快速跳转数据库对象".into(),
            section: "导航".into(),
            keywords: Some("search table view object".into()),
            hint: Some("⌘P".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "view.toggle_explorer".into(),
            title: "切换资源浏览器".into(),
            section: "导航".into(),
            keywords: Some("sidebar explorer tree".into()),
            hint: Some("⌘B".into()),
            disabled_reason: None,
        },
        PaletteCommand {
            id: "view.toggle_theme".into(),
            title: "切换浅色 / 深色主题".into(),
            section: "外观".into(),
            keywords: Some("theme light dark".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.connections".into(),
            title: "管理数据库连接".into(),
            section: "管理中心".into(),
            keywords: Some("connections ssh pool".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.backups".into(),
            title: "备份与恢复中心".into(),
            section: "管理中心".into(),
            keywords: Some("backup restore dump".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.migration".into(),
            title: "异构数据库迁移".into(),
            section: "管理中心".into(),
            keywords: Some("migration zqlpkg transfer".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.sessions".into(),
            title: "活跃会话与锁链分析".into(),
            section: "管理中心".into(),
            keywords: Some("sessions locks deadlock".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.mcp".into(),
            title: "MCP 服务与 Agent 权限".into(),
            section: "管理中心".into(),
            keywords: Some("mcp ai agent token".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.audit".into(),
            title: "审计日志与哈希链校验".into(),
            section: "管理中心".into(),
            keywords: Some("audit log chain verify".into()),
            hint: None,
            disabled_reason: None,
        },
    ]
}

/// Command Palette (`Ctrl/Cmd+K`) backed by `zql_core::command_palette` scoring & grouping.
pub struct CommandPaletteModal {
    app_state: Entity<AppState>,
    query_input: Entity<InputState>,
    selected_idx: Option<usize>,
    was_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl CommandPaletteModal {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入命令名称或关键词..."));
        let input_sub = cx.subscribe_in(&query_input, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Change => {
                    this.selected_idx = Some(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.execute_selected(window, cx);
                }
                _ => {}
            }
        });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            query_input,
            selected_idx: Some(0),
            was_open: false,
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn filtered(&self, cx: &Context<Self>) -> Vec<ScoredCommand> {
        let state = self.app_state.read(cx);
        let cmds = default_workbench_commands(state.active_connection_id.is_some());
        let q = self.query_input.read(cx).value();
        filter_commands(&cmds, q.as_ref(), &state.recent_commands)
    }

    fn execute_selected(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.app_state.read(cx).command_palette_open {
            return;
        }
        let items = self.filtered(cx);
        let idx = self.selected_idx.unwrap_or(0);
        if let Some(sc) = items.get(idx)
            && sc.command.disabled_reason.is_none()
        {
            self.run_command(&sc.command.id, cx);
        }
    }

    fn run_command(&mut self, cmd_id: &str, cx: &mut Context<Self>) {
        let id = cmd_id.to_string();
        self.app_state.update(cx, |s, cx| {
            s.command_palette_open = false;
            s.record_recent_command(id.clone(), cx);
            match id.as_str() {
                "sql.new_tab" => {
                    if let Some(cid) = s.active_connection_id {
                        s.open_new_sql_tab(cid, None, None, None, cx);
                    }
                }
                "view.object_search" => s.open_object_search(cx),
                "view.toggle_explorer" => s.toggle_explorer(cx),
                "view.toggle_theme" => s.toggle_theme(cx),
                "mgmt.connections" => s.open_management(ManagementSection::Connections, cx),
                "mgmt.backups" => s.open_management(ManagementSection::Backups, cx),
                "mgmt.migration" => s.open_management(ManagementSection::DatabaseMigration, cx),
                "mgmt.sessions" => s.open_management(ManagementSection::Sessions, cx),
                "mgmt.mcp" => s.open_management(ManagementSection::Mcp, cx),
                "mgmt.audit" => s.open_management(ManagementSection::Audit, cx),
                _ => cx.emit(WorkbenchEvent::ExecuteCommand(id)),
            }
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| {
            s.command_palette_open = false;
            cx.notify();
        });
    }
}

impl Render for CommandPaletteModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens, recent_ids) = {
            let state = self.app_state.read(cx);
            (
                state.command_palette_open,
                state.tokens(),
                state.recent_commands.clone(),
            )
        };
        if !open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            self.selected_idx = Some(0);
            self.query_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        }

        let scored = self.filtered(cx);
        let groups = group_commands(&scored);
        let selected_id = self
            .selected_idx
            .and_then(|ix| scored.get(ix))
            .map(|s| s.command.id.clone());

        let list_view = if scored.is_empty() {
            PanelEmpty::render(IconName::Search, "未找到匹配命令", None, &tokens).into_any_element()
        } else {
            let mut body = div().flex().flex_col().gap(px(2.0)).py(px(4.0));
            for grp in groups {
                body = body.child(
                    div()
                        .px(px(12.0))
                        .pt(px(6.0))
                        .pb(px(2.0))
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(grp.section),
                );
                for sc in grp.commands {
                    let cmd = sc.command;
                    let disabled = cmd.disabled_reason.is_some();
                    let is_sel = selected_id.as_deref() == Some(cmd.id.as_str());
                    let is_recent = recent_ids.iter().any(|r| r == &cmd.id);
                    let cid = cmd.id.clone();
                    let hover_bg = ThemeTokens::color(tokens.surface_hover);

                    let mut row = div()
                        .id(SharedString::from(format!("palette-cmd-{}", cmd.id)))
                        .relative()
                        .h(px(30.0))
                        .px(px(12.0))
                        .bg(if is_sel && !disabled {
                            ThemeTokens::color(tokens.surface_active)
                        } else {
                            ThemeTokens::color_alpha(0x000000, 0.0)
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .when(!disabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.run_command(&cid, cx);
                                    }),
                                )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(if disabled {
                                            tokens.text_muted
                                        } else {
                                            tokens.text
                                        }))
                                        .child(cmd.title),
                                )
                                .children(is_recent.then(|| {
                                    div()
                                        .px(px(4.0))
                                        .py(px(1.0))
                                        .rounded(ThemeTokens::radius_xs())
                                        .bg(ThemeTokens::color(tokens.surface_subtle))
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child("最近")
                                })),
                        );

                    if is_sel && !disabled {
                        row = row.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(3.0))
                                .bottom(px(3.0))
                                .w(px(2.0))
                                .bg(ThemeTokens::color(tokens.primary)),
                        );
                    }

                    if let Some(reason) = cmd.disabled_reason {
                        row = row.child(
                            div()
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.warning))
                                .child(reason),
                        );
                    } else if let Some(hint) = cmd.hint {
                        row = row.child(kbd_chip(hint, &tokens));
                    }
                    body = body.child(row);
                }
            }
            div()
                .id("cmd-palette-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(body)
                .into_any_element()
        };

        div()
            .id("cmd-palette-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .bg(ThemeTokens::color_alpha(0x000000, 0.36))
            .flex()
            .justify_center()
            .pt(px(64.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close(cx);
                    }
                    "down" => {
                        let items = this.filtered(cx);
                        this.selected_idx = move_command_selection(this.selected_idx, 1, &items);
                        cx.notify();
                    }
                    "up" => {
                        let items = this.filtered(cx);
                        this.selected_idx = move_command_selection(this.selected_idx, -1, &items);
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("cmd-palette-card")
                    .w(px(MODAL_FORM_WIDTH.min(580.0)))
                    .h(px(430.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.query_input)
                                        .small()
                                        .prefix(
                                            Icon::new(IconName::Search)
                                                .size(px(13.0))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_muted,
                                                )),
                                        )
                                        .cleanable(true),
                                ),
                            )
                            .child(kbd_chip("ESC", &tokens)),
                    )
                    .child(list_view),
            )
            .into_any_element()
    }
}

/// Object Search Palette (`Ctrl/Cmd+P`) for instant cross-type DB object jumping (Data / Structure / Source).
pub struct ObjectSearchModal {
    app_state: Entity<AppState>,
    query_input: Entity<InputState>,
    selected_idx: usize,
    was_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl ObjectSearchModal {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("快速跳转表、视图、存储过程、函数...")
        });
        let input_sub = cx.subscribe_in(&query_input, window, |this, _, ev: &InputEvent, _, cx| {
            match ev {
                InputEvent::Change => {
                    this.selected_idx = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.open_selected(false, cx);
                }
                _ => {}
            }
        });
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            query_input,
            selected_idx: 0,
            was_open: false,
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn matches(&self, cx: &Context<Self>) -> Vec<CatalogObjectItem> {
        let q = self.query_input.read(cx).value().trim().to_lowercase();
        let state = self.app_state.read(cx);
        let Some(cat) = state.active_catalog() else {
            return Vec::new();
        };
        let mut items: Vec<CatalogObjectItem> = cat
            .all_items()
            .into_iter()
            .filter(|item| {
                q.is_empty()
                    || item.name.to_lowercase().contains(&q)
                    || item.object_type.to_lowercase().contains(&q)
                    || item
                        .comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(&q))
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            let a_pre = !q.is_empty() && a.name.to_lowercase().starts_with(&q);
            let b_pre = !q.is_empty() && b.name.to_lowercase().starts_with(&q);
            b_pre
                .cmp(&a_pre)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        items.truncate(80);
        items
    }

    fn open_item(&mut self, item: &CatalogObjectItem, structure_only: bool, cx: &mut Context<Self>) {
        let obj_ref = ObjectRef {
            connection_id: item.connection_id,
            schema_name: item.schema.clone(),
            object_name: item.name.clone(),
            object_type: item.object_type.clone(),
        };
        let tab = if let Some(kind) = item.kind {
            DocumentTab {
                id: DocumentTabId::SchemaObject {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    kind,
                    name: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        } else if structure_only {
            DocumentTab {
                id: DocumentTabId::ObjectDetail {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    name: item.name.clone(),
                    object_type: item.object_type.clone(),
                },
                title: format!("{} · 结构", item.name),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        } else {
            DocumentTab {
                id: DocumentTabId::TableData {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    table: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        };
        self.app_state.update(cx, |s, cx| {
            s.object_search_open = false;
            s.record_recent_object(obj_ref, cx);
            s.open_or_activate_tab(tab, cx);
        });
    }

    fn open_selected(&mut self, structure_only: bool, cx: &mut Context<Self>) {
        if !self.app_state.read(cx).object_search_open {
            return;
        }
        let items = self.matches(cx);
        if let Some(item) = items.get(self.selected_idx) {
            self.open_item(item, structure_only, cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| {
            s.object_search_open = false;
            cx.notify();
        });
    }
}

impl Render for ObjectSearchModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens) = {
            let state = self.app_state.read(cx);
            (state.object_search_open, state.tokens())
        };
        if !open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            self.selected_idx = 0;
            self.query_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        }

        let items = self.matches(cx);
        if self.selected_idx >= items.len() {
            self.selected_idx = 0;
        }

        let list_body = if items.is_empty() {
            PanelEmpty::render(IconName::Search, "未找到匹配对象", None, &tokens).into_any_element()
        } else {
            div()
                .id("obj-search-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .py(px(4.0))
                        .children(items.iter().enumerate().map(|(ix, item)| {
                            let is_sel = ix == self.selected_idx;
                            let it_open = item.clone();
                            let it_struct = item.clone();
                            let hover_bg = ThemeTokens::color(tokens.surface_hover);

                            let mut row = div()
                                .id(("obj-search-row", ix))
                                .relative()
                                .h(px(30.0))
                                .px(px(12.0))
                                .bg(if is_sel {
                                    ThemeTokens::color(tokens.surface_active)
                                } else {
                                    ThemeTokens::color_alpha(0x000000, 0.0)
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.open_item(&it_open, false, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .px(px(4.5))
                                                .py(px(1.0))
                                                .rounded(ThemeTokens::radius_xs())
                                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                                .border_1()
                                                .border_color(ThemeTokens::color(tokens.border))
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(item.object_type.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .truncate()
                                                .child(item.name.clone()),
                                        )
                                        .children(item.comment.clone().map(|c| {
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_muted,
                                                ))
                                                .truncate()
                                                .child(c)
                                        })),
                                )
                                .child(
                                    Button::new(("obj-search-struct", ix))
                                        .ghost()
                                        .xsmall()
                                        .label(if item.kind.is_some() { "源码" } else { "结构" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_item(&it_struct, true, cx);
                                        })),
                                );
                            if is_sel {
                                row = row.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(3.0))
                                        .bottom(px(3.0))
                                        .w(px(2.0))
                                        .bg(ThemeTokens::color(tokens.primary)),
                                );
                            }
                            row
                        })),
                )
                .into_any_element()
        };

        div()
            .id("obj-search-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .bg(ThemeTokens::color_alpha(0x000000, 0.36))
            .flex()
            .justify_center()
            .pt(px(64.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let len = this.matches(cx).len();
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close(cx);
                    }
                    "down" if len > 0 => {
                        this.selected_idx = (this.selected_idx + 1) % len;
                        cx.notify();
                    }
                    "up" if len > 0 => {
                        this.selected_idx = if this.selected_idx == 0 {
                            len - 1
                        } else {
                            this.selected_idx - 1
                        };
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("obj-search-card")
                    .w(px(MODAL_FORM_WIDTH.min(580.0)))
                    .h(px(430.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.query_input)
                                        .small()
                                        .prefix(
                                            Icon::new(IconName::Search)
                                                .size(px(13.0))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_muted,
                                                )),
                                        )
                                        .cleanable(true),
                                ),
                            )
                            .child(kbd_chip("ESC", &tokens)),
                    )
                    .child(list_body),
            )
            .into_any_element()
    }
}
