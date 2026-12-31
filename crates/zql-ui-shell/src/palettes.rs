use crate::{
    i18n::{
        PaletteMsg, ShortcutCategory, ShortcutMsg,
        explorer::format_table_structure_tab_title,
        palettes::{
            format_object_count, format_switch_conn_keywords, format_switch_conn_title,
            palette_command_keywords,
        },
    },
    overlays::{clamp_modal_height, clamp_modal_width, guard_overlay_backdrop},
    primitives::{
        OVERLAY_ROOT_PRIORITY, PanelEmpty, animate_modal_card, connection_avatar, kbd_chip,
        matched_text, object_type_badge, selection_rail, tinted_badge, window_overlay,
    },
    select::{DropdownOption, DropdownSelect, DropdownTone},
    shortcuts::{
        ALL_SHORTCUT_DESCRIPTORS, ExecuteSql, OpenCommandPalette, OpenObjectSearch,
        shortcut_descriptor,
    },
    state::{
        AppState, CatalogObjectItem, DocumentTab, DocumentTabId, SchemaCatalog, WorkbenchEvent,
    },
    theme::{
        FONT_MD, FONT_SM, FOOTER_BAR_HEIGHT, ICON_MD, ICON_SM, ROW_LIST, SPACE_2XS, SPACE_LG,
        SPACE_MD, SPACE_SM, SPACE_XS, TOOLBAR_HEIGHT, ThemeTokens,
    },
};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;
use zql_core::command_palette::{
    CommandGroup, PaletteCommand, ScoredCommand, filter_commands, group_commands,
    move_command_selection,
};

/// Group scored commands by section and return both the visual section groups and the exact
/// top-to-bottom flat visual order used by ↑/↓ keyboard navigation and Enter execution.
pub(crate) fn grouped_display_commands(
    scored: &[ScoredCommand],
) -> (Vec<CommandGroup>, Vec<ScoredCommand>) {
    let groups = group_commands(scored);
    let mut visual_flat = Vec::with_capacity(scored.len());
    for grp in &groups {
        visual_flat.extend(grp.commands.iter().cloned());
    }
    (groups, visual_flat)
}
use zql_core::i18n::{Locale, current_locale};
use zql_core::{ManagementSection, SchemaObjectKind};
use zql_store::ObjectRef;

const PALETTE_WIDTH: f32 = 560.0;
const PALETTE_INPUT_HEIGHT: f32 = 40.0;
const PALETTE_TOP_OFFSET: f32 = 64.0;
const CMD_PALETTE_HEIGHT: f32 = 430.0;
const OBJ_SEARCH_HEIGHT: f32 = 450.0;

fn palette_footer_hint(
    key: impl Into<SharedString>,
    label: &'static str,
    tokens: &ThemeTokens,
) -> Div {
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

const fn guide_entry(
    category: ShortcutCategory,
    label: ShortcutMsg,
    keys: &'static str,
    locale: Locale,
) -> ShortcutGuideEntry {
    ShortcutGuideEntry {
        category: category.label_for(locale),
        label: label.get(locale),
        keys,
    }
}

const SHORTCUT_GUIDE_SPEC: &[(ShortcutCategory, ShortcutMsg, &str)] = &[
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecute,
        "⌘↵ / Ctrl+↵",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecuteScript,
        "⌘⇧↵ / Ctrl+Shift+↵",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFormat,
        "⌘⇧F / Ctrl+Shift+F",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleComment,
        "⌘/ / Ctrl+/",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleBlockComment,
        "⌥⇧A / Alt+Shift+A",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFind,
        "⌘F / Ctrl+F",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFindReplace,
        "⌥⌘F / Ctrl+H",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDuplicateLine,
        "⇧⌘D / Ctrl+Shift+D",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDeleteLine,
        "⇧⌘K / Ctrl+Shift+K",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineUp,
        "⌥↑ / Alt+Up",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineDown,
        "⌥↓ / Alt+Down",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlJoinLines,
        "⌃⇧J / Ctrl+Shift+J",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleCase,
        "⇧⌘U / Ctrl+Shift+U",
    ),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlCompletion,
        "Ctrl+Space",
    ),
    (ShortcutCategory::SqlEditor, ShortcutMsg::SqlGotoDef, "F12"),
    (
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlSave,
        "⌘S / Ctrl+S",
    ),
    (
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableUndo,
        "⌘Z / Ctrl+Z",
    ),
    (
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableRedo,
        "⌘⇧Z / Ctrl+Shift+Z",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCommandPaletteGuide,
        "⌘K / Ctrl+K",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewObjectSearch,
        "⌘P / Ctrl+P",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewToggleExplorer,
        "⌘B / Ctrl+B",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewNewSqlTab,
        "Alt+N",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTabRangeGuide,
        "Alt+1 ~ Alt+9",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseTab,
        "⌘W / Ctrl+W",
    ),
    (
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseModal,
        "Esc",
    ),
];

