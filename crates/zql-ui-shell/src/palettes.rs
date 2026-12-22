use crate::{
    primitives::{
        OVERLAY_ROOT_PRIORITY, PanelEmpty, animate_modal_card, connection_avatar, kbd_chip,
        matched_text, object_type_badge, tinted_badge, window_overlay,
    },
    shortcuts::{ALL_SHORTCUT_DESCRIPTORS, CloseModal},
    state::{AppState, CatalogObjectItem, DocumentTab, DocumentTabId, WorkbenchEvent},
    theme::{
        CONTROL_SM, FONT_MD, FONT_SM, FOOTER_BAR_HEIGHT, ICON_MD, ICON_SM, ROW_LIST, SPACE_2XS,
        SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, TOOLBAR_HEIGHT, ThemeTokens,
    },
};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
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
use zql_core::{ManagementSection, SchemaObjectKind};
use zql_store::ObjectRef;

const PALETTE_WIDTH: f32 = 560.0;
const PALETTE_INPUT_HEIGHT: f32 = 40.0;
const PALETTE_TOP_OFFSET: f32 = 64.0;
const CMD_PALETTE_HEIGHT: f32 = 430.0;
const OBJ_SEARCH_HEIGHT: f32 = 450.0;

fn palette_footer_hint(key: &'static str, label: &'static str, tokens: &ThemeTokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_XS))
        .flex_shrink_0()
        .child(kbd_chip(key, tokens))
        .child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(label),
        )
}

fn object_kind_icon_and_color(
    kind: Option<SchemaObjectKind>,
    tokens: &ThemeTokens,
) -> (IconName, u32) {
    match kind {
        None => (IconName::Table2, tokens.object_table),
        Some(SchemaObjectKind::View) => (IconName::Eye, tokens.object_view),
        Some(SchemaObjectKind::MaterializedView) => (IconName::Eye, tokens.object_matview),
        Some(SchemaObjectKind::Function | SchemaObjectKind::Procedure) => {
            (IconName::Code, tokens.object_routine)
        }
        Some(SchemaObjectKind::Trigger) => (IconName::Zap, tokens.object_trigger),
        Some(SchemaObjectKind::Sequence) => (IconName::Hash, tokens.object_sequence),
    }
}

fn palette_command_accent(id: &str, tokens: &ThemeTokens) -> u32 {
    if id.starts_with("conn.switch.") {
        tokens.object_matview
    } else if id.starts_with("sql.tx.") {
        tokens.warning
    } else if id == "sql.explain" {
        tokens.object_trigger
    } else if id == "sql.new_cmd_window" {
        tokens.object_sequence
    } else if id.starts_with("sql.") {
        tokens.primary
    } else if id == "view.error_center" {
        tokens.danger
    } else if id.starts_with("mgmt.mcp") || id.starts_with("mgmt.audit") {
        tokens.object_routine
    } else if id.starts_with("mgmt.") {
        tokens.env_test
    } else {
        tokens.text_secondary
    }
}

/// Shortcut reference item rendered in the Command Palette's Shortcuts Guide view.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutGuideEntry {
    pub category: &'static str,
    pub label: &'static str,
    pub keys: &'static str,
}

pub const SHORTCUT_GUIDE_ENTRIES: &[ShortcutGuideEntry] = &[
    ShortcutGuideEntry { category: "SQL 编辑器", label: "执行选中文本或光标所在语句", keys: "⌘↵ / Ctrl+↵" },
    ShortcutGuideEntry { category: "SQL 编辑器", label: "执行整个 SQL 脚本", keys: "⌘⇧↵ / Ctrl+Shift+↵" },
    ShortcutGuideEntry { category: "SQL 编辑器", label: "格式化当前 SQL", keys: "⌘⇧F / Ctrl+Shift+F" },
    ShortcutGuideEntry { category: "SQL 编辑器", label: "触发智能补全浮层", keys: "Ctrl+Space" },
    ShortcutGuideEntry { category: "SQL 编辑器", label: "跳转到光标处对象定义", keys: "F12" },
    ShortcutGuideEntry { category: "SQL 编辑器", label: "保存 SQL 草稿 / 提交表编辑", keys: "⌘S / Ctrl+S" },
    ShortcutGuideEntry { category: "表数据编辑", label: "撤销上一步暂存修改", keys: "⌘Z / Ctrl+Z" },
    ShortcutGuideEntry { category: "表数据编辑", label: "重做暂存修改", keys: "⌘⇧Z / Ctrl+Shift+Z" },
    ShortcutGuideEntry { category: "工作台导航", label: "打开命令面板 / 快捷键说明", keys: "⌘K / Ctrl+K" },
    ShortcutGuideEntry { category: "工作台导航", label: "快速跳转数据库对象", keys: "⌘P / Ctrl+P" },
    ShortcutGuideEntry { category: "工作台导航", label: "展开 / 收起左侧资源浏览器", keys: "⌘B / Ctrl+B" },
    ShortcutGuideEntry { category: "工作台导航", label: "新建 SQL 查询标签页", keys: "Alt+N" },
    ShortcutGuideEntry { category: "工作台导航", label: "切换至第 1~9 个标签页", keys: "Alt+1 ~ Alt+9" },
    ShortcutGuideEntry { category: "工作台导航", label: "关闭当前标签页", keys: "⌘W / Ctrl+W" },
    ShortcutGuideEntry { category: "工作台导航", label: "关闭顶层弹窗或补全浮层", keys: "Esc" },
];

