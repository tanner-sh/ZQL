use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke};
use std::collections::BTreeMap;
use std::rc::Rc;

gpui_kit::actions!(
    zql_shell,
    [
        ExecuteSql,
        ExecuteScript,
        FormatSql,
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
    pub category: &'static str,
    pub label: &'static str,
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
}

pub const ALL_SHORTCUT_DESCRIPTORS: &[ShortcutDescriptor] = &[
    // SQL 编辑器
    ShortcutDescriptor {
        id: "sql.execute",
        category: "SQL 编辑器",
        label: "执行选中文本或光标所在语句",
        default_macos: "cmd-enter",
        default_other: "ctrl-enter",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "sql.execute_script",
        category: "SQL 编辑器",
        label: "执行整个 SQL 脚本",
        default_macos: "cmd-shift-enter",
        default_other: "ctrl-shift-enter",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "sql.format",
        category: "SQL 编辑器",
        label: "格式化当前 SQL",
        default_macos: "cmd-shift-f",
        default_other: "ctrl-shift-f",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "sql.completion",
        category: "SQL 编辑器",
        label: "触发智能补全浮层",
        default_macos: "ctrl-space",
        default_other: "ctrl-space",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "sql.goto_def",
        category: "SQL 编辑器",
        label: "跳转到光标处对象定义",
        default_macos: "f12",
        default_other: "f12",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "sql.save",
        category: "SQL 编辑器",
        label: "保存 SQL 草稿 / 提交表编辑",
        default_macos: "cmd-s",
        default_other: "ctrl-s",
        context: None,
        customizable: true,
    },
    // 表数据编辑
    ShortcutDescriptor {
        id: "table.undo",
        category: "表数据编辑",
        label: "撤销上一步暂存修改",
        default_macos: "cmd-z",
        default_other: "ctrl-z",
        context: Some("EditableTable"),
        customizable: true,
    },
    ShortcutDescriptor {
        id: "table.redo",
        category: "表数据编辑",
        label: "重做暂存修改",
        default_macos: "cmd-shift-z",
        default_other: "ctrl-shift-z",
        context: Some("EditableTable"),
        customizable: true,
    },
    // 工作台导航
    ShortcutDescriptor {
        id: "view.command_palette",
        category: "工作台导航",
        label: "打开命令面板",
        default_macos: "cmd-k",
        default_other: "ctrl-k",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.object_search",
        category: "工作台导航",
        label: "快速跳转数据库对象",
        default_macos: "cmd-p",
        default_other: "ctrl-p",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.toggle_explorer",
        category: "工作台导航",
        label: "展开 / 收起左侧资源浏览器",
        default_macos: "cmd-b",
        default_other: "ctrl-b",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.new_sql_tab",
        category: "工作台导航",
        label: "新建 SQL 查询标签页",
        default_macos: "alt-n",
        default_other: "alt-n",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.close_tab",
        category: "工作台导航",
        label: "关闭当前标签页",
        default_macos: "cmd-w",
        default_other: "ctrl-w",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.settings",
        category: "工作台导航",
        label: "打开系统设置",
        default_macos: "cmd-,",
        default_other: "ctrl-,",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.toggle_theme",
        category: "工作台导航",
        label: "切换深色 / 浅色主题",
        default_macos: "",
        default_other: "",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.refresh_explorer",
        category: "工作台导航",
        label: "刷新侧栏元数据",
        default_macos: "",
        default_other: "",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_1",
        category: "工作台导航",
        label: "切换至第 1 个标签页",
        default_macos: "alt-1",
        default_other: "alt-1",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_2",
        category: "工作台导航",
        label: "切换至第 2 个标签页",
        default_macos: "alt-2",
        default_other: "alt-2",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_3",
        category: "工作台导航",
        label: "切换至第 3 个标签页",
        default_macos: "alt-3",
        default_other: "alt-3",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_4",
        category: "工作台导航",
        label: "切换至第 4 个标签页",
        default_macos: "alt-4",
        default_other: "alt-4",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_5",
        category: "工作台导航",
        label: "切换至第 5 个标签页",
        default_macos: "alt-5",
        default_other: "alt-5",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_6",
        category: "工作台导航",
        label: "切换至第 6 个标签页",
        default_macos: "alt-6",
        default_other: "alt-6",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_7",
        category: "工作台导航",
        label: "切换至第 7 个标签页",
        default_macos: "alt-7",
        default_other: "alt-7",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_8",
        category: "工作台导航",
        label: "切换至第 8 个标签页",
        default_macos: "alt-8",
        default_other: "alt-8",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.tab_9",
        category: "工作台导航",
        label: "切换至第 9 个标签页",
        default_macos: "alt-9",
        default_other: "alt-9",
        context: None,
        customizable: true,
    },
    ShortcutDescriptor {
        id: "view.close_modal",
        category: "工作台导航",
        label: "关闭顶层弹窗或补全浮层",
        default_macos: "escape",
        default_other: "escape",
        context: None,
        customizable: false,
    },
];

pub fn shortcut_descriptor(id: &str) -> Option<&'static ShortcutDescriptor> {
    ALL_SHORTCUT_DESCRIPTORS.iter().find(|d| d.id == id)
}

