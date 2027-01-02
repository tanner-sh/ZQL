use crate::i18n::{ShortcutCategory, ShortcutMsg};
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use zql_core::i18n::Locale;

static SHORTCUT_DISPLAY_IS_MAC: AtomicBool = AtomicBool::new(cfg!(target_os = "macos"));
static SHORTCUT_WEB_MODE: AtomicBool = AtomicBool::new(false);

/// Configure whether shortcut defaults and keycap formatting use macOS modifier symbols (`⌘`/`⌥`/`⇧`)
/// at runtime. Defaults to `cfg!(target_os = "macos")` on native hosts; Web (`wasm32`) hosts call
/// this during bootstrap with `cx.platform_info().is_mac()`.
pub fn set_shortcut_display_is_mac(is_mac: bool) {
    SHORTCUT_DISPLAY_IS_MAC.store(is_mac, Ordering::Relaxed);
}

/// Returns `true` when shortcut defaults and display formatting should use macOS conventions.
pub fn shortcut_display_is_mac() -> bool {
    SHORTCUT_DISPLAY_IS_MAC.load(Ordering::Relaxed)
}

/// Configure whether browser-reserved defaults (`view.settings`, `view.close_tab`, `view.toggle_theme`)
/// resolve and display their Web-safe `alt-*` bindings (`⌥,`/`⌥W`/`⌥⇧T` or `Alt+,`/`Alt+W`/`Alt+Shift+T`).
/// Defaults to `false` on desktop hosts; Web (`wasm32`) hosts call `set_shortcut_web_mode(true)` at startup.
pub fn set_shortcut_web_mode(is_web: bool) {
    SHORTCUT_WEB_MODE.store(is_web, Ordering::Relaxed);
}

/// Returns `true` when Web-safe shortcut defaults are active.
pub fn shortcut_web_mode() -> bool {
    SHORTCUT_WEB_MODE.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn test_mode_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

gpui_kit::actions!(
    zql_shell,
    [
        ExecuteSql,
        ExecuteScript,
        FormatSql,
        ToggleLineComment,
        ToggleBlockComment,
        FindInEditor,
        FindReplace,
        DuplicateLine,
        DeleteLine,
        MoveLineUp,
        MoveLineDown,
        JoinLines,
        ToggleCase,
        GoToDefinition,
        TriggerCompletion,
        TableUndo,
        TableRedo,
        ToggleExplorer,
        OpenObjectSearch,
        OpenCommandPalette,
        SaveActiveTab,
        NewSqlTab,
        CloseActiveTab,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
        RefreshExplorer,
        ToggleTheme,
        CloseModal,
        OpenManagementCenter,
    ]
);

/// Single-source descriptor for every ZQL workbench keyboard shortcut.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutDescriptor {
    pub id: &'static str,
    pub category_kind: ShortcutCategory,
    pub label_msg: ShortcutMsg,
    pub default_macos: &'static str,
    pub default_other: &'static str,
    pub context: Option<&'static str>,
    pub customizable: bool,
}

impl ShortcutDescriptor {
    pub fn default_binding_for(&self, is_mac: bool, is_web: bool) -> &'static str {
        if is_web
            && let Some(web_alt) = web_safe_alternate_binding(self.id)
        {
            return web_alt;
        }
        if is_mac {
            self.default_macos
        } else {
            self.default_other
        }
    }

    pub fn default_binding(&self) -> &'static str {
        self.default_binding_for(shortcut_display_is_mac(), shortcut_web_mode())
    }

    pub const fn category_for(&self, locale: Locale) -> &'static str {
        self.category_kind.label_for(locale)
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        self.label_msg.get(locale)
    }
}

const fn shortcut_desc(
    id: &'static str,
    category_kind: ShortcutCategory,
    label_msg: ShortcutMsg,
    default_macos: &'static str,
    default_other: &'static str,
    context: Option<&'static str>,
    customizable: bool,
) -> ShortcutDescriptor {
    ShortcutDescriptor {
        id,
        category_kind,
        label_msg,
        default_macos,
        default_other,
        context,
        customizable,
    }
}