/// Build the full desktop workbench command catalog for `CommandPaletteModal`.
/// Note: Desktop mode is authless, so User Management / Access Control sections are intentionally omitted.
pub fn default_workbench_commands(has_connection: bool) -> Vec<PaletteCommand> {
    let need_conn = (!has_connection).then(|| "请先选择数据库连接".to_string());
    vec![
        // SQL 工作区
        PaletteCommand {
            id: "sql.new_tab".into(),
            title: "新建 SQL 查询标签页".into(),
            section: "SQL 工作区".into(),
            keywords: Some("new query sql tab 新建查询".into()),
            hint: Some("Alt+N".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.new_cmd_window".into(),
            title: "新建命令窗口".into(),
            section: "SQL 工作区".into(),
            keywords: Some("command console window terminal 命令窗口".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.execute".into(),
            title: "执行选中或光标所在当前语句".into(),
            section: "SQL 工作区".into(),
            keywords: Some("run execute current statement query 执行".into()),
            hint: Some("⌘↵".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.execute_script".into(),
            title: "执行全部 SQL 脚本".into(),
            section: "SQL 工作区".into(),
            keywords: Some("run all script batch 全部脚本".into()),
            hint: Some("⌘⇧↵".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.format".into(),
            title: "格式化 SQL".into(),
            section: "SQL 工作区".into(),
            keywords: Some("format beautify sql 格式化".into()),
            hint: Some("⌘⇧F".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.explain".into(),
            title: "查看执行计划 (EXPLAIN)".into(),
            section: "SQL 工作区".into(),
            keywords: Some("explain plan analyze 执行计划".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.goto_def".into(),
            title: "跳转到光标处对象定义".into(),
            section: "SQL 工作区".into(),
            keywords: Some("goto definition jump table 跳转定义".into()),
            hint: Some("F12".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.history".into(),
            title: "打开 SQL 执行历史与统计".into(),
            section: "SQL 工作区".into(),
            keywords: Some("history stats 历史统计".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.snippets".into(),
            title: "打开 SQL 片段库".into(),
            section: "SQL 工作区".into(),
            keywords: Some("snippets templates 片段模板".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.files".into(),
            title: "执行本地大 SQL 文件".into(),
            section: "SQL 工作区".into(),
            keywords: Some("sql file stream import 大文件".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.tx.begin".into(),
            title: "开始手动事务 (BEGIN)".into(),
            section: "SQL 事务".into(),
            keywords: Some("transaction begin manual 手动事务".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.tx.commit".into(),
            title: "提交当前手动事务 (COMMIT)".into(),
            section: "SQL 事务".into(),
            keywords: Some("transaction commit 提交事务".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "sql.tx.rollback".into(),
            title: "回滚当前手动事务 (ROLLBACK)".into(),
            section: "SQL 事务".into(),
            keywords: Some("transaction rollback 回滚事务".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        // 导航与视图
        PaletteCommand {
            id: "view.object_search".into(),
            title: "快速跳转数据库对象".into(),
            section: "导航与视图".into(),
            keywords: Some("search table view object 对象检索".into()),
            hint: Some("⌘P".into()),
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "view.toggle_explorer".into(),
            title: "切换左侧资源浏览器".into(),
            section: "导航与视图".into(),
            keywords: Some("sidebar explorer tree 侧栏".into()),
            hint: Some("⌘B".into()),
            disabled_reason: None,
        },
        PaletteCommand {
            id: "view.refresh_metadata".into(),
            title: "刷新当前连接元数据".into(),
            section: "导航与视图".into(),
            keywords: Some("refresh reload catalog metadata 刷新元数据".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "view.reopen_closed_tab".into(),
            title: "找回最近关闭的标签页".into(),
            section: "导航与视图".into(),
            keywords: Some("reopen closed tab restore 恢复标签".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "view.error_center".into(),
            title: "打开错误中心".into(),
            section: "导航与视图".into(),
            keywords: Some("errors logs diagnostics 错误中心".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "view.toggle_theme".into(),
            title: "切换浅色 / 深色主题".into(),
            section: "导航与视图".into(),
            keywords: Some("theme light dark 主题".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "view.shortcuts".into(),
            title: "查看快捷键说明书".into(),
            section: "导航与视图".into(),
            keywords: Some("shortcuts keybindings help 快捷键".into()),
            hint: Some("?".into()),
            disabled_reason: None,
        },
        // 桌面管理中心（全部 16 个桌面分区，不含用户管理/访问控制）
        PaletteCommand {
            id: "mgmt.connections".into(),
            title: "连接管理".into(),
            section: "管理中心".into(),
            keywords: Some("connections ssh driver 连接管理".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.backups".into(),
            title: "备份与恢复中心".into(),
            section: "管理中心".into(),
            keywords: Some("backup restore dump sftp ftp smb nfs 备份恢复".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.sessions".into(),
            title: "活动会话与锁链分析".into(),
            section: "管理中心".into(),
            keywords: Some("sessions locks deadlock kill 活动会话".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.server_info".into(),
            title: "服务器信息与能力诊断".into(),
            section: "管理中心".into(),
            keywords: Some("server info version capabilities 服务器信息".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.pool".into(),
            title: "连接池监控与配置".into(),
            section: "管理中心".into(),
            keywords: Some("pool idle active connections 连接池".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.schema_diff".into(),
            title: "结构对比 (Schema Diff)".into(),
            section: "管理中心".into(),
            keywords: Some("schema diff ddl compare 结构对比".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.schema_snapshots".into(),
            title: "结构快照与漂移".into(),
            section: "管理中心".into(),
            keywords: Some("schema snapshot drift timeline 结构快照".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.data_diff".into(),
            title: "数据对比 (Data Diff)".into(),
            section: "管理中心".into(),
            keywords: Some("data diff row compare pk hash 数据对比".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.schema_export".into(),
            title: "Schema 批量导出".into(),
            section: "管理中心".into(),
            keywords: Some("schema export ddl topo 批量导出".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.scheduled_exports".into(),
            title: "定时查询导出".into(),
            section: "管理中心".into(),
            keywords: Some("scheduled exports cron csv xlsx 定时导出".into()),
            hint: None,
            disabled_reason: need_conn.clone(),
        },
        PaletteCommand {
            id: "mgmt.data_transfer".into(),
            title: "跨连接数据传输".into(),
            section: "管理中心".into(),
            keywords: Some("data transfer cross connection 跨连接传输".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.migration".into(),
            title: "异构数据库迁移".into(),
            section: "管理中心".into(),
            keywords: Some("migration zqlpkg transfer 异构迁移".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.data_search".into(),
            title: "全库数据检索".into(),
            section: "管理中心".into(),
            keywords: Some("data search full database 全库检索".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.mcp".into(),
            title: "MCP Server 与 Agent 权限".into(),
            section: "管理中心".into(),
            keywords: Some("mcp ai agent token 外部集成".into()),
            hint: None,
            disabled_reason: None,
        },
        PaletteCommand {
            id: "mgmt.audit".into(),
            title: "审计日志与哈希链校验".into(),
            section: "管理中心".into(),
            keywords: Some("audit log chain verify 审计日志".into()),
            hint: None,
            disabled_reason: None,
        },
    ]
}

fn icon_for_palette_command(id: &str) -> IconName {
    if id.starts_with("conn.switch.") {
        IconName::Database
    } else if id.starts_with("sql.tx.") {
        IconName::Lock
    } else if id == "sql.execute" || id == "sql.execute_script" {
        IconName::Play
    } else if id == "sql.format" {
        IconName::Sparkles
    } else if id == "sql.explain" {
        IconName::Zap
    } else if id == "sql.history" {
        IconName::Clock
    } else if id == "sql.snippets" {
        IconName::BookOpen
    } else if id == "sql.new_cmd_window" {
        IconName::Terminal
    } else if id.starts_with("sql.") {
        IconName::FileCode
    } else if id == "view.object_search" {
        IconName::Search
    } else if id == "view.toggle_explorer" {
        IconName::PanelLeft
    } else if id == "view.refresh_metadata" {
        IconName::RefreshCw
    } else if id == "view.error_center" {
        IconName::CircleAlert
    } else if id == "view.toggle_theme" {
        IconName::Sun
    } else if id.starts_with("mgmt.connections") {
        IconName::Plug
    } else if id.starts_with("mgmt.backups") {
        IconName::HardDrive
    } else if id.starts_with("mgmt.mcp") || id.starts_with("mgmt.audit") {
        IconName::ShieldCheck
    } else if id.starts_with("mgmt.sessions") || id.starts_with("mgmt.pool") {
        IconName::Activity
    } else if id.starts_with("mgmt.") {
        IconName::SlidersHorizontal
    } else {
        IconName::ChevronRight
    }
}

/// Command Palette (`Ctrl/Cmd+K`) backed by `zql_core::command_palette` scoring & grouping,
/// with dynamic connection switching, keyboard auto-scroll, keyword match highlight, and Shortcuts Guide.
pub struct CommandPaletteModal {
    app_state: Entity<AppState>,
    query_input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    selected_idx: Option<usize>,
    show_shortcuts_guide: bool,
    was_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl CommandPaletteModal {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入命令名称、连接名或关键词..."));
        let input_sub = cx.subscribe_in(&query_input, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::Change => {
                    this.selected_idx = Some(0);
                    this.scroll_handle.scroll_to_item(0);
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
            scroll_handle: ScrollHandle::new(),
            selected_idx: Some(0),
            show_shortcuts_guide: false,
            was_open: false,
            _subscriptions: vec![input_sub, app_obs],
        }
    }

    fn all_commands(&self, cx: &Context<Self>) -> Vec<PaletteCommand> {
        let state = self.app_state.read(cx);
        let mut cmds = default_workbench_commands(state.active_connection_id.is_some());
        // Update dynamic disabled reason for reopen_closed_tab
        if state.closed_tabs.is_empty()
            && let Some(cmd) = cmds.iter_mut().find(|c| c.id == "view.reopen_closed_tab")
        {
            cmd.disabled_reason = Some("暂无最近关闭的标签页".into());
        }
        // Append dynamic connection-switch entries
        for conn in state.sorted_connections() {
            let is_active = state.active_connection_id == Some(conn.id);
            cmds.push(PaletteCommand {
                id: format!("conn.switch.{}", conn.id),
                title: format!(
                    "切换连接：{} ({})",
                    conn.name,
                    conn.db_type.label()
                ),
                section: "切换连接".into(),
                keywords: Some(format!("switch connection {} {}", conn.name, conn.db_type.code())),
                hint: is_active.then(|| "当前".into()),
                disabled_reason: None,
            });
        }
        cmds
    }

    fn filtered(&self, cx: &Context<Self>) -> Vec<ScoredCommand> {
        let state = self.app_state.read(cx);
        let cmds = self.all_commands(cx);
        let q = self.query_input.read(cx).value();
        filter_commands(&cmds, q.as_ref(), &state.recent_commands)
    }

    fn execute_selected(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.app_state.read(cx).command_palette_open || self.show_shortcuts_guide {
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
        if cmd_id == "view.shortcuts" {
            self.show_shortcuts_guide = true;
            cx.notify();
            return;
        }
        let id = cmd_id.to_string();
        self.app_state.update(cx, |s, cx| {
            s.command_palette_open = false;
            s.record_recent_command(id.clone(), cx);
            if let Some(raw_cid) = id.strip_prefix("conn.switch.")
                && let Ok(cid) = raw_cid.parse::<i64>()
            {
                s.select_connection(cid, cx);
                cx.emit(WorkbenchEvent::RestoreFocus);
                return;
            }
            match id.as_str() {
                "sql.new_tab" => {
                    if let Some(cid) = s.active_connection_id {
                        s.open_new_sql_tab(cid, None, None, None, cx);
                    }
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "view.object_search" => s.open_object_search(cx),
                "view.toggle_explorer" => {
                    s.toggle_explorer(cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "view.toggle_theme" => {
                    s.toggle_theme(cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "view.error_center" => {
                    s.open_notification_center(crate::state::NotificationTab::Errors, cx);
                }
                "view.reopen_closed_tab" => {
                    s.reopen_closed_tab(0, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.connections" => {
                    s.open_management(ManagementSection::Connections, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.backups" => {
                    s.open_management(ManagementSection::Backups, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.sessions" => {
                    s.open_management(ManagementSection::Sessions, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.server_info" => {
                    s.open_management(ManagementSection::ServerInfo, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.pool" => {
                    s.open_management(ManagementSection::Pool, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.schema_diff" => {
                    s.open_management(ManagementSection::SchemaDiff, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.schema_snapshots" => {
                    s.open_management(ManagementSection::SchemaSnapshots, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.data_diff" => {
                    s.open_management(ManagementSection::DataDiff, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.schema_export" => {
                    s.open_management(ManagementSection::SchemaExport, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.scheduled_exports" => {
                    s.open_management(ManagementSection::ScheduledExports, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.data_transfer" => {
                    s.open_management(ManagementSection::DataTransfer, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.migration" => {
                    s.open_management(ManagementSection::DatabaseMigration, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.data_search" => {
                    s.open_management(ManagementSection::DataSearch, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.mcp" => {
                    s.open_management(ManagementSection::Mcp, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                "mgmt.audit" => {
                    s.open_management(ManagementSection::Audit, cx);
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
                _ => {
                    cx.emit(WorkbenchEvent::ExecuteCommand(id));
                    cx.emit(WorkbenchEvent::RestoreFocus);
                }
            }
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.show_shortcuts_guide = false;
        self.app_state.update(cx, |s, cx| {
            s.command_palette_open = false;
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }

    fn render_shortcuts_guide(
        &self,
        tokens: &ThemeTokens,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let state = self.app_state.read(cx);
        let categories = ["SQL 编辑器", "表数据编辑", "工作台导航"];
        let mut body = div().flex().flex_col().gap(px(SPACE_LG)).p(px(SPACE_LG));
        for cat in categories {
            let entries: Vec<(&'static str, String)> = ALL_SHORTCUT_DESCRIPTORS
                .iter()
                .filter(|d| d.category == cat)
                .filter_map(|d| {
                    let display = state.effective_shortcut_display(d.id);
                    (!display.is_empty()).then_some((d.label, display))
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            let total = entries.len();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(SPACE_SM))
                            .pb(px(SPACE_XS))
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(cat),
                    )
                    .children(entries.into_iter().enumerate().map(|(ix, (label, keys))| {
                        let is_last = ix + 1 == total;
                        div()
                            .h(px(ROW_LIST))
                            .px(px(SPACE_SM))
                            .when(!is_last, |d| {
                                d.border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(FONT_MD))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(label),
                            )
                            .child(kbd_chip(keys, tokens))
                    })),
            );
        }
        div()
            .id("cmd-shortcuts-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(body)
            .into_any_element()
    }
}

impl Render for CommandPaletteModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens, recent_ids, conn_icons) = {
            let state = self.app_state.read(cx);
            let conn_icons = state
                .connections
                .iter()
                .map(|c| (c.id, (c.db_type, c.environment)))
                .collect::<std::collections::HashMap<_, _>>();
            (
                state.command_palette_open,
                state.tokens(),
                state.recent_commands.clone(),
                conn_icons,
            )
        };
        if !open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            self.show_shortcuts_guide = false;
            self.selected_idx = Some(0);
            self.query_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        }

        let query_str = self.query_input.read(cx).value().to_string();
        let content_view = if self.show_shortcuts_guide {
            self.render_shortcuts_guide(&tokens, cx)
        } else {
            let scored = self.filtered(cx);
            let groups = group_commands(&scored);
            let selected_id = self
                .selected_idx
                .and_then(|ix| scored.get(ix))
                .map(|s| s.command.id.clone());

            if scored.is_empty() {
                PanelEmpty::render(IconName::Search, "未找到匹配命令", None, &tokens)
                    .into_any_element()
            } else {
                let mut child_idx: usize = 0;
                let mut selected_child_idx: Option<usize> = None;
                let mut body = div()
                    .id("cmd-palette-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2XS))
                    .py(px(SPACE_XS));
                for grp in groups {
                    body = body.child(
                        div()
                            .px(px(SPACE_LG))
                            .pt(px(SPACE_MD))
                            .pb(px(SPACE_2XS))
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(grp.section),
                    );
                    child_idx += 1;
                    for sc in grp.commands {
                        let cmd = sc.command;
                        let disabled = cmd.disabled_reason.is_some();
                        let is_sel = selected_id.as_deref() == Some(cmd.id.as_str());
                        if is_sel {
                            selected_child_idx = Some(child_idx);
                        }
                        child_idx += 1;
                        let is_recent = recent_ids.iter().any(|r| r == &cmd.id);
                        let cid = cmd.id.clone();
                        let hover_bg = ThemeTokens::color(tokens.surface_hover);
                        let cmd_icon = icon_for_palette_command(&cmd.id);
                        let cmd_accent = palette_command_accent(&cmd.id, &tokens);
                        let switch_conn_meta = cmd
                            .id
                            .strip_prefix("conn.switch.")
                            .and_then(|s| s.parse::<i64>().ok())
                            .and_then(|id| conn_icons.get(&id).copied());
                        let leading_visual = match switch_conn_meta {
                            Some((dt, env)) => {
                                connection_avatar(Some(dt), Some(env), 18.0, &tokens)
                                    .into_any_element()
                            }
                            None => Icon::new(cmd_icon)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(if disabled {
                                    ThemeTokens::color(tokens.text_disabled)
                                } else if is_sel {
                                    ThemeTokens::color(cmd_accent)
                                } else {
                                    ThemeTokens::color_alpha(cmd_accent, 0.84)
                                })
                                .into_any_element(),
                        };
                        let sel_bg = ThemeTokens::color_alpha(
                            tokens.primary,
                            if tokens.mode.is_dark() { 0.16 } else { 0.09 },
                        );
                        let sel_border = ThemeTokens::color_alpha(
                            tokens.primary,
                            if tokens.mode.is_dark() { 0.30 } else { 0.18 },
                        );

                        let mut row = div()
                            .id(SharedString::from(format!("palette-cmd-{}", cmd.id)))
                            .relative()
                            .h(px(ROW_LIST))
                            .mx(px(SPACE_SM))
                            .px(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .bg(if is_sel && !disabled {
                                sel_bg
                            } else {
                                ThemeTokens::transparent()
                            })
                            .when(is_sel && !disabled, |d| {
                                d.border_1().border_color(sel_border).child(
                                    div()
                                        .absolute()
                                        .left(px(1.0))
                                        .top(px(SPACE_SM))
                                        .bottom(px(SPACE_SM))
                                        .w(px(2.0))
                                        .rounded(px(1.0))
                                        .bg(ThemeTokens::color(tokens.primary)),
                                )
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .when(!disabled, |d| {
                                let press_bg = ThemeTokens::color(tokens.surface_active);
                                d.cursor_pointer()
                                    .hover(move |s| if is_sel { s } else { s.bg(hover_bg) })
                                    .active(move |s| if is_sel { s } else { s.bg(press_bg) })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.run_command(&cid, cx);
                                    }))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(leading_visual)
                                    .child(matched_text(
                                        &cmd.title,
                                        &query_str,
                                        if disabled {
                                            tokens.text_disabled
                                        } else {
                                            tokens.text
                                        },
                                        &tokens,
                                        FONT_MD,
                                        is_sel && !disabled,
                                    ))
                                    .children(
                                        is_recent
                                            .then(|| tinted_badge("最近", tokens.primary, &tokens)),
                                    ),
                            );

                        if let Some(reason) = cmd.disabled_reason {
                            row = row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child(reason),
                            );
                        } else if let Some(hint) = cmd.hint {
                            row = row.child(kbd_chip(hint, &tokens));
                        }
                        body = body.child(row);
                    }
                }
                if let Some(sel_pos) = selected_child_idx {
                    self.scroll_handle.scroll_to_item(sel_pos);
                }
                body.into_any_element()
            }
        };

        let backdrop = div()
            .id("cmd-palette-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .bg(tokens.overlay_scrim())
            .flex()
            .justify_center()
            .pt(px(PALETTE_TOP_OFFSET))
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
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
            .child(animate_modal_card(
                "cmd-palette-anim",
                div()
                    .id("cmd-palette-card")
                    .w(px(PALETTE_WIDTH))
                    .h(px(CMD_PALETTE_HEIGHT))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(PALETTE_INPUT_HEIGHT))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_MD))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(ICON_MD))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.primary)),
                            )
                            .child(
                                div().flex_1().min_w_0().overflow_hidden().child(
                                    Input::new(&self.query_input)
                                        .appearance(false)
                                        .cleanable(true),
                                ),
                            )
                            .child(
                                Button::new("cmd-palette-toggle-shortcuts")
                                    .ghost()
                                    .small()
                                    .label(if self.show_shortcuts_guide {
                                        "返回命令"
                                    } else {
                                        "快捷键"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_shortcuts_guide = !this.show_shortcuts_guide;
                                        if !this.show_shortcuts_guide {
                                            this.query_input.update(cx, |i, cx| i.focus(window, cx));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(kbd_chip("Esc", &tokens)),
                    )
                    .child(content_view)
                    .child(
                        div()
                            .h(px(FOOTER_BAR_HEIGHT))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_LG))
                                    .child(palette_footer_hint("↑↓", "选择", &tokens))
                                    .child(palette_footer_hint("↵", "执行", &tokens))
                                    .child(palette_footer_hint("Esc", "关闭", &tokens)),
                            )
                            .child(palette_footer_hint("⌘P", "对象检索", &tokens)),
                    ),
            ));

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectSearchKindFilter {
    All,
    Tables,
    Views,
    Routines,
}

/// Object Search Palette (`Ctrl/Cmd+P`) for instant cross-type DB object jumping (Data / Structure / Source).
pub struct ObjectSearchModal {
    app_state: Entity<AppState>,
    query_input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    kind_filter: ObjectSearchKindFilter,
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
                    this.scroll_handle.scroll_to_item(0);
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
            scroll_handle: ScrollHandle::new(),
            kind_filter: ObjectSearchKindFilter::All,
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
                let kind_ok = match self.kind_filter {
                    ObjectSearchKindFilter::All => true,
                    ObjectSearchKindFilter::Tables => item.kind.is_none(),
                    ObjectSearchKindFilter::Views => matches!(
                        item.kind,
                        Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView)
                    ),
                    ObjectSearchKindFilter::Routines => matches!(
                        item.kind,
                        Some(
                            SchemaObjectKind::Function
                                | SchemaObjectKind::Procedure
                                | SchemaObjectKind::Trigger
                                | SchemaObjectKind::Sequence
                        )
                    ),
                };
                kind_ok
                    && (q.is_empty()
                        || item.name.to_lowercase().contains(&q)
                        || item.object_type.to_lowercase().contains(&q)
                        || item
                            .comment
                            .as_deref()
                            .is_some_and(|c| c.to_lowercase().contains(&q)))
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
            cx.emit(WorkbenchEvent::RestoreFocus);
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
            cx.emit(WorkbenchEvent::RestoreFocus);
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
            self.kind_filter = ObjectSearchKindFilter::All;
            self.scroll_handle.scroll_to_item(0);
            self.query_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
        }

        let query_str = self.query_input.read(cx).value().to_string();
        let items = self.matches(cx);
        if self.selected_idx >= items.len() {
            self.selected_idx = 0;
        }
        if !items.is_empty() {
            self.scroll_handle.scroll_to_item(self.selected_idx);
        }

        let list_body = if items.is_empty() {
            PanelEmpty::render(IconName::Search, "未找到匹配对象", None, &tokens).into_any_element()
        } else {
            div()
                .id("obj-search-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .flex()
                .flex_col()
                .gap(px(SPACE_2XS))
                .py(px(SPACE_XS))
                .children(items.iter().enumerate().map(|(ix, item)| {
                    let is_sel = ix == self.selected_idx;
                    let it_open = item.clone();
                    let it_struct = item.clone();
                    let hover_bg = ThemeTokens::color(tokens.surface_hover);
                    let (obj_icon, obj_color) = object_kind_icon_and_color(item.kind, &tokens);
                    let sel_bg = ThemeTokens::color_alpha(
                        tokens.primary,
                        if tokens.mode.is_dark() { 0.16 } else { 0.09 },
                    );
                    let sel_border = ThemeTokens::color_alpha(
                        tokens.primary,
                        if tokens.mode.is_dark() { 0.30 } else { 0.18 },
                    );

                    div()
                        .id(("obj-search-row", ix))
                        .relative()
                        .h(px(ROW_LIST))
                        .mx(px(SPACE_SM))
                        .px(px(SPACE_MD))
                        .rounded(ThemeTokens::radius_md())
                        .bg(if is_sel {
                            sel_bg
                        } else {
                            ThemeTokens::transparent()
                        })
                        .when(is_sel, |d| {
                            d.border_1().border_color(sel_border).child(
                                div()
                                    .absolute()
                                    .left(px(1.0))
                                    .top(px(SPACE_SM))
                                    .bottom(px(SPACE_SM))
                                    .w(px(2.0))
                                    .rounded(px(1.0))
                                    .bg(ThemeTokens::color(tokens.primary)),
                            )
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .cursor_pointer()
                        .hover(move |s| if is_sel { s } else { s.bg(hover_bg) })
                        .active({
                            let press_bg = ThemeTokens::color(tokens.surface_active);
                            move |s| if is_sel { s } else { s.bg(press_bg) }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_item(&it_open, false, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    Icon::new(obj_icon)
                                        .size(px(ICON_SM))
                                        .flex_shrink_0()
                                        .text_color(ThemeTokens::color(obj_color)),
                                )
                                .child(matched_text(
                                    &item.name,
                                    &query_str,
                                    tokens.text,
                                    &tokens,
                                    FONT_MD,
                                    is_sel,
                                ))
                                .children(item.comment.clone().map(|c| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(c)
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .flex_shrink_0()
                                .child(object_type_badge(
                                    item.kind,
                                    item.object_type.clone(),
                                    &tokens,
                                ))
                                .child(
                                    Button::new(("obj-search-struct", ix))
                                        .ghost()
                                        .small()
                                        .label(if item.kind.is_some() { "源码" } else { "结构" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_item(&it_struct, true, cx);
                                        })),
                                ),
                        )
                }))
                .into_any_element()
        };

        let filter_pill = |id: &'static str,
                           label: &'static str,
                           kind: ObjectSearchKindFilter,
                           active: bool,
                           tokens: &ThemeTokens,
                           cx: &mut Context<Self>| {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            let (_, active_bg, active_border) = tokens.badge_tint(tokens.primary);
            div()
                .id(SharedString::from(id))
                .h(px(CONTROL_SM))
                .px(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(if active {
                    active_bg
                } else {
                    ThemeTokens::transparent()
                })
                .when(active, |d| d.border_1().border_color(active_border))
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .font_weight(if active {
                    gpui_kit::FontWeight::MEDIUM
                } else {
                    gpui_kit::FontWeight::NORMAL
                })
                .text_color(ThemeTokens::color(if active {
                    tokens.primary
                } else {
                    tokens.text_secondary
                }))
                .cursor_pointer()
                .hover(move |s| if active { s } else { s.bg(hover_bg) })
                .active({
                    let press_bg = ThemeTokens::color(tokens.surface_active);
                    move |s| if active { s } else { s.bg(press_bg) }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind_filter = kind;
                    this.selected_idx = 0;
                    cx.notify();
                }))
                .child(label)
        };

        let filter_strip = div()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_LG))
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
                    .gap(px(SPACE_XS))
                    .child(filter_pill(
                        "obj-filter-all",
                        "全部",
                        ObjectSearchKindFilter::All,
                        self.kind_filter == ObjectSearchKindFilter::All,
                        &tokens,
                        cx,
                    ))
                    .child(filter_pill(
                        "obj-filter-tables",
                        "表",
                        ObjectSearchKindFilter::Tables,
                        self.kind_filter == ObjectSearchKindFilter::Tables,
                        &tokens,
                        cx,
                    ))
                    .child(filter_pill(
                        "obj-filter-views",
                        "视图",
                        ObjectSearchKindFilter::Views,
                        self.kind_filter == ObjectSearchKindFilter::Views,
                        &tokens,
                        cx,
                    ))
                    .child(filter_pill(
                        "obj-filter-routines",
                        "过程/函数",
                        ObjectSearchKindFilter::Routines,
                        self.kind_filter == ObjectSearchKindFilter::Routines,
                        &tokens,
                        cx,
                    )),
            )
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .flex_shrink_0()
                    .child(format!("{} 项", items.len())),
            );

        let backdrop = div()
            .id("obj-search-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .bg(tokens.overlay_scrim())
            .flex()
            .justify_center()
            .pt(px(PALETTE_TOP_OFFSET))
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let len = this.matches(cx).len();
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close(cx);
                    }
                    "enter" if ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control => {
                        cx.stop_propagation();
                        this.open_selected(true, cx);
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
            .child(animate_modal_card(
                "obj-search-anim",
                div()
                    .id("obj-search-card")
                    .w(px(PALETTE_WIDTH))
                    .h(px(OBJ_SEARCH_HEIGHT))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(PALETTE_INPUT_HEIGHT))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_MD))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(ICON_MD))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.primary)),
                            )
                            .child(
                                div().flex_1().min_w_0().overflow_hidden().child(
                                    Input::new(&self.query_input)
                                        .appearance(false)
                                        .cleanable(true),
                                ),
                            )
                            .child(kbd_chip("Esc", &tokens)),
                    )
                    .child(filter_strip)
                    .child(list_body)
                    .child(
                        div()
                            .h(px(FOOTER_BAR_HEIGHT))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_LG))
                                    .child(palette_footer_hint("↑↓", "选择", &tokens))
                                    .child(palette_footer_hint("↵", "打开", &tokens))
                                    .child(palette_footer_hint("⌘↵", "结构/源码", &tokens)),
                            )
                            .child(palette_footer_hint("Esc", "关闭", &tokens)),
                    ),
            ));

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}
