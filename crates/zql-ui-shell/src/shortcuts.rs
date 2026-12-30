use crate::i18n::{ShortcutCategory, ShortcutMsg};
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke};
use std::collections::BTreeMap;
use std::rc::Rc;
use zql_core::i18n::{Locale, current_locale};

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
    pub category: &'static str,
    pub label: &'static str,
    pub label_msg: ShortcutMsg,
    pub default_macos: &'static str,
    pub default_other: &'static str,
    pub context: Option<&'static str>,
    pub customizable: bool,
}

impl ShortcutDescriptor {
    pub fn default_binding(&self) -> &'static str {
        #[cfg(target_os = "macos")]
        {
            self.default_macos
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.default_other
        }
    }

    pub const fn category_for(&self, locale: Locale) -> &'static str {
        self.category_kind.label_for(locale)
    }

    pub fn localized_category(&self) -> &'static str {
        self.category_for(current_locale())
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        self.label_msg.get(locale)
    }

    pub fn localized_label(&self) -> &'static str {
        self.label_for(current_locale())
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
        category: category_kind.label_for(Locale::ZhCn),
        label: label_msg.get(Locale::ZhCn),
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

/// Resolve the active canonical GPUI keybinding string for a shortcut descriptor id.
pub fn effective_shortcut_raw(id: &str, overrides: &BTreeMap<String, String>) -> String {
    let Some(desc) = shortcut_descriptor(id) else {
        return String::new();
    };
    if desc.customizable
        && let Some(custom) = overrides.get(id)
        && !custom.trim().is_empty()
    {
        return normalize_binding_str(custom);
    }
    normalize_binding_str(desc.default_binding())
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

/// Convert a captured GPUI `Keystroke` into a canonical binding string using [`current_locale`].
pub fn keystroke_to_binding_str(ks: &Keystroke) -> Result<String, &'static str> {
    keystroke_to_binding_str_for(ks, current_locale())
}

/// Format a canonical GPUI binding string for crisp human-readable display in keycaps & tooltips.
pub fn format_keystroke_for_display(raw: &str) -> String {
    let norm = normalize_binding_str(raw);
    if norm.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = norm.split('-').collect();
    #[cfg(target_os = "macos")]
    {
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
    }
    #[cfg(not(target_os = "macos"))]
    {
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
        let raw = effective_shortcut_raw(desc.id, overrides);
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
            if desc.default_binding().is_empty() {
                return None;
            }
            let fallback_action = action_for_shortcut_id(desc.id)?;
            KeyBinding::load(
                desc.default_binding(),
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
    #[cfg(not(target_os = "macos"))]
    if !overrides.contains_key("table.redo")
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

    let ordered = merge_binding_layers(fallback_bindings, preserved, shell_bindings);
    cx.clear_key_bindings();
    if !ordered.is_empty() {
        cx.bind_keys(ordered);
    }
}