pub const ALL_SHORTCUT_DESCRIPTORS: &[ShortcutDescriptor] = &[
    // SQL editor
    shortcut_desc(
        "sql.execute",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecute,
        "cmd-enter",
        "ctrl-enter",
        None,
        true,
    ),
    shortcut_desc(
        "sql.execute_script",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlExecuteScript,
        "cmd-shift-enter",
        "ctrl-shift-enter",
        None,
        true,
    ),
    shortcut_desc(
        "sql.format",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFormat,
        "cmd-shift-f",
        "ctrl-shift-f",
        None,
        true,
    ),
    shortcut_desc(
        "sql.toggle_comment",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleComment,
        "cmd-/",
        "ctrl-/",
        None,
        true,
    ),
    shortcut_desc(
        "sql.toggle_block_comment",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleBlockComment,
        "alt-shift-a",
        "alt-shift-a",
        None,
        true,
    ),
    shortcut_desc(
        "sql.find",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFind,
        "cmd-f",
        "ctrl-f",
        None,
        true,
    ),
    shortcut_desc(
        "sql.find_replace",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlFindReplace,
        "alt-cmd-f",
        "ctrl-h",
        None,
        true,
    ),
    shortcut_desc(
        "sql.duplicate_line",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDuplicateLine,
        "shift-cmd-d",
        "ctrl-shift-d",
        None,
        true,
    ),
    shortcut_desc(
        "sql.delete_line",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlDeleteLine,
        "shift-cmd-k",
        "ctrl-shift-k",
        None,
        true,
    ),
    shortcut_desc(
        "sql.move_line_up",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineUp,
        "alt-up",
        "alt-up",
        None,
        true,
    ),
    shortcut_desc(
        "sql.move_line_down",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlMoveLineDown,
        "alt-down",
        "alt-down",
        None,
        true,
    ),
    shortcut_desc(
        "sql.join_lines",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlJoinLines,
        "ctrl-shift-j",
        "ctrl-shift-j",
        None,
        true,
    ),
    shortcut_desc(
        "sql.toggle_case",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlToggleCase,
        "shift-cmd-u",
        "ctrl-shift-u",
        None,
        true,
    ),
    shortcut_desc(
        "sql.completion",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlCompletion,
        "ctrl-space",
        "ctrl-space",
        None,
        true,
    ),
    shortcut_desc(
        "sql.goto_def",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlGotoDef,
        "f12",
        "f12",
        None,
        true,
    ),
    shortcut_desc(
        "sql.save",
        ShortcutCategory::SqlEditor,
        ShortcutMsg::SqlSave,
        "cmd-s",
        "ctrl-s",
        None,
        true,
    ),
    // Table data editing
    shortcut_desc(
        "table.undo",
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableUndo,
        "cmd-z",
        "ctrl-z",
        Some("EditableTable"),
        true,
    ),
    shortcut_desc(
        "table.redo",
        ShortcutCategory::TableEditing,
        ShortcutMsg::TableRedo,
        "cmd-shift-z",
        "ctrl-shift-z",
        Some("EditableTable"),
        true,
    ),
    // Workbench navigation
    shortcut_desc(
        "view.command_palette",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCommandPalette,
        "cmd-k",
        "ctrl-k",
        None,
        true,
    ),
    shortcut_desc(
        "view.object_search",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewObjectSearch,
        "cmd-p",
        "ctrl-p",
        None,
        true,
    ),
    shortcut_desc(
        "view.toggle_explorer",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewToggleExplorer,
        "cmd-b",
        "ctrl-b",
        None,
        true,
    ),
    shortcut_desc(
        "view.new_sql_tab",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewNewSqlTab,
        "alt-n",
        "alt-n",
        None,
        true,
    ),
    shortcut_desc(
        "view.close_tab",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseTab,
        "cmd-w",
        "ctrl-w",
        None,
        true,
    ),
    shortcut_desc(
        "view.settings",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewSettings,
        "cmd-,",
        "ctrl-,",
        None,
        true,
    ),
    shortcut_desc(
        "view.toggle_theme",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewToggleTheme,
        "",
        "",
        None,
        true,
    ),
    shortcut_desc(
        "view.refresh_explorer",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewRefreshExplorer,
        "",
        "",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_1",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab1,
        "alt-1",
        "alt-1",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_2",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab2,
        "alt-2",
        "alt-2",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_3",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab3,
        "alt-3",
        "alt-3",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_4",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab4,
        "alt-4",
        "alt-4",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_5",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab5,
        "alt-5",
        "alt-5",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_6",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab6,
        "alt-6",
        "alt-6",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_7",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab7,
        "alt-7",
        "alt-7",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_8",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab8,
        "alt-8",
        "alt-8",
        None,
        true,
    ),
    shortcut_desc(
        "view.tab_9",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewTab9,
        "alt-9",
        "alt-9",
        None,
        true,
    ),
    shortcut_desc(
        "view.close_modal",
        ShortcutCategory::WorkbenchNav,
        ShortcutMsg::ViewCloseModal,
        "escape",
        "escape",
        None,
        false,
    ),
];