pub const SHORTCUT_GUIDE_ENTRIES: &[ShortcutGuideEntry] = &[
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecute,
        "⌘↵ / Ctrl+↵",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecuteScript,
        "⌘⇧↵ / Ctrl+Shift+↵",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFormat,
        "⌘⇧F / Ctrl+Shift+F",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleComment,
        "⌘/ / Ctrl+/",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleBlockComment,
        "⌥⇧A / Alt+Shift+A",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFind,
        "⌘F / Ctrl+F",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFindReplace,
        "⌥⌘F / Ctrl+H",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDuplicateLine,
        "⇧⌘D / Ctrl+Shift+D",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDeleteLine,
        "⇧⌘K / Ctrl+Shift+K",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineUp,
        "⌥↑ / Alt+Up",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineDown,
        "⌥↓ / Alt+Down",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlJoinLines,
        "⌃⇧J / Ctrl+Shift+J",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleCase,
        "⇧⌘U / Ctrl+Shift+U",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlCompletion,
        "Ctrl+Space",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlGotoDef,
        "F12",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlSave,
        "⌘S / Ctrl+S",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableUndo,
        "⌘Z / Ctrl+Z",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableRedo,
        "⌘⇧Z / Ctrl+Shift+Z",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCommandPaletteGuide,
        "⌘K / Ctrl+K",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewObjectSearch,
        "⌘P / Ctrl+P",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewToggleExplorer,
        "⌘B / Ctrl+B",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewNewSqlTab,
        "Alt+N",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTabRangeGuide,
        "Alt+1 ~ Alt+9",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseTab,
        "⌘W / Ctrl+W",
        Locale::ZhCn,
    ),
    guide_entry(
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseModal,
        "Esc",
        Locale::ZhCn,
    ),
];

/// Return localized shortcut guide entries for `locale`.
pub fn shortcut_guide_entries_for(locale: Locale) -> Vec<ShortcutGuideEntry> {
    SHORTCUT_GUIDE_SPEC
        .iter()
        .map(|&(cat, msg, keys)| guide_entry(cat, msg, keys, locale))
        .collect()
}

/// Return localized shortcut guide entries for [`current_locale`].
pub fn shortcut_guide_entries() -> Vec<ShortcutGuideEntry> {
    shortcut_guide_entries_for(current_locale())
}