fn action_for_shortcut_id(id: &str) -> Option<Box<dyn Action>> {
    match id {
        "sql.execute" => Some(Box::new(ExecuteSql)),
        "sql.execute_script" => Some(Box::new(ExecuteScript)),
        "sql.format" => Some(Box::new(FormatSql)),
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
    desc.default_binding().to_string()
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
/// GPUI binding string (requiring a modifier or function key so plain typing is never hijacked).
pub fn keystroke_to_binding_str(ks: &Keystroke) -> Result<String, &'static str> {
    let key = ks.key.trim().to_ascii_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "shift" | "control" | "ctrl" | "alt" | "option" | "platform" | "cmd" | "super" | "meta" | "capslock"
        )
    {
        return Err("请按下完整的快捷键组合");
    }
    if key == "escape" {
        return Err("Esc 保留用于关闭弹窗，无法作为自定义快捷键");
    }
    let is_fn_key = key.starts_with('f')
        && key.len() >= 2
        && key[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n));
    let has_primary_mod = ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt;
    if !has_primary_mod && !is_fn_key {
        return Err("为避免影响输入，请包含 ⌘ / Ctrl / Alt 修饰键，或使用 F1–F12");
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
                other if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) => {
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
                other if other.len() == 1 => other.to_ascii_uppercase(),
                other if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) => {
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

/// Register all global ZQL workbench keyboard shortcuts using defaults.
pub fn register_keybindings(cx: &mut App) {
    register_keybindings_with_overrides(&BTreeMap::new(), cx);
}

/// Register (or hot-reload at runtime) all `zql_shell::*` keyboard shortcuts with user overrides,
/// preserving every non-`zql_shell` binding (including `gpui-kit` editor keys and `zql_app` menus).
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

    let mut shell_bindings: Vec<KeyBinding> = Vec::with_capacity(ALL_SHORTCUT_DESCRIPTORS.len() + 1);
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
        if let Ok(binding) = KeyBinding::load(
            &raw,
            action,
            predicate.clone(),
            use_key_equivalents,
            None,
            cx,
        ) {
            shell_bindings.push(binding);
        } else if !desc.default_binding().is_empty()
            && let Some(fallback_action) = action_for_shortcut_id(desc.id)
            && let Ok(binding) = KeyBinding::load(
                desc.default_binding(),
                fallback_action,
                predicate,
                use_key_equivalents,
                None,
                cx,
            )
        {
            shell_bindings.push(binding);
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

    cx.clear_key_bindings();
    if !preserved.is_empty() {
        cx.bind_keys(preserved);
    }
    cx.bind_keys(shell_bindings);
}