pub fn shortcut_descriptor(id: &str) -> Option<&'static ShortcutDescriptor> {
    ALL_SHORTCUT_DESCRIPTORS.iter().find(|d| d.id == id)
}

fn action_for_shortcut_id(id: &str) -> Option<Box<dyn Action>> {
    match id {
        "sql.execute" => Some(Box::new(ExecuteSql)),
        "sql.execute_script" => Some(Box::new(ExecuteScript)),
        "sql.format" => Some(Box::new(FormatSql)),
        "sql.toggle_comment" => Some(Box::new(ToggleLineComment)),
        "sql.toggle_block_comment" => Some(Box::new(ToggleBlockComment)),
        "sql.find" => Some(Box::new(FindInEditor)),
        "sql.find_replace" => Some(Box::new(FindReplace)),
        "sql.duplicate_line" => Some(Box::new(DuplicateLine)),
        "sql.delete_line" => Some(Box::new(DeleteLine)),
        "sql.move_line_up" => Some(Box::new(MoveLineUp)),
        "sql.move_line_down" => Some(Box::new(MoveLineDown)),
        "sql.join_lines" => Some(Box::new(JoinLines)),
        "sql.toggle_case" => Some(Box::new(ToggleCase)),
        "sql.completion" => Some(Box::new(TriggerCompletion)),
        "sql.goto_def" => Some(Box::new(GoToDefinition)),
        "sql.save" => Some(Box::new(SaveActiveTab)),
        "table.undo" => Some(Box::new(TableUndo)),
        "table.redo" => Some(Box::new(TableRedo)),
        "view.command_palette" => Some(Box::new(OpenCommandPalette)),
        "view.object_search" => Some(Box::new(OpenObjectSearch)),
        "view.toggle_explorer" => Some(Box::new(ToggleExplorer)),
        "view.new_sql_tab" => Some(Box::new(NewSqlTab)),
        "view.close_tab" => Some(Box::new(CloseActiveTab)),
        "view.settings" => Some(Box::new(OpenManagementCenter)),
        "view.toggle_theme" => Some(Box::new(ToggleTheme)),
        "view.refresh_explorer" => Some(Box::new(RefreshExplorer)),
        "view.tab_1" => Some(Box::new(ActivateTab1)),
        "view.tab_2" => Some(Box::new(ActivateTab2)),
        "view.tab_3" => Some(Box::new(ActivateTab3)),
        "view.tab_4" => Some(Box::new(ActivateTab4)),
        "view.tab_5" => Some(Box::new(ActivateTab5)),
        "view.tab_6" => Some(Box::new(ActivateTab6)),
        "view.tab_7" => Some(Box::new(ActivateTab7)),
        "view.tab_8" => Some(Box::new(ActivateTab8)),
        "view.tab_9" => Some(Box::new(ActivateTab9)),
        "view.close_modal" => Some(Box::new(CloseModal)),
        _ => None,
    }
}

/// Resolve the active canonical GPUI keybinding string for a shortcut descriptor id
/// using explicit `(is_mac, is_web)` platform flags.
pub fn effective_shortcut_raw_for(
    id: &str,
    overrides: &BTreeMap<String, String>,
    is_mac: bool,
    is_web: bool,
) -> String {
    let Some(desc) = shortcut_descriptor(id) else {
        return String::new();
    };
    if desc.customizable
        && let Some(custom) = overrides.get(id)
        && !custom.trim().is_empty()
    {
        return normalize_binding_str(custom);
    }
    normalize_binding_str(desc.default_binding_for(is_mac, is_web))
}