/// Build the full desktop workbench command catalog for `CommandPaletteModal` in `locale`.
/// Every command preserves bilingual/trilingual search keywords across all UI locales.
/// Note: Desktop mode is authless, so User Management / Access Control sections are intentionally omitted.
pub fn default_workbench_commands_for(has_connection: bool, locale: Locale) -> Vec<PaletteCommand> {
    let need_conn = (!has_connection).then(|| PaletteMsg::NeedConnection.get(locale).to_string());
    let mk = |id: &'static str,
              title: PaletteMsg,
              section: PaletteMsg,
              hint: Option<&'static str>,
              requires_conn: bool| PaletteCommand {
        id: id.into(),
        title: title.get(locale).into(),
        section: section.get(locale).into(),
        keywords: Some(palette_command_keywords(id).into()),
        hint: hint.map(str::to_string),
        disabled_reason: if requires_conn {
            need_conn.clone()
        } else {
            None
        },
    };
    vec![
        // SQL Workspace
        mk(
            "sql.new_tab",
            PaletteMsg::CmdSqlNewTab,
            PaletteMsg::SecSqlWorkspace,
            Some("Alt+N"),
            true,
        ),
        mk(
            "sql.new_cmd_window",
            PaletteMsg::CmdSqlNewCmdWindow,
            PaletteMsg::SecSqlWorkspace,
            None,
            true,
        ),
        mk(
            "sql.execute",
            PaletteMsg::CmdSqlExecute,
            PaletteMsg::SecSqlWorkspace,
            Some("⌘↵"),
            true,
        ),
        mk(
            "sql.execute_script",
            PaletteMsg::CmdSqlExecuteScript,
            PaletteMsg::SecSqlWorkspace,
            Some("⌘⇧↵"),
            true,
        ),
        mk(
            "sql.format",
            PaletteMsg::CmdSqlFormat,
            PaletteMsg::SecSqlWorkspace,
            Some("⌘⇧F"),
            true,
        ),
        mk(
            "sql.toggle_comment",
            PaletteMsg::CmdSqlToggleComment,
            PaletteMsg::SecSqlWorkspace,
            Some("⌘/"),
            true,
        ),
        mk(
            "sql.toggle_block_comment",
            PaletteMsg::CmdSqlToggleBlockComment,
            PaletteMsg::SecSqlWorkspace,
            Some("⌥⇧A"),
            true,
        ),
        mk(
            "sql.find",
            PaletteMsg::CmdSqlFind,
            PaletteMsg::SecSqlWorkspace,
            Some("⌘F"),
            true,
        ),
        mk(
            "sql.find_replace",
            PaletteMsg::CmdSqlFindReplace,
            PaletteMsg::SecSqlWorkspace,
            Some("⌥⌘F"),
            true,
        ),
        mk(
            "sql.duplicate_line",
            PaletteMsg::CmdSqlDuplicateLine,
            PaletteMsg::SecSqlWorkspace,
            Some("⇧⌘D"),
            true,
        ),
        mk(
            "sql.delete_line",
            PaletteMsg::CmdSqlDeleteLine,
            PaletteMsg::SecSqlWorkspace,
            Some("⇧⌘K"),
            true,
        ),
        mk(
            "sql.move_line_up",
            PaletteMsg::CmdSqlMoveLineUp,
            PaletteMsg::SecSqlWorkspace,
            Some("⌥↑"),
            true,
        ),
        mk(
            "sql.move_line_down",
            PaletteMsg::CmdSqlMoveLineDown,
            PaletteMsg::SecSqlWorkspace,
            Some("⌥↓"),
            true,
        ),
        mk(
            "sql.join_lines",
            PaletteMsg::CmdSqlJoinLines,
            PaletteMsg::SecSqlWorkspace,
            Some("⌃⇧J"),
            true,
        ),
        mk(
            "sql.toggle_case",
            PaletteMsg::CmdSqlToggleCase,
            PaletteMsg::SecSqlWorkspace,
            Some("⇧⌘U"),
            true,
        ),
        mk(
            "sql.explain",
            PaletteMsg::CmdSqlExplain,
            PaletteMsg::SecSqlWorkspace,
            None,
            true,
        ),
        mk(
            "sql.goto_def",
            PaletteMsg::CmdSqlGotoDef,
            PaletteMsg::SecSqlWorkspace,
            Some("F12"),
            true,
        ),
        mk(
            "sql.history",
            PaletteMsg::CmdSqlHistory,
            PaletteMsg::SecSqlWorkspace,
            None,
            true,
        ),
        mk(
            "sql.snippets",
            PaletteMsg::CmdSqlSnippets,
            PaletteMsg::SecSqlWorkspace,
            None,
            true,
        ),
        mk(
            "sql.files",
            PaletteMsg::CmdSqlFiles,
            PaletteMsg::SecSqlWorkspace,
            None,
            true,
        ),
        // SQL Transaction
        mk(
            "sql.tx.begin",
            PaletteMsg::CmdSqlTxBegin,
            PaletteMsg::SecSqlTransaction,
            None,
            true,
        ),
        mk(
            "sql.tx.commit",
            PaletteMsg::CmdSqlTxCommit,
            PaletteMsg::SecSqlTransaction,
            None,
            true,
        ),
        mk(
            "sql.tx.rollback",
            PaletteMsg::CmdSqlTxRollback,
            PaletteMsg::SecSqlTransaction,
            None,
            true,
        ),
        // Navigation & View
        mk(
            "view.object_search",
            PaletteMsg::CmdViewObjectSearch,
            PaletteMsg::SecNavigationView,
            Some("⌘P"),
            true,
        ),
        mk(
            "view.toggle_explorer",
            PaletteMsg::CmdViewToggleExplorer,
            PaletteMsg::SecNavigationView,
            Some("⌘B"),
            false,
        ),
        mk(
            "view.refresh_metadata",
            PaletteMsg::CmdViewRefreshMetadata,
            PaletteMsg::SecNavigationView,
            None,
            true,
        ),
        mk(
            "view.reopen_closed_tab",
            PaletteMsg::CmdViewReopenClosedTab,
            PaletteMsg::SecNavigationView,
            None,
            false,
        ),
        mk(
            "view.error_center",
            PaletteMsg::CmdViewErrorCenter,
            PaletteMsg::SecNavigationView,
            None,
            false,
        ),
        mk(
            "view.toggle_theme",
            PaletteMsg::CmdViewToggleTheme,
            PaletteMsg::SecNavigationView,
            None,
            false,
        ),
        mk(
            "view.shortcuts",
            PaletteMsg::CmdViewShortcuts,
            PaletteMsg::SecNavigationView,
            Some("?"),
            false,
        ),
        // Desktop Management Tools (all desktop sections, excluding Users / Access)
        mk(
            "mgmt.connections",
            PaletteMsg::CmdMgmtConnections,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.backups",
            PaletteMsg::CmdMgmtBackups,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.sessions",
            PaletteMsg::CmdMgmtSessions,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.server_info",
            PaletteMsg::CmdMgmtServerInfo,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.pool",
            PaletteMsg::CmdMgmtPool,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.schema_diff",
            PaletteMsg::CmdMgmtSchemaDiff,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.schema_snapshots",
            PaletteMsg::CmdMgmtSchemaSnapshots,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.data_diff",
            PaletteMsg::CmdMgmtDataDiff,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.schema_export",
            PaletteMsg::CmdMgmtSchemaExport,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.scheduled_exports",
            PaletteMsg::CmdMgmtScheduledExports,
            PaletteMsg::SecManagement,
            None,
            true,
        ),
        mk(
            "mgmt.data_transfer",
            PaletteMsg::CmdMgmtDataTransfer,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.migration",
            PaletteMsg::CmdMgmtMigration,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.data_search",
            PaletteMsg::CmdMgmtDataSearch,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.mcp",
            PaletteMsg::CmdMgmtMcp,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
        mk(
            "mgmt.audit",
            PaletteMsg::CmdMgmtAudit,
            PaletteMsg::SecManagement,
            None,
            false,
        ),
    ]
}

/// Build the full desktop workbench command catalog using [`current_locale`].
pub fn default_workbench_commands(has_connection: bool) -> Vec<PaletteCommand> {
    default_workbench_commands_for(has_connection, current_locale())
}

fn icon_for_palette_command(id: &str) -> IconName {
    if id.starts_with("conn.switch.") {
        IconName::Database
    } else if id.starts_with("sql.tx.") {
        IconName::Lock
    } else if id == "sql.execute" || id == "sql.execute_script" {
        IconName::Play
    } else if id == "sql.format" {
        IconName::TextAlignStart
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
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let query_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(PaletteMsg::CommandPlaceholder.get(initial_locale))
        });
        let input_sub = cx.subscribe_in(
            &query_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let (_, visual_flat) = this.filtered_grouped(cx);
                    this.selected_idx = move_command_selection(None, 1, &visual_flat);
                    this.scroll_handle.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.execute_selected(window, cx);
                }
                _ => {}
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.query_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            PaletteMsg::CommandPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            query_input,
            scroll_handle: ScrollHandle::new(),
            selected_idx: Some(0),
            show_shortcuts_guide: false,
            was_open: false,
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    fn all_commands(&self, cx: &Context<Self>) -> Vec<PaletteCommand> {
        let state = self.app_state.read(cx);
        let locale = state.locale();
        let mut cmds = default_workbench_commands_for(state.active_connection_id.is_some(), locale);
        // Keycaps must show the effective binding (custom overrides, platform modifiers).
        for cmd in &mut cmds {
            let shortcut_id = match cmd.id.as_str() {
                "sql.new_tab" => "view.new_sql_tab",
                other => other,
            };
            if shortcut_descriptor(shortcut_id).is_some() {
                let keys = state.effective_shortcut_display(shortcut_id);
                cmd.hint = (!keys.is_empty()).then_some(keys);
            }
        }
        // Update dynamic disabled reason for reopen_closed_tab
        if state.closed_tabs.is_empty()
            && let Some(cmd) = cmds.iter_mut().find(|c| c.id == "view.reopen_closed_tab")
        {
            cmd.disabled_reason = Some(PaletteMsg::NoClosedTabs.get(locale).into());
        }
        // Append dynamic connection-switch entries
        for conn in state.sorted_connections() {
            let is_active = state.active_connection_id == Some(conn.id);
            cmds.push(PaletteCommand {
                id: format!("conn.switch.{}", conn.id),
                title: format_switch_conn_title(&conn.name, conn.db_type.label_for(locale), locale),
                section: PaletteMsg::SecSwitchConnection.get(locale).into(),
                keywords: Some(format_switch_conn_keywords(&conn.name, conn.db_type.code())),
                hint: is_active.then(|| PaletteMsg::CurrentHint.get(locale).into()),
                disabled_reason: None,
            });
        }
        cmds
    }

    fn filtered_grouped(&self, cx: &Context<Self>) -> (Vec<CommandGroup>, Vec<ScoredCommand>) {
        let state = self.app_state.read(cx);
        let cmds = self.all_commands(cx);
        let q = self.query_input.read(cx).value();
        let scored = filter_commands(&cmds, q.as_ref(), &state.recent_commands);
        grouped_display_commands(&scored)
    }

    fn execute_selected(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.app_state.read(cx).command_palette_open || self.show_shortcuts_guide {
            return;
        }
        let (_, visual_flat) = self.filtered_grouped(cx);
        let idx = self
            .selected_idx
            .filter(|&i| {
                visual_flat
                    .get(i)
                    .is_some_and(|s| s.command.disabled_reason.is_none())
            })
            .or_else(|| move_command_selection(None, 1, &visual_flat));
        if let Some(idx) = idx
            && let Some(sc) = visual_flat.get(idx)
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
        let locale = state.locale();
        let mut body = div().flex().flex_col().gap(px(SPACE_LG)).p(px(SPACE_LG));
        for cat in ShortcutCategory::ALL {
            let entries: Vec<(&'static str, String)> = ALL_SHORTCUT_DESCRIPTORS
                .iter()
                .filter(|d| d.category_kind == cat)
                .filter_map(|d| {
                    let display = state.effective_shortcut_display(d.id);
                    (!display.is_empty()).then_some((d.label_for(locale), display))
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
                            .child(cat.label_for(locale)),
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
        if !self.app_state.read(cx).command_palette_open {
            self.was_open = false;
            return div().into_any_element();
        }
        let (tokens, locale, recent_ids, conn_icons, object_search_sc) = {
            let state = self.app_state.read(cx);
            let conn_icons = state
                .connections
                .iter()
                .map(|c| (c.id, (c.db_type, c.environment)))
                .collect::<std::collections::HashMap<_, _>>();
            (
                state.tokens(),
                state.locale(),
                state.recent_commands.clone(),
                conn_icons,
                state.effective_shortcut_display("view.object_search"),
            )
        };
        if !self.was_open {
            self.was_open = true;
            self.show_shortcuts_guide = false;
            self.query_input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.focus(window, cx);
            });
            let (_, visual_flat) = self.filtered_grouped(cx);
            self.selected_idx = move_command_selection(None, 1, &visual_flat);
            self.scroll_handle.scroll_to_item(0);
        }

        let query_str = self.query_input.read(cx).value().to_string();
        let content_view = if self.show_shortcuts_guide {
            self.render_shortcuts_guide(&tokens, cx)
        } else {
            let (groups, visual_flat) = self.filtered_grouped(cx);
            // Keep selected_idx synchronized with the grouped visual order (never pointing at
            // an out-of-bounds or disabled command).
            let valid_selected = self.selected_idx.filter(|&ix| {
                visual_flat
                    .get(ix)
                    .is_some_and(|s| s.command.disabled_reason.is_none())
            });
            let effective_selected =
                valid_selected.or_else(|| move_command_selection(None, 1, &visual_flat));
            self.selected_idx = effective_selected;

            if visual_flat.is_empty() {
                PanelEmpty::render(
                    IconName::Search,
                    PaletteMsg::NoMatchingCommands.get(locale),
                    None,
                    &tokens,
                )
                .into_any_element()
            } else {
                let mut child_idx: usize = 0;
                let mut visual_idx: usize = 0;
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
                        let is_sel = effective_selected == Some(visual_idx);
                        if is_sel {
                            selected_child_idx = Some(child_idx);
                        }
                        visual_idx += 1;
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
                        let sel_bg = tokens.selection_bg();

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
                            .when(is_sel && !disabled, |d| d.child(selection_rail(&tokens)))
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
                                    .children(is_recent.then(|| {
                                        tinted_badge(
                                            PaletteMsg::RecentBadge.get(locale),
                                            tokens.primary,
                                            &tokens,
                                        )
                                    })),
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

        let view_weak_close = cx.entity().downgrade();
        let on_close = Rc::new(move |_window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak_close.update(cx, |this, cx| this.close(cx));
        });
        let view_weak_key = cx.entity().downgrade();
        let extra_key = Rc::new(
            move |ev: &KeyDownEvent, _window: &mut Window, cx: &mut gpui_kit::App| match ev
                .keystroke
                .key
                .as_str()
            {
                "down" => {
                    cx.stop_propagation();
                    let _ = view_weak_key.update(cx, |this, cx| {
                        if this.show_shortcuts_guide {
                            return;
                        }
                        let (_, visual_flat) = this.filtered_grouped(cx);
                        this.selected_idx =
                            move_command_selection(this.selected_idx, 1, &visual_flat);
                        cx.notify();
                    });
                }
                "up" => {
                    cx.stop_propagation();
                    let _ = view_weak_key.update(cx, |this, cx| {
                        if this.show_shortcuts_guide {
                            return;
                        }
                        let (_, visual_flat) = this.filtered_grouped(cx);
                        this.selected_idx =
                            move_command_selection(this.selected_idx, -1, &visual_flat);
                        cx.notify();
                    });
                }
                _ => {}
            },
        );

        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let card_w = clamp_modal_width(PALETTE_WIDTH, vp_w);
        let top_offset = if vp_h >= 400.0 {
            PALETTE_TOP_OFFSET
        } else {
            16.0
        };
        let card_h = clamp_modal_height(CMD_PALETTE_HEIGHT, (vp_h - top_offset).max(200.0));

        let backdrop = guard_overlay_backdrop(
            div()
                .id("cmd-palette-backdrop")
                .absolute()
                .inset_0()
                .bg(tokens.overlay_scrim())
                .flex()
                .justify_center()
                .pt(px(top_offset))
                .child(animate_modal_card(
                    "cmd-palette-anim",
                    div()
                        .id("cmd-palette-card")
                        .w(px(card_w))
                        .min_w_0()
                        .max_w_full()
                        .h(px(card_h))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .shadow(tokens.popover_shadow())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                            this.close(cx);
                        }))
                        .on_action(cx.listener(|this, _: &OpenObjectSearch, _, cx| {
                            this.show_shortcuts_guide = false;
                            this.app_state.update(cx, |s, cx| s.open_object_search(cx));
                        }))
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
                                            PaletteMsg::BackToCommands.get(locale)
                                        } else {
                                            PaletteMsg::ShortcutsButton.get(locale)
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.show_shortcuts_guide = !this.show_shortcuts_guide;
                                            if !this.show_shortcuts_guide {
                                                this.query_input
                                                    .update(cx, |i, cx| i.focus(window, cx));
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
                                        .child(palette_footer_hint(
                                            "↑↓",
                                            PaletteMsg::FooterSelect.get(locale),
                                            &tokens,
                                        ))
                                        .child(palette_footer_hint(
                                            "↵",
                                            PaletteMsg::FooterRun.get(locale),
                                            &tokens,
                                        ))
                                        .child(palette_footer_hint(
                                            "Esc",
                                            PaletteMsg::FooterClose.get(locale),
                                            &tokens,
                                        )),
                                )
                                .child(palette_footer_hint(
                                    object_search_sc,
                                    PaletteMsg::FooterObjectSearch.get(locale),
                                    &tokens,
                                )),
                        ),
                )),
            "cmd-palette-dismiss-guard",
            true,
            Some(on_close),
            Some(extra_key),
            window,
            cx,
        );

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectSearchKindFilter {
    All,
    Tables,
    Views,
    Routines,
}

const OBJECT_SEARCH_TOP_LIMIT: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectSearchCacheKey {
    pub(crate) query: String,
    pub(crate) kind_filter: ObjectSearchKindFilter,
    pub(crate) connection_id: Option<i64>,
    pub(crate) schema: Option<String>,
    pub(crate) catalog_revision: u64,
}

/// Zero-copy borrowed resolution of the target catalog for `ObjectSearchModal` (`⌘P`):
/// 1. Prefer the active SQL tab's `(connection_id, execution_schema)` shared catalog;
/// 2. Fall back to the sidebar's `active_catalog_ref()`.
pub(crate) fn resolve_object_search_catalog_ref(
    state: &AppState,
) -> Option<(i64, Option<&str>, &SchemaCatalog)> {
    if let Some(tab) = state.active_tab()
        && matches!(tab.id, DocumentTabId::Sql(_))
        && let Some(cat) =
            state.schema_catalog_ref(tab.connection_id, tab.execution_schema.as_deref())
    {
        return Some((tab.connection_id, tab.execution_schema.as_deref(), cat));
    }
    let cid = state.active_connection_id?;
    let cat = state.active_catalog_ref()?;
    Some((cid, state.explorer_schema.as_deref(), cat))
}

fn contains_ci_search(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Compute Top-80 matched objects from `catalog` without cloning non-winning objects or
/// re-lowercasing inside the sort comparator.
pub(crate) fn compute_top_object_matches(
    catalog: &SchemaCatalog,
    kind_filter: ObjectSearchKindFilter,
    query_lower: &str,
) -> Vec<CatalogObjectItem> {
    let slices: &[&[CatalogObjectItem]] = match kind_filter {
        ObjectSearchKindFilter::All => &[
            &catalog.tables,
            &catalog.views,
            &catalog.materialized_views,
            &catalog.sequences,
            &catalog.triggers,
            &catalog.procedures,
            &catalog.functions,
        ],
        ObjectSearchKindFilter::Tables => &[&catalog.tables],
        ObjectSearchKindFilter::Views => &[&catalog.views, &catalog.materialized_views],
        ObjectSearchKindFilter::Routines => &[
            &catalog.functions,
            &catalog.procedures,
            &catalog.triggers,
            &catalog.sequences,
        ],
    };

    let mut scored: Vec<(bool, String, &CatalogObjectItem)> = Vec::new();
    for slice in slices {
        for item in *slice {
            if query_lower.is_empty() {
                scored.push((false, item.name.to_lowercase(), item));
                continue;
            }
            let name_lower = item.name.to_lowercase();
            let matched = name_lower.contains(query_lower)
                || contains_ci_search(&item.object_type, query_lower)
                || item
                    .comment
                    .as_deref()
                    .is_some_and(|c| contains_ci_search(c, query_lower));
            if matched {
                let is_prefix = name_lower.starts_with(query_lower);
                scored.push((is_prefix, name_lower, item));
            }
        }
    }

    let cmp = |a: &(bool, String, &CatalogObjectItem), b: &(bool, String, &CatalogObjectItem)| {
        b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
    };
    if scored.len() > OBJECT_SEARCH_TOP_LIMIT {
        scored.select_nth_unstable_by(OBJECT_SEARCH_TOP_LIMIT, cmp);
        scored.truncate(OBJECT_SEARCH_TOP_LIMIT);
    }
    scored.sort_by(cmp);
    scored
        .into_iter()
        .map(|(_, _, item)| item.clone())
        .collect()
}

/// Object Search Palette (`Ctrl/Cmd+P`) for instant cross-type DB object jumping (Data / Structure / Source).
pub struct ObjectSearchModal {
    app_state: Entity<AppState>,
    query_input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    kind_filter: ObjectSearchKindFilter,
    selected_idx: usize,
    was_open: bool,
    cached_key: Option<ObjectSearchCacheKey>,
    cached_matches: Vec<CatalogObjectItem>,
    cache_recompute_count: u64,
    _subscriptions: Vec<Subscription>,
}

impl ObjectSearchModal {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let query_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(PaletteMsg::ObjectPlaceholder.get(initial_locale))
        });
        let input_sub =
            cx.subscribe_in(
                &query_input,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        this.selected_idx = 0;
                        this.scroll_handle.scroll_to_item(0);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        this.open_selected(false, cx);
                    }
                    _ => {}
                },
            );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.query_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            PaletteMsg::ObjectPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            query_input,
            scroll_handle: ScrollHandle::new(),
            kind_filter: ObjectSearchKindFilter::All,
            selected_idx: 0,
            was_open: false,
            cached_key: None,
            cached_matches: Vec::new(),
            cache_recompute_count: 0,
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    /// Refresh the cached Top-80 matches only when `(query, kind_filter, target_conn, target_schema,
    /// catalog.revision)` changes, avoiding per-arrow-key full catalog scans and clones.
    pub(crate) fn ensure_matches(&mut self, cx: &Context<Self>) -> &[CatalogObjectItem] {
        let q = self.query_input.read(cx).value().trim().to_lowercase();
        let state = self.app_state.read(cx);
        let resolved = resolve_object_search_catalog_ref(state);
        let key = match resolved {
            Some((cid, schema, cat)) => ObjectSearchCacheKey {
                query: q.clone(),
                kind_filter: self.kind_filter,
                connection_id: Some(cid),
                schema: schema.map(ToOwned::to_owned),
                catalog_revision: cat.revision,
            },
            None => ObjectSearchCacheKey {
                query: q.clone(),
                kind_filter: self.kind_filter,
                connection_id: None,
                schema: None,
                catalog_revision: 0,
            },
        };
        if self.cached_key.as_ref() != Some(&key) {
            self.cached_matches = match resolved {
                Some((_, _, cat)) => compute_top_object_matches(cat, self.kind_filter, &q),
                None => Vec::new(),
            };
            self.cached_key = Some(key);
            self.cache_recompute_count = self.cache_recompute_count.wrapping_add(1);
        }
        &self.cached_matches
    }

    fn open_item(
        &mut self,
        item: &CatalogObjectItem,
        structure_only: bool,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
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
                title: format_table_structure_tab_title(&item.name, locale),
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
        let selected_idx = self.selected_idx;
        let selected_item = self.ensure_matches(cx).get(selected_idx).cloned();
        if let Some(item) = selected_item {
            self.open_item(&item, structure_only, cx);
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
        let (open, tokens, locale, open_structure_sc) = {
            let state = self.app_state.read(cx);
            (
                state.object_search_open,
                state.tokens(),
                state.locale(),
                state.effective_shortcut_display("sql.execute"),
            )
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
        let items_len = self.ensure_matches(cx).len();
        if self.selected_idx >= items_len {
            self.selected_idx = 0;
        }
        if items_len > 0 {
            self.scroll_handle.scroll_to_item(self.selected_idx);
        }

        let list_body = if self.cached_matches.is_empty() {
            PanelEmpty::render(
                IconName::Search,
                PaletteMsg::NoMatchingObjects.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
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
                .children(self.cached_matches.iter().enumerate().map(|(ix, item)| {
                    let is_sel = ix == self.selected_idx;
                    let it_open = item.clone();
                    let it_struct = item.clone();
                    let hover_bg = ThemeTokens::color(tokens.surface_hover);
                    let (obj_icon, obj_color) = object_kind_icon_and_color(item.kind, &tokens);
                    let sel_bg = tokens.selection_bg();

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
                        .when(is_sel, |d| d.child(selection_rail(&tokens)))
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
                                        .label(if item.kind.is_some() {
                                            PaletteMsg::RowSourceButton.get(locale)
                                        } else {
                                            PaletteMsg::RowStructureButton.get(locale)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_item(&it_struct, true, cx);
                                        })),
                                ),
                        )
                }))
                .into_any_element()
        };

        let make_filter_opt = |id: &'static str,
                               label: &'static str,
                               kind: ObjectSearchKindFilter,
                               active: bool,
                               cx: &mut Context<Self>| {
            let view_weak = cx.entity().downgrade();
            DropdownOption::new(id, label)
                .selected(active)
                .tone(DropdownTone::Accent)
                .on_select(move |_, cx| {
                    let _ = view_weak.update(cx, |this, cx| {
                        this.kind_filter = kind;
                        this.selected_idx = 0;
                        cx.notify();
                    });
                })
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
                DropdownSelect::new("obj-search-filter")
                    .sm()
                    .locale(locale)
                    .item(make_filter_opt(
                        "obj-filter-all",
                        PaletteMsg::FilterAll.get(locale),
                        ObjectSearchKindFilter::All,
                        self.kind_filter == ObjectSearchKindFilter::All,
                        cx,
                    ))
                    .item(make_filter_opt(
                        "obj-filter-tables",
                        PaletteMsg::FilterTables.get(locale),
                        ObjectSearchKindFilter::Tables,
                        self.kind_filter == ObjectSearchKindFilter::Tables,
                        cx,
                    ))
                    .item(make_filter_opt(
                        "obj-filter-views",
                        PaletteMsg::FilterViews.get(locale),
                        ObjectSearchKindFilter::Views,
                        self.kind_filter == ObjectSearchKindFilter::Views,
                        cx,
                    ))
                    .item(make_filter_opt(
                        "obj-filter-routines",
                        PaletteMsg::FilterRoutines.get(locale),
                        ObjectSearchKindFilter::Routines,
                        self.kind_filter == ObjectSearchKindFilter::Routines,
                        cx,
                    )),
            )
            .child(
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .flex_shrink_0()
                    .child(format_object_count(items_len, locale)),
            );

        let view_weak_close = cx.entity().downgrade();
        let on_close = Rc::new(move |_window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak_close.update(cx, |this, cx| this.close(cx));
        });
        let view_weak_key = cx.entity().downgrade();
        let extra_key = Rc::new(
            move |ev: &KeyDownEvent, _window: &mut Window, cx: &mut gpui_kit::App| {
                let _ = view_weak_key.update(cx, |this, cx| {
                    let len = this.ensure_matches(cx).len();
                    match ev.keystroke.key.as_str() {
                        "enter"
                            if ev.keystroke.modifiers.platform
                                || ev.keystroke.modifiers.control =>
                        {
                            cx.stop_propagation();
                            this.open_selected(true, cx);
                        }
                        "down" if len > 0 => {
                            cx.stop_propagation();
                            this.selected_idx = (this.selected_idx + 1) % len;
                            cx.notify();
                        }
                        "up" if len > 0 => {
                            cx.stop_propagation();
                            this.selected_idx = if this.selected_idx == 0 {
                                len - 1
                            } else {
                                this.selected_idx - 1
                            };
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            },
        );

        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let card_w = clamp_modal_width(PALETTE_WIDTH, vp_w);
        let top_offset = if vp_h >= 400.0 {
            PALETTE_TOP_OFFSET
        } else {
            16.0
        };
        let card_h = clamp_modal_height(OBJ_SEARCH_HEIGHT, (vp_h - top_offset).max(200.0));

        let backdrop = guard_overlay_backdrop(
            div()
                .id("obj-search-backdrop")
                .absolute()
                .inset_0()
                .bg(tokens.overlay_scrim())
                .flex()
                .justify_center()
                .pt(px(top_offset))
                .child(animate_modal_card(
                    "obj-search-anim",
                    div()
                        .id("obj-search-card")
                        .w(px(card_w))
                        .min_w_0()
                        .max_w_full()
                        .h(px(card_h))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .shadow(tokens.popover_shadow())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_action(cx.listener(|this, _: &ExecuteSql, _, cx| {
                            this.open_selected(true, cx);
                        }))
                        .on_action(cx.listener(|this, _: &OpenObjectSearch, _, cx| {
                            this.close(cx);
                        }))
                        .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.open_command_palette(cx));
                        }))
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
                                        .child(palette_footer_hint(
                                            "↑↓",
                                            PaletteMsg::FooterSelect.get(locale),
                                            &tokens,
                                        ))
                                        .child(palette_footer_hint(
                                            "↵",
                                            PaletteMsg::FooterOpen.get(locale),
                                            &tokens,
                                        ))
                                        .child(palette_footer_hint(
                                            open_structure_sc,
                                            PaletteMsg::FooterStructureOrSource.get(locale),
                                            &tokens,
                                        )),
                                )
                                .child(palette_footer_hint(
                                    "Esc",
                                    PaletteMsg::FooterClose.get(locale),
                                    &tokens,
                                )),
                        ),
                )),
            "obj-search-dismiss-guard",
            true,
            Some(on_close),
            Some(extra_key),
            window,
            cx,
        );

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}

