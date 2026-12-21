use crate::style::{
    MGMT_CONTENT_MAX_W, callout_box, centered_content, field_label, group_header, section_stack,
    soft_pill, subtle_card,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
    },
    div, px,
};
use zql_core::McpAccessLevel;
use zql_ops::AppServices;
use zql_store::{McpAgentRecord, McpSettings};
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, ICON_SM, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens, inline_feedback_banner,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpClientGuideKind {
    ClaudeDesktop,
    Cursor,
    GenericHttp,
}

/// Build ready-to-copy MCP Streamable HTTP client configuration JSON for Claude Desktop, Cursor,
/// or generic HTTP clients.
pub fn build_mcp_client_guide_json(
    kind: McpClientGuideKind,
    endpoint_url: &str,
    api_key_placeholder: &str,
) -> String {
    let key = if api_key_placeholder.trim().is_empty() {
        "zql_mcp_YOUR_AGENT_KEY"
    } else {
        api_key_placeholder.trim()
    };
    match kind {
        McpClientGuideKind::ClaudeDesktop => format!(
            r#"{{
  "mcpServers": {{
    "zql": {{
      "type": "http",
      "url": "{endpoint_url}",
      "headers": {{
        "Authorization": "Bearer {key}"
      }}
    }}
  }}
}}"#
        ),
        McpClientGuideKind::Cursor => format!(
            r#"{{
  "mcpServers": {{
    "zql": {{
      "url": "{endpoint_url}",
      "headers": {{
        "Authorization": "Bearer {key}"
      }}
    }}
  }}
}}"#
        ),
        McpClientGuideKind::GenericHttp => format!(
            r#"POST {endpoint_url}
Content-Type: application/json
Accept: application/json, text/event-stream
Authorization: Bearer {key}

{{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "initialize",
  "params": {{
    "protocolVersion": "2025-03-26",
    "capabilities": {{}},
    "clientInfo": {{ "name": "my-client", "version": "1.0.0" }}
  }}
}}"#
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum McpSubTab {
    Settings,
    Agents,
    Guides,
}

/// Embedded MCP Server management panel: enable toggle, Allowed Origins, all 15 resource limits,
/// Agent CRUD + key rotation + per-connection access level matrix, and Client Setup Guides.
pub struct McpPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    sub_tab: McpSubTab,

    // Settings
    settings: McpSettings,
    origins: Vec<String>,
    new_origin_input: Entity<InputState>,
    f_default_rows: Entity<InputState>,
    f_max_rows: Entity<InputState>,
    f_max_cells: Entity<InputState>,
    f_max_text_chars: Entity<InputState>,
    f_max_cell_chars: Entity<InputState>,
    f_max_sql_chars: Entity<InputState>,
    f_query_timeout: Entity<InputState>,
    f_exec_timeout: Entity<InputState>,
    f_export_kb: Entity<InputState>,
    f_script_conc: Entity<InputState>,
    f_meta_page: Entity<InputState>,
    f_max_meta_page: Entity<InputState>,
    f_table_page: Entity<InputState>,
    f_max_table_page: Entity<InputState>,
    f_session_ttl: Entity<InputState>,

    // Agents
    agents: Vec<McpAgentRecord>,
    new_agent_id_input: Entity<InputState>,
    new_agent_allow_prod: bool,
    new_agent_allow_conn_mgmt: bool,
    revealed_api_key: Option<(String, String)>, // (agent_id, api_key)

    // Client guides
    guide_kind: McpClientGuideKind,
    guide_editor: Entity<EditorState>,

    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl McpPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = services.store.get_mcp_settings().unwrap_or_else(|_| McpSettings {
            enabled: true,
            default_query_rows: 100,
            max_query_rows: 500,
            max_result_cells: 20_000,
            max_result_text_chars: 1_000_000,
            max_cell_text_chars: 20_000,
            max_sql_chars: 200_000,
            query_timeout_seconds: 30,
            execute_timeout_seconds: 60,
            export_max_kilobytes: 1024,
            script_max_concurrent_per_connection: 1,
            metadata_page_size: 50,
            max_metadata_page_size: 200,
            table_page_size: 50,
            max_table_page_size: 100,
            session_ttl_minutes: 120,
            created_at: String::new(),
            updated_at: String::new(),
        });
        let origins = services.store.list_mcp_allowed_origins().unwrap_or_default();
        let agents = services.store.list_mcp_agents().unwrap_or_default();

        let num_input = |val: i32, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(val.to_string()))
        };

        let guide_text = build_mcp_client_guide_json(
            McpClientGuideKind::ClaudeDesktop,
            "http://127.0.0.1:15173/mcp",
            "",
        );
        let guide_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .default_value(guide_text)
        });

        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());

        Self {
            services,
            app_state,
            sub_tab: McpSubTab::Settings,
            f_default_rows: num_input(settings.default_query_rows, window, cx),
            f_max_rows: num_input(settings.max_query_rows, window, cx),
            f_max_cells: num_input(settings.max_result_cells, window, cx),
            f_max_text_chars: num_input(settings.max_result_text_chars, window, cx),
            f_max_cell_chars: num_input(settings.max_cell_text_chars, window, cx),
            f_max_sql_chars: num_input(settings.max_sql_chars, window, cx),
            f_query_timeout: num_input(settings.query_timeout_seconds, window, cx),
            f_exec_timeout: num_input(settings.execute_timeout_seconds, window, cx),
            f_export_kb: num_input(settings.export_max_kilobytes, window, cx),
            f_script_conc: num_input(settings.script_max_concurrent_per_connection, window, cx),
            f_meta_page: num_input(settings.metadata_page_size, window, cx),
            f_max_meta_page: num_input(settings.max_metadata_page_size, window, cx),
            f_table_page: num_input(settings.table_page_size, window, cx),
            f_max_table_page: num_input(settings.max_table_page_size, window, cx),
            f_session_ttl: num_input(settings.session_ttl_minutes, window, cx),
            settings,
            origins,
            new_origin_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 http://localhost:3000")),
            agents,
            new_agent_id_input: cx.new(|cx| InputState::new(window, cx).placeholder("新 Agent ID，例如 claude-desktop")),
            new_agent_allow_prod: false,
            new_agent_allow_conn_mgmt: false,
            revealed_api_key: None,
            guide_kind: McpClientGuideKind::ClaudeDesktop,
            guide_editor,
            status_msg: None,
            _app_state_sub,
        }
    }

    fn reload_all(&mut self, cx: &mut Context<Self>) {
        if let Ok(s) = self.services.store.get_mcp_settings() {
            self.settings = s;
        }
        self.origins = self.services.store.list_mcp_allowed_origins().unwrap_or_default();
        self.agents = self.services.store.list_mcp_agents().unwrap_or_default();
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let parse_i32 = |e: &Entity<InputState>, fallback: i32| {
            e.read(cx).value().trim().parse::<i32>().unwrap_or(fallback)
        };
        let mut s = self.settings.clone();
        s.default_query_rows = parse_i32(&self.f_default_rows, s.default_query_rows).max(1);
        s.max_query_rows = parse_i32(&self.f_max_rows, s.max_query_rows).max(1);
        s.max_result_cells = parse_i32(&self.f_max_cells, s.max_result_cells).max(100);
        s.max_result_text_chars = parse_i32(&self.f_max_text_chars, s.max_result_text_chars).max(1000);
        s.max_cell_text_chars = parse_i32(&self.f_max_cell_chars, s.max_cell_text_chars).max(100);
        s.max_sql_chars = parse_i32(&self.f_max_sql_chars, s.max_sql_chars).max(1000);
        s.query_timeout_seconds = parse_i32(&self.f_query_timeout, s.query_timeout_seconds).max(1);
        s.execute_timeout_seconds = parse_i32(&self.f_exec_timeout, s.execute_timeout_seconds).max(1);
        s.export_max_kilobytes = parse_i32(&self.f_export_kb, s.export_max_kilobytes).max(16);
        s.script_max_concurrent_per_connection =
            parse_i32(&self.f_script_conc, s.script_max_concurrent_per_connection).clamp(1, 16);
        s.metadata_page_size = parse_i32(&self.f_meta_page, s.metadata_page_size).max(1);
        s.max_metadata_page_size = parse_i32(&self.f_max_meta_page, s.max_metadata_page_size).max(1);
        s.table_page_size = parse_i32(&self.f_table_page, s.table_page_size).max(1);
        s.max_table_page_size = parse_i32(&self.f_max_table_page, s.max_table_page_size).max(1);
        s.session_ttl_minutes = parse_i32(&self.f_session_ttl, s.session_ttl_minutes).max(5);

        match self.services.store.update_mcp_settings(&s) {
            Ok(updated) => {
                self.settings = updated;
                self.status_msg = Some((true, "已保存 MCP Server 全局设置与资源限额".into()));
            }
            Err(err) => self.status_msg = Some((false, err.message)),
        }
        cx.notify();
    }

    fn add_origin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self.new_origin_input.read(cx).value().trim().to_string();
        if origin.is_empty() {
            return;
        }
        match self.services.store.add_mcp_allowed_origin(&origin) {
            Ok(_) => {
                self.new_origin_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg = Some((true, format!("已添加允许 Origin：{origin}")));
                self.reload_all(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn create_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent_id = self.new_agent_id_input.read(cx).value().trim().to_string();
        if agent_id.is_empty() {
            self.status_msg = Some((false, "Agent ID 不能为空。".into()));
            cx.notify();
            return;
        }
        match self.services.store.create_mcp_agent(
            &agent_id,
            self.new_agent_allow_prod,
            self.new_agent_allow_conn_mgmt,
            &[],
        ) {
            Ok(created) => {
                self.revealed_api_key = Some((created.agent.agent_id.clone(), created.api_key));
                self.new_agent_id_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg = Some((true, format!("已创建 MCP Agent「{agent_id}」，请立即复制保存 API Key")));
                self.update_guide_text(window, cx);
                self.reload_all(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn cycle_agent_connection_grant(
        &mut self,
        agent: &McpAgentRecord,
        conn_id: i64,
        cx: &mut Context<Self>,
    ) {
        let mut grants: Vec<(i64, McpAccessLevel)> = agent
            .connections
            .iter()
            .map(|g| (g.connection_id, g.access_level))
            .collect();
        if let Some(pos) = grants.iter().position(|(id, _)| *id == conn_id) {
            let next = match grants[pos].1 {
                McpAccessLevel::ReadOnly => Some(McpAccessLevel::DataWrite),
                McpAccessLevel::DataWrite => Some(McpAccessLevel::Full),
                McpAccessLevel::Full => None,
            };
            match next {
                Some(lvl) => grants[pos].1 = lvl,
                None => {
                    grants.remove(pos);
                }
            }
        } else {
            grants.push((conn_id, McpAccessLevel::ReadOnly));
        }
        match self
            .services
            .store
            .set_mcp_agent_connections(&agent.agent_id, &grants)
        {
            Ok(_) => self.reload_all(cx),
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn update_guide_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self
            .revealed_api_key
            .as_ref()
            .map(|(_, k)| k.as_str())
            .unwrap_or("");
        let txt = build_mcp_client_guide_json(self.guide_kind, "http://127.0.0.1:15173/mcp", key);
        self.guide_editor
            .update(cx, |e, cx| e.set_value(txt, window, cx));
    }

    fn render_settings_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .w(px(208.0))
                .flex()
                .flex_col()
                .gap(px(SPACE_XS))
                .child(field_label(label, tokens))
                .child(Input::new(input).xsmall())
        };

        div()
            .id("mcp-set-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        div()
                            .w_full()
                            .pb(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Button::new("mcp-enabled-toggle")
                                            .small()
                                            .when(self.settings.enabled, |b| b.secondary())
                                            .when(!self.settings.enabled, |b| b.ghost())
                                            .label(if self.settings.enabled {
                                                "MCP Server 已启用 (/mcp)"
                                            } else {
                                                "MCP Server 已停用"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.enabled = !this.settings.enabled;
                                                cx.notify();
                                            })),
                                    )
                                    .child(soft_pill("20 个标准数据库工具", tokens.primary, tokens)),
                            )
                            .child(
                                Button::new("mcp-save-settings")
                                    .primary()
                                    .small()
                                    .icon(IconName::Save)
                                    .label("保存配置")
                                    .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                            ),
                    )
                    .child(
                        section_stack()
                            .child(group_header("资源限额与超时保护", None, None, tokens))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(SPACE_LG))
                                    .child(field("默认查询行数 (defaultQueryRows)", &self.f_default_rows))
                                    .child(field("最大查询行数 (maxQueryRows)", &self.f_max_rows))
                                    .child(field("最大单元格数 (maxResultCells)", &self.f_max_cells))
                                    .child(field("最大文本总字符 (maxResultTextChars)", &self.f_max_text_chars))
                                    .child(field("单格最大字符 (maxCellTextChars)", &self.f_max_cell_chars))
                                    .child(field("最大 SQL 字符 (maxSqlChars)", &self.f_max_sql_chars))
                                    .child(field("查询超时秒数 (queryTimeout)", &self.f_query_timeout))
                                    .child(field("执行超时秒数 (executeTimeout)", &self.f_exec_timeout))
                                    .child(field("导出上限 KB (exportMaxKb)", &self.f_export_kb))
                                    .child(field("单连接脚本并发 (1-16)", &self.f_script_conc))
                                    .child(field("元数据默认分页", &self.f_meta_page))
                                    .child(field("元数据最大分页", &self.f_max_meta_page))
                                    .child(field("表浏览默认分页", &self.f_table_page))
                                    .child(field("表浏览最大分页", &self.f_max_table_page))
                                    .child(field("会话 TTL (分钟)", &self.f_session_ttl)),
                            ),
                    )
                    // Allowed Origins
                    .child(
                        section_stack()
                            .child(group_header(
                                format!("允许的 Origin 白名单 ({})", self.origins.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.new_origin_input).xsmall()),
                                    )
                                    .child(
                                        Button::new("mcp-add-origin")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("添加 Origin")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_origin(window, cx);
                                            })),
                                    ),
                            )
                            .child(div().flex().flex_wrap().gap(px(SPACE_SM)).children(
                                self.origins.iter().enumerate().map(|(i, origin)| {
                                    let orig_del = origin.clone();
                                    div()
                                        .px(px(SPACE_MD))
                                        .py(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(ThemeTokens::color(tokens.surface_inset))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(origin.clone()),
                                        )
                                        .child(
                                            Button::new(("mcp-del-orig", i))
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Trash)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let _ = this.services.store.remove_mcp_allowed_origin(&orig_del);
                                                    this.reload_all(cx);
                                                })),
                                        )
                                }),
                            )),
                    ),
            )
    }

    fn render_agents_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let agents = self.agents.clone();
        let revealed = self.revealed_api_key.clone();

        div()
            .id("mcp-agents-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Create Agent form
                    .child(
                        section_stack()
                            .child(group_header("新建 MCP Agent", None, None, tokens))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .w(px(220.0))
                                            .child(Input::new(&self.new_agent_id_input).xsmall()),
                                    )
                                    .child(
                                        Button::new("mcp-new-prod")
                                            .xsmall()
                                            .label("允许生产环境")
                                            .when(self.new_agent_allow_prod, |b| b.danger())
                                            .when(!self.new_agent_allow_prod, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.new_agent_allow_prod =
                                                    !this.new_agent_allow_prod;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("mcp-new-cmgmt")
                                            .xsmall()
                                            .label("允许连接管理")
                                            .when(self.new_agent_allow_conn_mgmt, |b| b.warning())
                                            .when(!self.new_agent_allow_conn_mgmt, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.new_agent_allow_conn_mgmt =
                                                    !this.new_agent_allow_conn_mgmt;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("mcp-create-agent")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("创建 Agent 并签发 Key")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_agent(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    // One-time API Key reveal banner (security-critical highlight)
                    .when_some(revealed, |d, (aid, key)| {
                        let key_copy = key.clone();
                        d.child(
                            callout_box(tokens.warning).child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_2XS))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child(format!(
                                                        "Agent「{aid}」一次性 API Key（关闭后无法再次查看）："
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(key),
                                            ),
                                    )
                                    .child(
                                        Button::new("mcp-copy-key")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Copy)
                                            .label("复制 Key")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    key_copy.clone(),
                                                ));
                                            }),
                                    ),
                            ),
                        )
                    })
                    // Agents list + per-connection access level matrix
                    .child(
                        section_stack()
                            .child(group_header(
                                format!("已签发 Agent ({})", agents.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .children(agents.into_iter().map(|ag| {
                                let ag_id_row = ag.id as usize;
                                let aid_rot = ag.agent_id.clone();
                                let aid_del = ag.agent_id.clone();
                                let aid_en = ag.agent_id.clone();
                                let aid_prod = ag.agent_id.clone();
                                let aid_cm = ag.agent_id.clone();
                                let en = ag.enabled;
                                let allow_p = ag.allow_production;
                                let allow_c = ag.allow_connection_management;
                                let ag_for_grants = ag.clone();

                                subtle_card(tokens)
                                    .p(px(SPACE_LG))
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_MD))
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(
                                                        Icon::new(IconName::Key)
                                                            .size(px(ICON_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.primary,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(ag.agent_id.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_wrap()
                                                    .child(
                                                        Button::new(("mcp-ag-en", ag_id_row))
                                                            .xsmall()
                                                            .label(if en { "已启用" } else { "已禁用" })
                                                            .when(en, |b| b.secondary())
                                                            .when(!en, |b| b.ghost())
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .update_mcp_agent_flags(
                                                                            &aid_en, !en, allow_p,
                                                                            allow_c,
                                                                        );
                                                                    this.reload_all(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("mcp-ag-prod", ag_id_row))
                                                            .xsmall()
                                                            .label("生产权限")
                                                            .when(allow_p, |b| b.danger())
                                                            .when(!allow_p, |b| b.ghost())
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .update_mcp_agent_flags(
                                                                            &aid_prod, en, !allow_p,
                                                                            allow_c,
                                                                        );
                                                                    this.reload_all(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("mcp-ag-cm", ag_id_row))
                                                            .xsmall()
                                                            .label("连接管理")
                                                            .when(allow_c, |b| b.warning())
                                                            .when(!allow_c, |b| b.ghost())
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .update_mcp_agent_flags(
                                                                            &aid_cm, en, allow_p,
                                                                            !allow_c,
                                                                        );
                                                                    this.reload_all(cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("mcp-ag-rot", ag_id_row))
                                                            .secondary()
                                                            .xsmall()
                                                            .icon(IconName::RefreshCw)
                                                            .label("轮换 Key")
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    match this
                                                                        .services
                                                                        .store
                                                                        .rotate_mcp_agent_key(
                                                                            &aid_rot,
                                                                        ) {
                                                                        Ok(new_key) => {
                                                                            this.revealed_api_key =
                                                                                Some((
                                                                                    aid_rot.clone(),
                                                                                    new_key,
                                                                                ));
                                                                            this.status_msg = Some((
                                                                                true,
                                                                                format!(
                                                                                    "已轮换「{aid_rot}」API Key"
                                                                                ),
                                                                            ));
                                                                            this.update_guide_text(
                                                                                window, cx,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                        Err(e) => {
                                                                            this.status_msg = Some((
                                                                                false, e.message,
                                                                            ));
                                                                            cx.notify();
                                                                        }
                                                                    }
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("mcp-ag-del", ag_id_row))
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Trash)
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .delete_mcp_agent(&aid_del);
                                                                    this.reload_all(cx);
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    )
                                    // Per-connection access level buttons (click to cycle NONE -> READ_ONLY -> DATA_WRITE -> FULL)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .flex_wrap()
                                            .child(field_label("连接授权（点击切换级别）：", tokens))
                                            .children(connections.iter().map(|c| {
                                                let cid = c.id;
                                                let lvl = ag_for_grants
                                                    .connections
                                                    .iter()
                                                    .find(|g| g.connection_id == cid)
                                                    .map(|g| g.access_level);
                                                let lvl_str = match lvl {
                                                    None => "未授权",
                                                    Some(McpAccessLevel::ReadOnly) => "READ_ONLY",
                                                    Some(McpAccessLevel::DataWrite) => "DATA_WRITE",
                                                    Some(McpAccessLevel::Full) => "FULL",
                                                };
                                                let ag_c = ag_for_grants.clone();
                                                Button::new(gpui_kit::SharedString::from(format!(
                                                    "mcp-gr-{ag_id_row}-{cid}"
                                                )))
                                                .xsmall()
                                                .label(format!("{}: {lvl_str}", c.name))
                                                .when(lvl == Some(McpAccessLevel::Full), |b| {
                                                    b.danger()
                                                })
                                                .when(lvl == Some(McpAccessLevel::DataWrite), |b| {
                                                    b.warning()
                                                })
                                                .when(lvl == Some(McpAccessLevel::ReadOnly), |b| {
                                                    b.secondary()
                                                })
                                                .when(lvl.is_none(), |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cycle_agent_connection_grant(
                                                        &ag_c, cid, cx,
                                                    );
                                                }))
                                            })),
                                    )
                            })),
                    ),
            )
    }

    fn render_guides_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_txt = self.guide_editor.read(cx).value().to_string();
        div()
            .size_full()
            .max_w(px(MGMT_CONTENT_MAX_W))
            .mx_auto()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(
                        div().flex().gap(px(SPACE_SM)).children(
                            [
                                (McpClientGuideKind::ClaudeDesktop, "Claude Desktop"),
                                (McpClientGuideKind::Cursor, "Cursor"),
                                (McpClientGuideKind::GenericHttp, "通用 Streamable HTTP"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (gk, lbl))| {
                                let active = self.guide_kind == gk;
                                Button::new(("mcp-gk", i))
                                    .xsmall()
                                    .label(lbl)
                                    .when(active, |b| b.secondary())
                                    .when(!active, |b| b.ghost())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.guide_kind = gk;
                                        this.update_guide_text(window, cx);
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(
                        Button::new("mcp-copy-guide")
                            .primary()
                            .xsmall()
                            .icon(IconName::Copy)
                            .label("复制配置片段")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_txt.clone()));
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child("端点默认监听 http://127.0.0.1:15173/mcp，所有 20 个 MCP 工具遵循严格的 null 保留 JSON 序列化与 [CODE] 错误格式。"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.guide_editor).h_full().bordered(true).readonly(true)),
            )
    }
}