/// Resolve the active canonical GPUI keybinding string for a shortcut descriptor id.
pub fn effective_shortcut_raw(id: &str, overrides: &BTreeMap<String, String>) -> String {
    effective_shortcut_raw_for(
        id,
        overrides,
        shortcut_display_is_mac(),
        shortcut_web_mode(),
    )
}

/// Normalize a GPUI keybinding string (`"Cmd+Shift+F"` / `"shift-cmd-f"` -> `"cmd-shift-f"`).
pub fn normalize_binding_str(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split('-').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key = String::new();
    for part in parts {
        match part {
            "ctrl" | "control" => ctrl = true,
            "alt" | "opt" | "option" => alt = true,
            "shift" => shift = true,
            "cmd" | "command" | "super" | "platform" => cmd = true,
            other => key = other.to_string(),
        }
    }
    if key.is_empty() {
        return String::new();
    }
    let mut out = Vec::new();
    if ctrl {
        out.push("ctrl");
    }
    if alt {
        out.push("alt");
    }
    if shift {
        out.push("shift");
    }
    if cmd {
        out.push("cmd");
    }
    out.push(&key);
    out.join("-")
}

/// Convert a captured GPUI `Keystroke` from the shortcut recorder into a validated canonical
/// GPUI binding string (requiring a modifier or function key so plain typing is never hijacked),
/// returning localized validation errors for the requested [`Locale`].
pub fn keystroke_to_binding_str_for(
    ks: &Keystroke,
    locale: Locale,
) -> Result<String, &'static str> {
    let key = ks.key.trim().to_ascii_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "shift"
                | "control"
                | "ctrl"
                | "alt"
                | "option"
                | "platform"
                | "cmd"
                | "super"
                | "meta"
                | "capslock"
        )
    {
        return Err(ShortcutMsg::ErrIncompleteCombo.get(locale));
    }
    if key == "escape" {
        return Err(ShortcutMsg::ErrEscapeReserved.get(locale));
    }
    let is_fn_key = key.starts_with('f')
        && key.len() >= 2
        && key[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n));
    let has_primary_mod = ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt;
    if !has_primary_mod && !is_fn_key {
        return Err(ShortcutMsg::ErrModifierRequired.get(locale));
    }
    let mut parts: Vec<&str> = Vec::new();
    if ks.modifiers.control {
        parts.push("ctrl");
    }
    if ks.modifiers.alt {
        parts.push("alt");
    }
    if ks.modifiers.shift {
        parts.push("shift");
    }
    if ks.modifiers.platform {
        parts.push("cmd");
    }
    parts.push(&key);
    Ok(parts.join("-"))
}

