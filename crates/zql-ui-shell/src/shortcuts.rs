use gpui_kit::{App, KeyBinding};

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

/// Register all global ZQL workbench keyboard shortcuts.
pub fn register_keybindings(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let bindings = [
        KeyBinding::new("cmd-enter", ExecuteSql, None),
        KeyBinding::new("cmd-shift-enter", ExecuteScript, None),
        KeyBinding::new("cmd-shift-f", FormatSql, None),
        KeyBinding::new("f12", GoToDefinition, None),
        KeyBinding::new("ctrl-space", TriggerCompletion, None),
        KeyBinding::new("cmd-z", TableUndo, Some("EditableTable")),
        KeyBinding::new("cmd-shift-z", TableRedo, Some("EditableTable")),
        KeyBinding::new("cmd-b", ToggleExplorer, None),
        KeyBinding::new("cmd-p", OpenObjectSearch, None),
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        KeyBinding::new("cmd-s", SaveActiveTab, None),
        KeyBinding::new("cmd-w", CloseActiveTab, None),
        KeyBinding::new("alt-n", NewSqlTab, None),
        KeyBinding::new("alt-1", ActivateTab1, None),
        KeyBinding::new("alt-2", ActivateTab2, None),
        KeyBinding::new("alt-3", ActivateTab3, None),
        KeyBinding::new("alt-4", ActivateTab4, None),
        KeyBinding::new("alt-5", ActivateTab5, None),
        KeyBinding::new("alt-6", ActivateTab6, None),
        KeyBinding::new("alt-7", ActivateTab7, None),
        KeyBinding::new("alt-8", ActivateTab8, None),
        KeyBinding::new("alt-9", ActivateTab9, None),
        KeyBinding::new("escape", CloseModal, None),
        KeyBinding::new("cmd-,", OpenManagementCenter, None),
    ];

    #[cfg(not(target_os = "macos"))]
    let bindings = [
        KeyBinding::new("ctrl-enter", ExecuteSql, None),
        KeyBinding::new("ctrl-shift-enter", ExecuteScript, None),
        KeyBinding::new("ctrl-shift-f", FormatSql, None),
        KeyBinding::new("f12", GoToDefinition, None),
        KeyBinding::new("ctrl-space", TriggerCompletion, None),
        KeyBinding::new("ctrl-z", TableUndo, Some("EditableTable")),
        KeyBinding::new("ctrl-shift-z", TableRedo, Some("EditableTable")),
        KeyBinding::new("ctrl-y", TableRedo, Some("EditableTable")),
        KeyBinding::new("ctrl-b", ToggleExplorer, None),
        KeyBinding::new("ctrl-p", OpenObjectSearch, None),
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        KeyBinding::new("ctrl-s", SaveActiveTab, None),
        KeyBinding::new("ctrl-w", CloseActiveTab, None),
        KeyBinding::new("alt-n", NewSqlTab, None),
        KeyBinding::new("alt-1", ActivateTab1, None),
        KeyBinding::new("alt-2", ActivateTab2, None),
        KeyBinding::new("alt-3", ActivateTab3, None),
        KeyBinding::new("alt-4", ActivateTab4, None),
        KeyBinding::new("alt-5", ActivateTab5, None),
        KeyBinding::new("alt-6", ActivateTab6, None),
        KeyBinding::new("alt-7", ActivateTab7, None),
        KeyBinding::new("alt-8", ActivateTab8, None),
        KeyBinding::new("alt-9", ActivateTab9, None),
        KeyBinding::new("escape", CloseModal, None),
        KeyBinding::new("ctrl-,", OpenManagementCenter, None),
    ];

    cx.bind_keys(bindings);
}