impl Render for McpPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let tab_idx = match self.sub_tab {
            McpSubTab::Settings => 0,
            McpSubTab::Agents => 1,
            McpSubTab::Guides => 2,
        };
        let sub_bar = TabBar::new("mcp-sub-tabs")
            .underline()
            .selected_index(tab_idx)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.sub_tab = match *ix {
                    1 => McpSubTab::Agents,
                    2 => McpSubTab::Guides,
                    _ => McpSubTab::Settings,
                };
                cx.notify();
            }))
            .child(Tab::new().label("服务与资源限额"))
            .child(Tab::new().label(format!("Agents 与授权 ({})", self.agents.len())))
            .child(Tab::new().label("客户端接入指南"));

        let content = match self.sub_tab {
            McpSubTab::Settings => self.render_settings_tab(&tokens, cx).into_any_element(),
            McpSubTab::Agents => self.render_agents_tab(&tokens, cx).into_any_element(),
            McpSubTab::Guides => self.render_guides_tab(&tokens, cx).into_any_element(),
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_shrink_0()
                    .child(sub_bar),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(MGMT_CONTENT_MAX_W))
                        .mx_auto()
                        .flex_shrink_0()
                        .child(inline_feedback_banner(ok, msg, &tokens)),
                )
            })
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(content))
    }
}

trait McpWhenExt: Sized {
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

impl McpWhenExt for gpui_kit::Div {}
impl McpWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mcp_client_guide_snippets_for_all_3_clients() {
        let claude = build_mcp_client_guide_json(
            McpClientGuideKind::ClaudeDesktop,
            "http://127.0.0.1:15173/mcp",
            "zql_mcp_secret",
        );
        assert!(claude.contains("Bearer zql_mcp_secret"));
        assert!(claude.contains("\"zql\""));
        assert!(claude.contains("http://127.0.0.1:15173/mcp"));

        let cursor = build_mcp_client_guide_json(
            McpClientGuideKind::Cursor,
            "http://127.0.0.1:15173/mcp",
            "",
        );
        assert!(cursor.contains("zql_mcp_YOUR_AGENT_KEY"));

        let http = build_mcp_client_guide_json(
            McpClientGuideKind::GenericHttp,
            "http://127.0.0.1:15173/mcp",
            "k1",
        );
        assert!(http.contains("\"method\": \"initialize\""));
    }
}