/// Format a canonical GPUI binding string for crisp human-readable display in keycaps & tooltips,
/// selecting macOS glyph style (`⌘`/`⌥`/`⇧`/`⌃`/`↵`) when `is_mac == true`.
pub fn format_keystroke_for_display_for(raw: &str, is_mac: bool) -> String {
    let norm = normalize_binding_str(raw);
    if norm.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = norm.split('-').collect();
    if is_mac {
        let mut out = String::new();
        for p in parts {
            match p {
                "ctrl" => out.push('⌃'),
                "alt" => out.push('⌥'),
                "shift" => out.push('⇧'),
                "cmd" => out.push('⌘'),
                "enter" => out.push('↵'),
                "escape" => out.push_str("Esc"),
                "space" => out.push_str("Space"),
                "backspace" => out.push('⌫'),
                "delete" => out.push('⌦'),
                "tab" => out.push('⇥'),
                "up" => out.push('↑'),
                "down" => out.push('↓'),
                "left" => out.push('←'),
                "right" => out.push('→'),
                other if other.len() == 1 => out.push_str(&other.to_ascii_uppercase()),
                other
                    if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) =>
                {
                    out.push_str(&other.to_ascii_uppercase())
                }
                other => out.push_str(other),
            }
        }
        out
    } else {
        parts
            .into_iter()
            .map(|p| match p {
                "ctrl" => "Ctrl".to_string(),
                "alt" => "Alt".to_string(),
                "shift" => "Shift".to_string(),
                "cmd" => "Super".to_string(),
                "enter" => "Enter".to_string(),
                "escape" => "Esc".to_string(),
                "space" => "Space".to_string(),
                "backspace" => "Backspace".to_string(),
                "delete" => "Delete".to_string(),
                "tab" => "Tab".to_string(),
                "up" => "Up".to_string(),
                "down" => "Down".to_string(),
                "left" => "Left".to_string(),
                "right" => "Right".to_string(),
                other if other.len() == 1 => other.to_ascii_uppercase(),
                other
                    if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) =>
                {
                    other.to_ascii_uppercase()
                }
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// Format a canonical GPUI binding string for crisp human-readable display in keycaps & tooltips.
pub fn format_keystroke_for_display(raw: &str) -> String {
    format_keystroke_for_display_for(raw, shortcut_display_is_mac())
}

/// Detect whether binding `candidate_binding` to `target_id` conflicts with any other active
/// ZQL shortcut in the same scope (`context`). Returns the conflicting descriptor if found.
pub fn find_shortcut_conflict(
    target_id: &str,
    candidate_binding: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<&'static ShortcutDescriptor> {
    let target = shortcut_descriptor(target_id)?;
    let norm = normalize_binding_str(candidate_binding);
    if norm.is_empty() {
        return None;
    }
    for desc in ALL_SHORTCUT_DESCRIPTORS {
        if desc.id == target_id {
            continue;
        }
        if desc.context != target.context {
            continue;
        }
        let active = effective_shortcut_raw(desc.id, overrides);
        if !active.is_empty() && active == norm {
            return Some(desc);
        }
    }
    None
}

/// Returns `true` for non-customizable global fallback shortcuts (`view.close_modal` / `CloseModal`)
/// that must be bound *before* `preserved` `gpui-component` bindings so `Select`/`PopupMenu` `Esc`
/// handling takes precedence over closing workbench modals/settings.
pub(crate) const fn is_fallback_shortcut(desc: &ShortcutDescriptor) -> bool {
    matches!(desc.id.as_bytes(), b"view.close_modal")
}

/// Assemble the three keybinding priority layers in GPUI registration order (lowest -> highest):
/// `fallback_bindings` -> `preserved` (gpui-component / zql_app) -> `shell_bindings`.
pub(crate) fn merge_binding_layers<T>(
    mut fallback: Vec<T>,
    mut preserved: Vec<T>,
    mut shell: Vec<T>,
) -> Vec<T> {
    let mut out = Vec::with_capacity(fallback.len() + preserved.len() + shell.len());
    out.append(&mut fallback);
    out.append(&mut preserved);
    out.append(&mut shell);
    out
}

/// Web 浏览器环境下的安全备选快捷键：避开浏览器保留键（`Cmd+,`、`Cmd+W`、`Cmd+Shift+T`）。
pub const fn web_safe_alternate_binding(id: &str) -> Option<&'static str> {
    match id.as_bytes() {
        b"view.settings" => Some("alt-,"),
        b"view.close_tab" => Some("alt-w"),
        b"view.toggle_theme" => Some("alt-shift-t"),
        _ => None,
    }
}

/// Register all global ZQL workbench keyboard shortcuts using defaults.
pub fn register_keybindings(cx: &mut App) {
    register_keybindings_with_overrides(&BTreeMap::new(), cx);
}

/// Register (or hot-reload at runtime) all `zql_shell::*` keyboard shortcuts with user overrides,
/// preserving every non-`zql_shell` binding (including `gpui-kit` editor/select/popup keys and
/// `zql_app` menus).
///
/// Global fallback `CloseModal` (`escape`) is bound *before* `preserved` so built-in `Select` /
/// `PopupMenu` escape handlers dismiss open dropdowns first instead of closing the underlying
/// settings/modal tab; all customizable `zql_shell::*` bindings remain *after* `preserved`.
pub fn register_keybindings_with_overrides(overrides: &BTreeMap<String, String>, cx: &mut App) {
    register_keybindings_for_platform(overrides, cfg!(target_family = "wasm") || shortcut_web_mode(), cx);
}

/// Same as [`register_keybindings_with_overrides`] with explicit Web-mode switch, registering
/// browser-safe alternate bindings (`alt-,`, `alt-w`, `alt-shift-t`) when `is_web == true`.
pub fn register_keybindings_for_platform(
    overrides: &BTreeMap<String, String>,
    is_web: bool,
    cx: &mut App,
) {
    let preserved: Vec<KeyBinding> = {
        let map = cx.key_bindings();
        let borrowed = map.borrow();
        borrowed
            .bindings()
            .filter(|b| !b.action().name().starts_with("zql_shell::"))
            .cloned()
            .collect()
    };

    let mut fallback_bindings: Vec<KeyBinding> = Vec::with_capacity(1);
    let mut shell_bindings: Vec<KeyBinding> =
        Vec::with_capacity(ALL_SHORTCUT_DESCRIPTORS.len() + 1);
    for desc in ALL_SHORTCUT_DESCRIPTORS {
        let is_mac = shortcut_display_is_mac();
        let raw = effective_shortcut_raw_for(desc.id, overrides, is_mac, is_web);
        if raw.is_empty() {
            continue;
        }
        let Some(action) = action_for_shortcut_id(desc.id) else {
            continue;
        };
        let predicate = desc
            .context
            .and_then(|ctx| KeyBindingContextPredicate::parse(ctx).ok())
            .map(Rc::new);
        let use_key_equivalents = cfg!(target_os = "macos");
        let loaded = KeyBinding::load(
            &raw,
            action,
            predicate.clone(),
            use_key_equivalents,
            None,
            cx,
        )
        .ok()
        .or_else(|| {
            let default_raw = desc.default_binding_for(is_mac, is_web);
            if default_raw.is_empty() {
                return None;
            }
            let fallback_action = action_for_shortcut_id(desc.id)?;
            KeyBinding::load(
                default_raw,
                fallback_action,
                predicate,
                use_key_equivalents,
                None,
                cx,
            )
            .ok()
        });
        if let Some(binding) = loaded {
            if is_fallback_shortcut(desc) {
                fallback_bindings.push(binding);
            } else {
                shell_bindings.push(binding);
            }
        }
    }

    // Preserve secondary Windows/Linux `ctrl-y` redo convenience when `table.redo` is at default.
    if !shortcut_display_is_mac()
        && !overrides.contains_key("table.redo")
        && let Ok(pred) = KeyBindingContextPredicate::parse("EditableTable")
        && let Ok(b) = KeyBinding::load(
            "ctrl-y",
            Box::new(TableRedo),
            Some(Rc::new(pred)),
            false,
            None,
            cx,
        )
    {
        shell_bindings.push(b);
    }

    // In Web mode, ensure browser-safe alternate shortcuts (`alt-,`, `alt-w`, `alt-shift-t`) are
    // registered unless the user explicitly customized them, and on macOS browsers also keep
    // `ctrl-*` compatibility alongside primary `cmd-*` bindings for non-browser-reserved actions.
    if is_web {
        let is_mac = shortcut_display_is_mac();
        for desc in ALL_SHORTCUT_DESCRIPTORS {
            if overrides.contains_key(desc.id) {
                continue;
            }
            let primary_raw = effective_shortcut_raw(desc.id, overrides);
            let extra_raw = if let Some(alt_raw) = web_safe_alternate_binding(desc.id) {
                (normalize_binding_str(alt_raw) != primary_raw).then_some(alt_raw)
            } else if is_mac && !desc.default_other.is_empty() {
                (normalize_binding_str(desc.default_other) != primary_raw)
                    .then_some(desc.default_other)
            } else {
                None
            };
            let Some(extra_raw) = extra_raw else {
                continue;
            };
            let Some(action) = action_for_shortcut_id(desc.id) else {
                continue;
            };
            let predicate = desc
                .context
                .and_then(|ctx| KeyBindingContextPredicate::parse(ctx).ok())
                .map(Rc::new);
            if let Ok(binding) = KeyBinding::load(extra_raw, action, predicate, false, None, cx) {
                shell_bindings.push(binding);
            }
        }
    }

    let ordered = merge_binding_layers(fallback_bindings, preserved, shell_bindings);
    cx.clear_key_bindings();
    if !ordered.is_empty() {
        cx.bind_keys(ordered);
    }
}

#[cfg(test)]
mod runtime_display_tests {
    use super::*;

    struct RestoreShortcutFlags {
        prev_mac: bool,
        prev_web: bool,
    }

    impl Drop for RestoreShortcutFlags {
        fn drop(&mut self) {
            set_shortcut_display_is_mac(self.prev_mac);
            set_shortcut_web_mode(self.prev_web);
        }
    }

    #[test]
    fn runtime_shortcut_defaults_and_display_cover_all_four_platform_web_combinations() {
        let _lock = test_mode_lock();
        let _restore = RestoreShortcutFlags {
            prev_mac: shortcut_display_is_mac(),
            prev_web: shortcut_web_mode(),
        };
        let empty = BTreeMap::new();

        // 1. Desktop macOS (is_mac = true, is_web = false)
        set_shortcut_display_is_mac(true);
        set_shortcut_web_mode(false);
        assert!(shortcut_display_is_mac());
        assert!(!shortcut_web_mode());
        assert_eq!(effective_shortcut_raw("sql.execute", &empty), "cmd-enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.execute", &empty)), "⌘↵");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.format", &empty)), "⇧⌘F");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.save", &empty)), "⌘S");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.command_palette", &empty)), "⌘K");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.object_search", &empty)), "⌘P");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.toggle_explorer", &empty)), "⌘B");
        assert_eq!(effective_shortcut_raw("view.settings", &empty), "cmd-,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.settings", &empty)), "⌘,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.close_tab", &empty)), "⌘W");
        assert_eq!(effective_shortcut_raw("view.toggle_theme", &empty), "");

        // 2. Desktop non-macOS (is_mac = false, is_web = false)
        set_shortcut_display_is_mac(false);
        set_shortcut_web_mode(false);
        assert!(!shortcut_display_is_mac());
        assert_eq!(effective_shortcut_raw("sql.execute", &empty), "ctrl-enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.execute", &empty)), "Ctrl+Enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.format", &empty)), "Ctrl+Shift+F");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.save", &empty)), "Ctrl+S");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.command_palette", &empty)), "Ctrl+K");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.settings", &empty)), "Ctrl+,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.close_tab", &empty)), "Ctrl+W");
        assert_eq!(effective_shortcut_raw("view.toggle_theme", &empty), "");

        // 3. Web macOS (is_mac = true, is_web = true): non-reserved use macOS ⌘, browser-reserved use ⌥ Web-safe keys
        set_shortcut_display_is_mac(true);
        set_shortcut_web_mode(true);
        assert!(shortcut_display_is_mac());
        assert!(shortcut_web_mode());
        assert_eq!(effective_shortcut_raw("sql.execute", &empty), "cmd-enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.execute", &empty)), "⌘↵");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.format", &empty)), "⇧⌘F");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.save", &empty)), "⌘S");
        assert_eq!(effective_shortcut_raw("view.settings", &empty), "alt-,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.settings", &empty)), "⌥,");
        assert_eq!(effective_shortcut_raw("view.close_tab", &empty), "alt-w");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.close_tab", &empty)), "⌥W");
        assert_eq!(effective_shortcut_raw("view.toggle_theme", &empty), "alt-shift-t");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.toggle_theme", &empty)), "⌥⇧T");

        // 4. Web non-macOS (is_mac = false, is_web = true): non-reserved use Ctrl, browser-reserved use Alt Web-safe keys
        set_shortcut_display_is_mac(false);
        set_shortcut_web_mode(true);
        assert_eq!(effective_shortcut_raw("sql.execute", &empty), "ctrl-enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.execute", &empty)), "Ctrl+Enter");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("sql.save", &empty)), "Ctrl+S");
        assert_eq!(effective_shortcut_raw("view.settings", &empty), "alt-,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.settings", &empty)), "Alt+,");
        assert_eq!(effective_shortcut_raw("view.close_tab", &empty), "alt-w");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.close_tab", &empty)), "Alt+W");
        assert_eq!(effective_shortcut_raw("view.toggle_theme", &empty), "alt-shift-t");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.toggle_theme", &empty)), "Alt+Shift+T");

        // User overrides always take precedence over Web-safe defaults
        let mut custom = BTreeMap::new();
        custom.insert("view.settings".into(), "ctrl-shift-,".into());
        assert_eq!(effective_shortcut_raw("view.settings", &custom), "ctrl-shift-,");
        assert_eq!(format_keystroke_for_display(&effective_shortcut_raw("view.settings", &custom)), "Ctrl+Shift+,");
    }
}
