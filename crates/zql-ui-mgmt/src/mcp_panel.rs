use crate::i18n::mcp::{
    McpMsg, format_active_endpoint_hint, format_agent_created, format_agent_key_rotated,
    format_agents_list_title, format_auto_config_hint, format_client_config_installed,
    format_client_config_uninstalled, format_client_stale_subtitle, format_configured_count,
    format_installed_count, format_onetime_key_banner, format_origin_added, format_origins_title,
    format_rotate_and_install_desc, format_rotate_and_install_title, format_sub_tab_agents,
};
pub use crate::mcp_clients::{
    DetectedMcpClient, McpClientConfigStatus, McpClientGuideKind, build_mcp_client_guide_json,
};
use crate::mcp_clients::{
    detect_installed_clients_for, install_mcp_client_config_for, uninstall_mcp_client_config_for,
};
use crate::runtime::{request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{Select, SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zql_core::McpAccessLevel;
use zql_core::i18n::Locale;
use zql_ops::AppServices;
use zql_store::{McpAgentRecord, McpSettings};
use zql_ui_shell::{
    AppState, CONTROL_MD, CONTROL_SM, ConfirmationPrompt, DropdownOption, DropdownSelect,
    DropdownTone, FONT_MD, FONT_MONO, FONT_SM, ICON_SM, MGMT_CONTENT_MAX_W, PanelEmpty, SPACE_2XS,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, SegmentedControl, SegmentedOption, ThemeTokens,
    WorkbenchEvent, callout_box, centered_content, control_well_bg, flat_row, form_cell, form_row,
    form_section, group_header, inline_feedback_banner, labeled_field, list_row, mono_code_badge,
    neutral_badge, panel_toolbar, section_card, settings_card, status_beacon, tinted_badge,
    zql_icon_button,
};

/// Compute the next per-connection grant list when directly setting `conn_id` to `level`
/// (`None` revokes access without passing through higher privilege tiers).
pub(crate) fn apply_agent_connection_grant(
    existing: &[(i64, McpAccessLevel)],
    conn_id: i64,
    level: Option<McpAccessLevel>,
) -> Vec<(i64, McpAccessLevel)> {
    let mut grants: Vec<(i64, McpAccessLevel)> = existing.to_vec();
    if let Some(pos) = grants.iter().position(|(id, _)| *id == conn_id) {
        match level {
            Some(lvl) => grants[pos].1 = lvl,
            None => {
                grants.remove(pos);
            }
        }
    } else if let Some(lvl) = level {
        grants.push((conn_id, lvl));
    }
    grants
}

fn build_guide_kind_items(locale: Locale) -> Vec<PlainSelectItem<McpClientGuideKind>> {
    McpClientGuideKind::ALL
        .iter()
        .copied()
        .map(|gk| {
            PlainSelectItem::new(
                gk,
                format!("{} · {}", gk.label_for(locale), gk.format_badge()),
            )
        })
        .collect()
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

    // Client guides & auto-detected local agents
    guide_kind: McpClientGuideKind,
    guide_kind_select: Entity<SelectState<SearchableVec<PlainSelectItem<McpClientGuideKind>>>>,
    guide_editor: Entity<EditorState>,
    detected_clients: Vec<DetectedMcpClient>,

    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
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

        let initial_locale = app_state.read(cx).locale();
        let initial_endpoint = app_state
            .read(cx)
            .trailing_status
            .as_deref()
            .map(|t| format!("{}/mcp", t.trim_start_matches("MCP/CLI: ").trim_end_matches('/')))
            .unwrap_or_else(|| "http://127.0.0.1:15173/mcp".to_string());
        let detected_clients = detect_installed_clients_for(&initial_endpoint, initial_locale);
        let initial_guide_kind = detected_clients
            .iter()
            .find(|c| c.installed)
            .map(|c| c.kind)
            .unwrap_or(McpClientGuideKind::CodexCli);
        let guide_items = build_guide_kind_items(initial_locale);
        let init_guide_ix = McpClientGuideKind::ALL
            .iter()
            .position(|&gk| gk == initial_guide_kind)
            .unwrap_or(0);
        let guide_kind_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(guide_items),
                Some(IndexPath::new(init_guide_ix)),
                window,
                cx,
            )
        });
        let guide_sub = cx.subscribe_in(
            &guide_kind_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<McpClientGuideKind>>>, window, cx| {
                if let SelectEvent::Confirm(Some(gk)) = ev {
                    this.guide_kind = *gk;
                    this.update_guide_text(window, cx);
                    cx.notify();
                }
            },
        );
        let guide_text = build_mcp_client_guide_json(initial_guide_kind, &initial_endpoint, "");
        let guide_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(initial_guide_kind.editor_language())
                .line_number(true)
                .soft_wrap(false)
                .default_value(guide_text)
        });

        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.new_origin_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            McpMsg::OriginInputPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.new_agent_id_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            McpMsg::AgentIdInputPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    let cur_kind = this.guide_kind;
                    let items = build_guide_kind_items(locale);
                    this.guide_kind_select.update(cx, |sel, cx| {
                        sel.set_items(SearchableVec::new(items), window, cx);
                        sel.set_selected_value(&cur_kind, window, cx);
                    });
                    this.refresh_detected_clients_for(locale, cx);
                    this.update_guide_text(window, cx);
                    cx.notify();
                }
            },
        );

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
            new_origin_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(McpMsg::OriginInputPlaceholder.get(initial_locale))
            }),
            agents,
            new_agent_id_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(McpMsg::AgentIdInputPlaceholder.get(initial_locale))
            }),
            new_agent_allow_prod: false,
            new_agent_allow_conn_mgmt: false,
            revealed_api_key: None,
            guide_kind: initial_guide_kind,
            guide_kind_select,
            guide_editor,
            detected_clients,
            status_msg: None,
            _subs: vec![guide_sub, app_state_sub, lang_sub],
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
        s.max_result_text_chars =
            parse_i32(&self.f_max_text_chars, s.max_result_text_chars).max(1000);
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

        let locale = self.app_state.read(cx).locale();
        match self.services.store.update_mcp_settings(&s) {
            Ok(updated) => {
                self.settings = updated;
                self.status_msg = Some((true, McpMsg::StatusSettingsSaved.get(locale).to_string()));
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
        let locale = self.app_state.read(cx).locale();
        match self.services.store.add_mcp_allowed_origin(&origin) {
            Ok(_) => {
                self.new_origin_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg = Some((true, format_origin_added(&origin, locale)));
                self.reload_all(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn create_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let agent_id = self.new_agent_id_input.read(cx).value().trim().to_string();
        if agent_id.is_empty() {
            self.status_msg = Some((false, McpMsg::ErrAgentIdRequired.get(locale).to_string()));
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
                self.new_agent_id_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg = Some((true, format_agent_created(&agent_id, locale)));
                self.update_guide_text(window, cx);
                self.reload_all(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn set_agent_connection_grant(
        &mut self,
        agent: &McpAgentRecord,
        conn_id: i64,
        level: Option<McpAccessLevel>,
        cx: &mut Context<Self>,
    ) {
        let current = agent
            .connections
            .iter()
            .find(|g| g.connection_id == conn_id)
            .map(|g| g.access_level);
        if current == level {
            return;
        }
        let existing: Vec<(i64, McpAccessLevel)> = agent
            .connections
            .iter()
            .map(|g| (g.connection_id, g.access_level))
            .collect();
        let grants = apply_agent_connection_grant(&existing, conn_id, level);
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

    fn live_mcp_endpoint_url(&self, cx: &gpui_kit::App) -> String {
        self.app_state
            .read(cx)
            .trailing_status
            .as_deref()
            .map(|t| format!("{}/mcp", t.trim_start_matches("MCP/CLI: ").trim_end_matches('/')))
            .unwrap_or_else(|| "http://127.0.0.1:15173/mcp".to_string())
    }

    fn refresh_detected_clients(&mut self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.refresh_detected_clients_for(locale, cx);
    }

    fn refresh_detected_clients_for(&mut self, locale: Locale, cx: &mut Context<Self>) {
        let endpoint = self.live_mcp_endpoint_url(cx);
        self.detected_clients = detect_installed_clients_for(&endpoint, locale);
        cx.notify();
    }

    fn update_guide_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self
            .revealed_api_key
            .as_ref()
            .map(|(_, k)| k.as_str())
            .unwrap_or("");
        let endpoint = self.live_mcp_endpoint_url(cx);
        let txt = build_mcp_client_guide_json(self.guide_kind, &endpoint, key);
        let lang = self.guide_kind.editor_language();
        self.guide_editor.update(cx, |e, cx| {
            e.set_highlighter(lang, cx);
            e.set_value(txt, window, cx);
        });
    }

    fn write_client_config_with_key(
        &mut self,
        kind: McpClientGuideKind,
        config_path: &Path,
        creds: (&str, &str),
        auto_created: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (agent_id, api_key) = creds;
        let locale = self.app_state.read(cx).locale();
        let endpoint = self.live_mcp_endpoint_url(cx);
        match install_mcp_client_config_for(kind, config_path, &endpoint, api_key, locale) {
            Ok(report) => {
                let bak_str = report
                    .backup_path
                    .as_ref()
                    .map(|p| p.display().to_string());
                let cfg_str = report.config_path.display().to_string();
                self.guide_kind = kind;
                self.guide_kind_select
                    .update(cx, |s, cx| s.set_selected_value(&kind, window, cx));
                self.update_guide_text(window, cx);
                self.refresh_detected_clients_for(locale, cx);
                self.status_msg = Some((
                    true,
                    format_client_config_installed(
                        kind.label_for(locale),
                        &cfg_str,
                        agent_id,
                        auto_created,
                        bak_str.as_deref(),
                        locale,
                    ),
                ));
            }
            Err(err) => {
                self.status_msg = Some((false, err));
            }
        }
        cx.notify();
    }

    fn one_click_configure_client(
        &mut self,
        kind: McpClientGuideKind,
        config_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((aid, key)) = self.revealed_api_key.clone() {
            self.write_client_config_with_key(
                kind,
                &config_path,
                (&aid, &key),
                false,
                window,
                cx,
            );
            return;
        }

        let target_agent_id = kind.default_agent_id().to_string();
        let existing_agent = self
            .agents
            .iter()
            .any(|a| a.agent_id.eq_ignore_ascii_case(&target_agent_id));

        if !existing_agent {
            match self
                .services
                .store
                .create_mcp_agent(&target_agent_id, false, false, &[])
            {
                Ok(created) => {
                    let aid = created.agent.agent_id.clone();
                    let key = created.api_key.clone();
                    self.revealed_api_key = Some((aid.clone(), key.clone()));
                    self.reload_all(cx);
                    self.write_client_config_with_key(
                        kind,
                        &config_path,
                        (&aid, &key),
                        true,
                        window,
                        cx,
                    );
                }
                Err(err) => {
                    self.status_msg = Some((false, err.message));
                    cx.notify();
                }
            }
            return;
        }

        // 同名 Agent 已存在且内存中无明文密钥（仅存哈希），请求用户确认轮换密钥后再写入
        let app_state = self.app_state.clone();
        let locale = self.app_state.read(cx).locale();
        let weak = cx.entity().downgrade();
        let aid_confirm = target_agent_id.clone();
        cx.spawn_in(window, async move |_, cx| {
            let prompt = ConfirmationPrompt::NoticeConfirm {
                title: format_rotate_and_install_title(
                    &aid_confirm,
                    kind.label_for(locale),
                    locale,
                ),
                description: format_rotate_and_install_desc(&aid_confirm, locale),
                confirm_label: McpMsg::ConfirmRotateAndConfigure.get(locale).into(),
                danger: false,
            };
            let confirmed = request_confirmation(app_state, prompt, cx).await;
            if confirmed.is_none() {
                return;
            }
            update_weak(&weak, cx, |this, window, cx| {
                match this.services.store.rotate_mcp_agent_key(&aid_confirm) {
                    Ok(new_key) => {
                        this.revealed_api_key = Some((aid_confirm.clone(), new_key.clone()));
                        this.write_client_config_with_key(
                            kind,
                            &config_path,
                            (&aid_confirm, &new_key),
                            false,
                            window,
                            cx,
                        );
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn one_click_uninstall_client(
        &mut self,
        kind: McpClientGuideKind,
        config_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        match uninstall_mcp_client_config_for(kind, &config_path, locale) {
            Ok(bak) => {
                let bak_str = bak.as_ref().map(|p| p.display().to_string());
                let cfg_str = config_path.display().to_string();
                self.refresh_detected_clients_for(locale, cx);
                self.status_msg = Some((
                    true,
                    format_client_config_uninstalled(&cfg_str, bak_str.as_deref(), locale),
                ));
            }
            Err(err) => {
                self.status_msg = Some((false, err));
            }
        }
        cx.notify();
    }

    fn render_settings_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let num_cell = |label: &'static str, input: &Entity<InputState>| {
            labeled_field(label, Input::new(input).into_any_element(), None, tokens)
        };
        let enabled = self.settings.enabled;
        let endpoint_url = self.live_mcp_endpoint_url(cx);
        let endpoint_copy = endpoint_url.clone();
        let mono_font = cx.theme().mono_font_family.clone();

        let endpoint_slot = div()
            .h(px(CONTROL_SM))
            .pl(px(SPACE_SM))
            .pr(px(SPACE_2XS))
            .rounded(ThemeTokens::radius_sm())
            .bg(control_well_bg(tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .font_family(mono_font)
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(if enabled {
                        tokens.code_keyword
                    } else {
                        tokens.text_muted
                    }))
                    .child(endpoint_url),
            )
            .child(
                zql_icon_button("mcp-copy-endpoint", IconName::Copy)
                    .tooltip(McpMsg::CopyEndpointTooltip.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(endpoint_copy.clone()));
                    }),
            );

        div()
            .id("mcp-set-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(tokens)
                            .gap(px(SPACE_SM))
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .min_w_0()
                                            .flex_wrap()
                                            .child(status_beacon(
                                                if enabled {
                                                    tokens.success
                                                } else {
                                                    tokens.text_disabled
                                                },
                                                12.0,
                                                tokens,
                                            ))
                                            .child(
                                                Switch::new("mcp-enabled-toggle")
                                                    .checked(enabled)
                                                    .label(
                                                        McpMsg::EnableEmbeddedServerLabel
                                                            .get(locale),
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.settings.enabled = *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .child(if enabled {
                                                tinted_badge(
                                                    McpMsg::StatusLoopbackRunning.get(locale),
                                                    tokens.success,
                                                    tokens,
                                                )
                                            } else {
                                                neutral_badge(
                                                    McpMsg::StatusDisabled.get(locale),
                                                    tokens,
                                                )
                                            })
                                            .child(endpoint_slot),
                                    )
                                    .child(
                                        Button::new("mcp-save-settings")
                                            .primary()
                                            .small()
                                            .icon(IconName::Save)
                                            .label(McpMsg::SaveConfigButton.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_settings(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .pt(px(SPACE_XS))
                                    .border_t_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::ToolTierLabel.get(locale)),
                                    )
                                    .child(tinted_badge(
                                        McpMsg::ToolTierReadOnly.get(locale),
                                        tokens.success,
                                        tokens,
                                    ))
                                    .child(tinted_badge(
                                        McpMsg::ToolTierDml.get(locale),
                                        tokens.warning,
                                        tokens,
                                    ))
                                    .child(tinted_badge(
                                        McpMsg::ToolTierDdl.get(locale),
                                        tokens.danger,
                                        tokens,
                                    )),
                            ),
                    )
                    .child(
                        form_section(
                            McpMsg::SectionQueryLimitsTitle.get(locale),
                            Some(McpMsg::SectionQueryLimitsSubtitle.get(locale).into()),
                            tokens,
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldDefaultQueryRows.get(locale),
                                    &self.f_default_rows,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldMaxQueryRows.get(locale),
                                    &self.f_max_rows,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldMaxResultCells.get(locale),
                                    &self.f_max_cells,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldMaxResultTextChars.get(locale),
                                    &self.f_max_text_chars,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldMaxCellTextChars.get(locale),
                                    &self.f_max_cell_chars,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldMaxSqlChars.get(locale),
                                    &self.f_max_sql_chars,
                                )),
                        ),
                    )
                    .child(
                        form_section(
                            McpMsg::SectionQuotasTitle.get(locale),
                            Some(McpMsg::SectionQuotasSubtitle.get(locale).into()),
                            tokens,
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldQueryTimeout.get(locale),
                                    &self.f_query_timeout,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldExecTimeout.get(locale),
                                    &self.f_exec_timeout,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldExportMaxKb.get(locale),
                                    &self.f_export_kb,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldScriptMaxConc.get(locale),
                                    &self.f_script_conc,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldMetaPageSize.get(locale),
                                    &self.f_meta_page,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldMaxMetaPageSize.get(locale),
                                    &self.f_max_meta_page,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldTablePageSize.get(locale),
                                    &self.f_table_page,
                                ))
                                .child(num_cell(
                                    McpMsg::FieldMaxTablePageSize.get(locale),
                                    &self.f_max_table_page,
                                )),
                        )
                        .child(
                            form_row()
                                .child(num_cell(
                                    McpMsg::FieldSessionTtl.get(locale),
                                    &self.f_session_ttl,
                                ))
                                .child(form_cell()),
                        ),
                    )
                    .child(
                        form_section(
                            format_origins_title(self.origins.len(), locale),
                            Some(McpMsg::SectionOriginsSubtitle.get(locale).into()),
                            tokens,
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.new_origin_input)),
                                )
                                .child(
                                    Button::new("mcp-add-origin")
                                        .secondary()
                                        .icon(IconName::Plus)
                                        .label(McpMsg::AddOriginButton.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_origin(window, cx);
                                        })),
                                ),
                        )
                        .when(!self.origins.is_empty(), |d| {
                            d.child(
                                div().flex().flex_col().children(
                                    self.origins.iter().enumerate().map(|(i, origin)| {
                                        let orig_del = origin.clone();
                                        flat_row(tokens)
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(origin.clone()),
                                            )
                                            .child(
                                                Button::new(("mcp-del-orig", i))
                                                    .ghost()
                                                    .small()
                                                    .icon(IconName::Trash)
                                                    .label(McpMsg::RemoveButton.get(locale))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = this
                                                            .services
                                                            .store
                                                            .remove_mcp_allowed_origin(&orig_del);
                                                        this.reload_all(cx);
                                                    })),
                                            )
                                    }),
                                ),
                            )
                        }),
                    ),
            )
    }

    fn render_agents_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let agents = self.agents.clone();
        let revealed = self.revealed_api_key.clone();
        let mono_font = cx.theme().mono_font_family.clone();
        let entity = cx.entity().clone();

        div()
            .id("mcp-agents-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(McpMsg::IssueNewAgentTitle.get(locale)),
                                    )
                                    .child(
                                        Button::new("mcp-create-agent")
                                            .primary()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label(McpMsg::CreateAgentButton.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_agent(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        McpMsg::FieldNewAgentId.get(locale),
                                        Input::new(&self.new_agent_id_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        McpMsg::FieldGlobalPrivileges.get(locale),
                                        div()
                                            .min_h(px(CONTROL_MD))
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap(px(SPACE_LG))
                                            .child(
                                                Checkbox::new("mcp-new-prod")
                                                    .checked(self.new_agent_allow_prod)
                                                    .label(
                                                        McpMsg::CheckboxAllowProduction.get(locale),
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.new_agent_allow_prod = *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Checkbox::new("mcp-new-cmgmt")
                                                    .checked(self.new_agent_allow_conn_mgmt)
                                                    .label(
                                                        McpMsg::CheckboxAllowConnMgmt.get(locale),
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.new_agent_allow_conn_mgmt =
                                                                *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            ),
                    )
                    // One-time API Key reveal banner (security-critical highlight)
                    .when_some(revealed, |d, (aid, key)| {
                        let key_copy = key.clone();
                        let mono = mono_font.clone();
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
                                                    .child(format_onetime_key_banner(&aid, locale)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(mono)
                                                    .text_size(px(FONT_MONO))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(key),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .flex_shrink_0()
                                            .child(
                                                Button::new("mcp-copy-key")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Copy)
                                                    .label(McpMsg::CopyKeyButton.get(locale))
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                key_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                            )
                                            .child(
                                                Button::new("mcp-dismiss-key")
                                                    .ghost()
                                                    .small()
                                                    .label(McpMsg::DismissButton.get(locale))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.revealed_api_key = None;
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            ),
                        )
                    })
                    // Grouped Agent & Connection Grant section card
                    .child(
                        section_card(tokens)
                            .child(group_header(
                                format_agents_list_title(agents.len(), locale),
                                Some(McpMsg::AgentsListSubtitle.get(locale).into()),
                                None,
                                tokens,
                            ))
                            .child(if agents.is_empty() {
                                PanelEmpty::render(
                                    IconName::Key,
                                    McpMsg::EmptyAgentsTitle.get(locale),
                                    Some(McpMsg::EmptyAgentsSubtitle.get(locale).into()),
                                    tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(agents.into_iter().map(|ag| {
                                        let ag_id_row = ag.id as usize;
                                        let aid_rot = ag.agent_id.clone();
                                        let aid_menu = ag.agent_id.clone();
                                        let en = ag.enabled;
                                        let allow_p = ag.allow_production;
                                        let allow_c = ag.allow_connection_management;
                                        let ag_for_grants = ag.clone();
                                        let ent_menu = entity.clone();

                                        let prefix_len: usize = ag
                                            .agent_id
                                            .chars()
                                            .take(4)
                                            .map(char::len_utf8)
                                            .sum();
                                        let key_mask = format!(
                                            "zql_mcp_{}••••",
                                            &ag.agent_id[..prefix_len]
                                        );

                                        list_row(("mcp-ag-row", ag_id_row), false, tokens)
                                            .items_start()
                                            .when(!en, |r| r.opacity(0.62))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_SM))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .flex_wrap()
                                                            .child(
                                                                Icon::new(IconName::Key)
                                                                    .size(px(ICON_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        if en {
                                                                            tokens.primary
                                                                        } else {
                                                                            tokens.text_muted
                                                                        },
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
                                                            )
                                                            .child(mono_code_badge(key_mask, tokens))
                                                            .child(if en {
                                                                tinted_badge(
                                                                    McpMsg::StatusEnabled
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    tokens,
                                                                )
                                                            } else {
                                                                neutral_badge(
                                                                    McpMsg::StatusDisabled
                                                                        .get(locale),
                                                                    tokens,
                                                                )
                                                            })
                                                            .when(allow_p, |d| {
                                                                d.child(tinted_badge(
                                                                    McpMsg::BadgeAllowProduction
                                                                        .get(locale),
                                                                    tokens.danger,
                                                                    tokens,
                                                                ))
                                                            })
                                                            .when(allow_c, |d| {
                                                                d.child(tinted_badge(
                                                                    McpMsg::BadgeAllowConnMgmt
                                                                        .get(locale),
                                                                    tokens.warning,
                                                                    tokens,
                                                                ))
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_MD))
                                                            .flex_wrap()
                                                            .child(
                                                                div()
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_secondary,
                                                                    ))
                                                                    .child(
                                                                        McpMsg::ConnectionGrantsLabel
                                                                            .get(locale),
                                                                    ),
                                                            )
                                                            .children(connections.iter().map(|c| {
                                                                let cid = c.id;
                                                                let lvl = ag_for_grants
                                                                    .connections
                                                                    .iter()
                                                                    .find(|g| g.connection_id == cid)
                                                                    .map(|g| g.access_level);
                                                                let ent_grant = entity.clone();
                                                                let grant_opts = [
                                                                    (
                                                                        "none",
                                                                        None,
                                                                        McpMsg::GrantNone,
                                                                        DropdownTone::Normal,
                                                                    ),
                                                                    (
                                                                        "ro",
                                                                        Some(McpAccessLevel::ReadOnly),
                                                                        McpMsg::GrantReadOnly,
                                                                        DropdownTone::SemanticDot(
                                                                            tokens.primary,
                                                                        ),
                                                                    ),
                                                                    (
                                                                        "rw",
                                                                        Some(McpAccessLevel::DataWrite),
                                                                        McpMsg::GrantDataWrite,
                                                                        DropdownTone::SemanticDot(
                                                                            tokens.warning,
                                                                        ),
                                                                    ),
                                                                    (
                                                                        "full",
                                                                        Some(McpAccessLevel::Full),
                                                                        McpMsg::GrantFull,
                                                                        DropdownTone::Danger,
                                                                    ),
                                                                ]
                                                                .into_iter()
                                                                .map(|(key, target_lvl, msg, tone)| {
                                                                    let ag_c =
                                                                        ag_for_grants.clone();
                                                                    let ent = ent_grant.clone();
                                                                    DropdownOption::new(
                                                                        SharedString::from(format!(
                                                                            "mcp-gr-{ag_id_row}-{cid}-{key}"
                                                                        )),
                                                                        msg.get(locale),
                                                                    )
                                                                    .selected(lvl == target_lvl)
                                                                    .tone(tone)
                                                                    .on_select(move |_, cx| {
                                                                        let ag_ref = ag_c.clone();
                                                                        ent.update(cx, |this, cx| {
                                                                            this.set_agent_connection_grant(
                                                                                &ag_ref,
                                                                                cid,
                                                                                target_lvl,
                                                                                cx,
                                                                            );
                                                                        });
                                                                    })
                                                                });

                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(SPACE_XS))
                                                                    .child(
                                                                        div()
                                                                            .max_w(px(160.0))
                                                                            .overflow_hidden()
                                                                            .truncate()
                                                                            .text_size(px(FONT_SM))
                                                                            .font_weight(
                                                                                gpui_kit::FontWeight::MEDIUM,
                                                                            )
                                                                            .text_color(
                                                                                ThemeTokens::color(
                                                                                    tokens.text,
                                                                                ),
                                                                            )
                                                                            .child(c.name.clone()),
                                                                    )
                                                                    .child(
                                                                        DropdownSelect::new(
                                                                            SharedString::from(
                                                                                format!(
                                                                                    "mcp-gr-{ag_id_row}-{cid}"
                                                                                ),
                                                                            ),
                                                                        )
                                                                        .sm()
                                                                        .locale(locale)
                                                                        .items(grant_opts),
                                                                    )
                                                            })),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("mcp-ag-rot", ag_id_row))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::RefreshCw)
                                                            .label(
                                                                McpMsg::RotateKeyButton.get(locale),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    let click_locale =
                                                                        this.app_state
                                                                            .read(cx)
                                                                            .locale();
                                                                    match this
                                                                        .services
                                                                        .store
                                                                        .rotate_mcp_agent_key(&aid_rot)
                                                                    {
                                                                        Ok(new_key) => {
                                                                            this.revealed_api_key = Some((
                                                                                aid_rot.clone(),
                                                                                new_key,
                                                                            ));
                                                                            this.status_msg = Some((
                                                                                true,
                                                                                format_agent_key_rotated(
                                                                                    &aid_rot,
                                                                                    click_locale,
                                                                                ),
                                                                            ));
                                                                            this.update_guide_text(
                                                                                window, cx,
                                                                            );
                                                                            cx.notify();
                                                                        }
                                                                        Err(e) => {
                                                                            this.status_msg =
                                                                                Some((false, e.message));
                                                                            cx.notify();
                                                                        }
                                                                    }
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("mcp-ag-more", ag_id_row),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip(
                                                            McpMsg::MoreActionsTooltip.get(locale),
                                                        )
                                                            .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let e3 = ent_menu.clone();
                                                                    let e4 = ent_menu.clone();
                                                                    let a1 = aid_menu.clone();
                                                                    let a2 = aid_menu.clone();
                                                                    let a3 = aid_menu.clone();
                                                                    let a4 = aid_menu.clone();
                                                                    menu.min_w(px(256.0))
                                                                        .item(
                                                                            PopupMenuItem::new(if en {
                                                                                McpMsg::MenuDisableAgent
                                                                                    .get(locale)
                                                                            } else {
                                                                                McpMsg::MenuEnableAgent
                                                                                    .get(locale)
                                                                            })
                                                                            .on_click(move |_, _, cx| {
                                                                                e1.update(cx, |this, cx| {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .update_mcp_agent_flags(
                                                                                            &a1, !en, allow_p,
                                                                                            allow_c,
                                                                                        );
                                                                                    this.reload_all(cx);
                                                                                });
                                                                            }),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if allow_p {
                                                                                    McpMsg::MenuDisableProduction
                                                                                        .get(locale)
                                                                                } else {
                                                                                    McpMsg::MenuEnableProduction
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(move |_, _, cx| {
                                                                                e2.update(cx, |this, cx| {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .update_mcp_agent_flags(
                                                                                            &a2, en, !allow_p,
                                                                                            allow_c,
                                                                                        );
                                                                                    this.reload_all(cx);
                                                                                });
                                                                            }),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if allow_c {
                                                                                    McpMsg::MenuDisableConnMgmt
                                                                                        .get(locale)
                                                                                } else {
                                                                                    McpMsg::MenuEnableConnMgmt
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(move |_, _, cx| {
                                                                                e3.update(cx, |this, cx| {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .update_mcp_agent_flags(
                                                                                            &a3, en, allow_p,
                                                                                            !allow_c,
                                                                                        );
                                                                                    this.reload_all(cx);
                                                                                });
                                                                            }),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                McpMsg::MenuDeleteAgent
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .danger()
                                                                            .on_click(move |_, _, cx| {
                                                                                e4.update(cx, |this, cx| {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .delete_mcp_agent(&a4);
                                                                                    this.reload_all(cx);
                                                                                });
                                                                            }),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }

    fn render_guides_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_txt = self.guide_editor.read(cx).value().to_string();
        let endpoint = self.live_mcp_endpoint_url(cx);
        let installed_count = self.detected_clients.iter().filter(|c| c.installed).count();
        let configured_count = self
            .detected_clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    McpClientConfigStatus::ConfiguredCurrent
                        | McpClientConfigStatus::ConfiguredStale(_)
                )
            })
            .count();
        let auto_config_hint = format_auto_config_hint(
            self.revealed_api_key.as_ref().map(|(aid, _)| aid.as_str()),
            locale,
        );
        let mono_font = cx.theme().mono_font_family.clone();

        let client_picker = div().w(px(280.0)).child(
            Select::new(&self.guide_kind_select)
                .id("mcp-guide-client-select")
                .small()
                .menu_width(px(280.0)),
        );

        let detected_rows = self
            .detected_clients
            .iter()
            .enumerate()
            .map(|(ix, client)| {
                let kind = client.kind;
                let path = client.config_path.clone();
                let path_display = path.display().to_string();
                let is_configured = matches!(
                    client.status,
                    McpClientConfigStatus::ConfiguredCurrent
                        | McpClientConfigStatus::ConfiguredStale(_)
                );
                let status_pill = match &client.status {
                    McpClientConfigStatus::ConfiguredCurrent => tinted_badge(
                        McpMsg::ClientStatusConfigured.get(locale),
                        tokens.success,
                        tokens,
                    ),
                    McpClientConfigStatus::ConfiguredStale(_) => tinted_badge(
                        McpMsg::ClientStatusStale.get(locale),
                        tokens.warning,
                        tokens,
                    ),
                    McpClientConfigStatus::InvalidConfig(_) => tinted_badge(
                        McpMsg::ClientStatusInvalid.get(locale),
                        tokens.danger,
                        tokens,
                    ),
                    McpClientConfigStatus::NotConfigured if client.installed => tinted_badge(
                        McpMsg::ClientStatusInstalledUnconfigured.get(locale),
                        tokens.primary,
                        tokens,
                    ),
                    McpClientConfigStatus::NotConfigured => {
                        neutral_badge(McpMsg::ClientStatusNotDetected.get(locale), tokens)
                    }
                };
                let subtitle = match &client.status {
                    McpClientConfigStatus::InvalidConfig(err) => {
                        format!("{path_display} · {err}")
                    }
                    McpClientConfigStatus::ConfiguredStale(old_url) if !old_url.is_empty() => {
                        format_client_stale_subtitle(&path_display, old_url, locale)
                    }
                    _ => match &client.detected_via {
                        Some(via) => format!("{path_display} · {via}"),
                        None => path_display.clone(),
                    },
                };
                let primary_btn_label = if is_configured {
                    McpMsg::UpdateConfigButton.get(locale)
                } else {
                    McpMsg::OneClickConfigButton.get(locale)
                };
                let path_install = path.clone();
                let path_uninstall = path;

                flat_row(tokens)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2XS))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(if client.installed {
                                                tokens.text
                                            } else {
                                                tokens.text_secondary
                                            }))
                                            .child(kind.label_for(locale)),
                                    )
                                    .child(mono_code_badge(kind.format_badge(), tokens))
                                    .child(status_pill),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .font_family(mono_font.clone())
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .flex_shrink_0()
                            .child(
                                zql_icon_button(("mcp-client-preview", ix), IconName::Code)
                                    .tooltip(McpMsg::PreviewSnippetTooltip.get(locale))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.guide_kind = kind;
                                        this.guide_kind_select.update(cx, |s, cx| {
                                            s.set_selected_value(&kind, window, cx);
                                        });
                                        this.update_guide_text(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .when(is_configured, |d| {
                                d.child(
                                    Button::new(("mcp-client-remove", ix))
                                        .ghost()
                                        .small()
                                        .icon(IconName::Trash)
                                        .label(McpMsg::RemoveButton.get(locale))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.one_click_uninstall_client(
                                                kind,
                                                path_uninstall.clone(),
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .child(
                                Button::new(("mcp-client-install", ix))
                                    .small()
                                    .icon(IconName::Plug)
                                    .label(primary_btn_label)
                                    .when(client.installed, |b| b.secondary())
                                    .when(!client.installed, |b| b.outline())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.one_click_configure_client(
                                            kind,
                                            path_install.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
            });

        div()
            .id("mcp-guides-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        section_card(tokens)
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(
                                                        McpMsg::DetectedClientsTitle.get(locale),
                                                    ),
                                            )
                                            .child(tinted_badge(
                                                format_installed_count(installed_count, locale),
                                                tokens.primary,
                                                tokens,
                                            ))
                                            .child(tinted_badge(
                                                format_configured_count(configured_count, locale),
                                                tokens.success,
                                                tokens,
                                            )),
                                    )
                                    .child(
                                        Button::new("mcp-redetect-clients")
                                            .outline()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(McpMsg::RedetectButton.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.refresh_detected_clients(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(auto_config_hint),
                            )
                            .child(div().flex().flex_col().children(detected_rows)),
                    )
                    .child(
                        settings_card(tokens)
                            .gap(px(SPACE_SM))
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .flex_wrap()
                                            .child(
                                                div()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(McpMsg::SnippetPreviewTitle.get(locale)),
                                            )
                                            .child(client_picker),
                                    )
                                    .child(
                                        Button::new("mcp-copy-guide")
                                            .primary()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label(McpMsg::CopySnippetButton.get(locale))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_txt.clone(),
                                                ));
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format_active_endpoint_hint(&endpoint, locale)),
                            )
                            .child(
                                div().w_full().h(px(230.0)).child(
                                    Editor::new(&self.guide_editor)
                                        .h_full()
                                        .bordered(true)
                                        .readonly(true),
                                ),
                            ),
                    ),
            )
    }
}

impl Render for McpPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let app_state = self.app_state.read(cx);
            (app_state.tokens(), app_state.locale())
        };
        let ent_tab = cx.entity();
        let sub_bar = SegmentedControl::new("mcp-sub-tab-ctrl").md().items(
            [
                (
                    McpSubTab::Settings,
                    McpMsg::SubTabSettings.get(locale).to_string(),
                ),
                (
                    McpSubTab::Agents,
                    format_sub_tab_agents(self.agents.len(), locale),
                ),
                (
                    McpSubTab::Guides,
                    McpMsg::SubTabGuides.get(locale).to_string(),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (tab, lbl))| {
                let ent = ent_tab.clone();
                SegmentedOption::new(("mcp-sub-tab", ix), lbl)
                    .selected(self.sub_tab == tab)
                    .on_select(move |window, cx| {
                        ent.update(cx, |this, cx| {
                            this.sub_tab = tab;
                            if tab == McpSubTab::Guides {
                                this.refresh_detected_clients(cx);
                                this.update_guide_text(window, cx);
                            }
                            cx.notify();
                        });
                    })
            }),
        );

        let content = match self.sub_tab {
            McpSubTab::Settings => self
                .render_settings_tab(&tokens, locale, cx)
                .into_any_element(),
            McpSubTab::Agents => self
                .render_agents_tab(&tokens, locale, cx)
                .into_any_element(),
            McpSubTab::Guides => self
                .render_guides_tab(&tokens, locale, cx)
                .into_any_element(),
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

    #[test]
    fn direct_agent_connection_grant_revokes_readonly_without_passing_through_write_or_full() {
        let initial = vec![(10, McpAccessLevel::ReadOnly), (20, McpAccessLevel::DataWrite)];

        // Direct revoke from ReadOnly -> None removes grant in one step (never escalates).
        let revoked = apply_agent_connection_grant(&initial, 10, None);
        assert_eq!(revoked, vec![(20, McpAccessLevel::DataWrite)]);

        // Direct jump from None -> Full sets Full without intermediate writes.
        let granted_full = apply_agent_connection_grant(&revoked, 30, Some(McpAccessLevel::Full));
        assert_eq!(
            granted_full,
            vec![
                (20, McpAccessLevel::DataWrite),
                (30, McpAccessLevel::Full),
            ]
        );

        // Direct downgrade from Full -> ReadOnly updates in-place.
        let downgraded =
            apply_agent_connection_grant(&granted_full, 30, Some(McpAccessLevel::ReadOnly));
        assert_eq!(
            downgraded,
            vec![
                (20, McpAccessLevel::DataWrite),
                (30, McpAccessLevel::ReadOnly),
            ]
        );
    }
}