#[cfg(test)]
impl CommandPaletteModal {
    pub(crate) fn query_input_for_test(&self) -> Entity<InputState> {
        self.query_input.clone()
    }

    pub(crate) fn selected_command_id_for_test(&self, cx: &Context<Self>) -> Option<String> {
        let (_, visual_flat) = self.filtered_grouped(cx);
        self.selected_idx
            .and_then(|i| visual_flat.get(i))
            .map(|s| s.command.id.clone())
    }

    pub(crate) fn visual_command_ids_for_test(&self, cx: &Context<Self>) -> Vec<String> {
        let (_, visual_flat) = self.filtered_grouped(cx);
        visual_flat.into_iter().map(|s| s.command.id).collect()
    }
}

#[cfg(test)]
pub(crate) fn resolve_object_search_catalog(
    state: &AppState,
) -> Option<(i64, Option<String>, std::sync::Arc<SchemaCatalog>)> {
    if let Some(tab) = state.active_tab()
        && matches!(tab.id, DocumentTabId::Sql(_))
        && let Some(cat) = state.schema_catalog(tab.connection_id, tab.execution_schema.as_deref())
    {
        return Some((tab.connection_id, tab.execution_schema.clone(), cat));
    }
    let cid = state.active_connection_id?;
    let cat = state.active_catalog_arc()?;
    Some((cid, state.explorer_schema.clone(), cat))
}

#[cfg(test)]
impl ObjectSearchModal {
    pub(crate) fn cache_recompute_count(&self) -> u64 {
        self.cache_recompute_count
    }

    pub(crate) fn set_kind_filter_for_test(&mut self, kind: ObjectSearchKindFilter) {
        self.kind_filter = kind;
    }

    pub(crate) fn query_input_for_test(&self) -> Entity<InputState> {
        self.query_input.clone()
    }
}
