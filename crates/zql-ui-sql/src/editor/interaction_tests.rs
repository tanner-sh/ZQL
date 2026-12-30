//! 使用实际编辑器和工作台按键绑定，覆盖 GPUI 的焦点、动作派发和异步输入事件。

use super::{SqlEditorView, tests::sample_catalog};
use gpui_kit::{
    App, AppContext as _, Entity, TestAppContext, Window, WindowHandle, base::Root, px, size,
    test::TestWindowExt as _,
};
use std::sync::Arc;
use zql_dialects::DialectRegistry;
use zql_engine::EngineHub;
use zql_store::Store;
use zql_ui_shell::AppState;

struct EditorWindow {
    window: WindowHandle<Root>,
    view: Entity<SqlEditorView>,
}

impl EditorWindow {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let mut view = None;
        let window = cx.open_window(size(px(880.), px(480.)), |window, cx| {
            let engine = Arc::new(EngineHub::new(
                Arc::new(Store::open_in_memory("editor-test").unwrap()),
                Arc::new(DialectRegistry::default()),
            ));
            let state = cx.new(|_| {
                let mut state = AppState::new(None);
                state.catalogs.insert(
                    1,
                    Arc::new(sample_catalog("main", &["example_a", "example_b"])),
                );
                state
            });
            let editor = cx.new(|cx| SqlEditorView::new(1, None, engine, state, None, window, cx));
            view = Some(editor.clone());
            Root::new(editor, window, cx)
        });
        let editor = Self {
            window,
            view: view.unwrap(),
        };
        editor.dispatch(cx, |window, _| window.activate_window());
        editor.dispatch(cx, |window, cx| {
            window.click(("input", editor.view.read(cx).editor_state.entity_id()), cx);
        });
        editor
    }

    fn dispatch(&self, cx: &mut TestAppContext, action: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(self.window.into(), |_, window, cx| action(window, cx))
            .unwrap();
        // 等待输入变更通知和下一帧，避免只断言确认补全时短暂关闭的状态。
        cx.run_until_parked();
        cx.update_window(self.window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn input(&self, cx: &mut TestAppContext, text: &str) {
        self.dispatch(cx, |window, cx| window.input(text, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.dispatch(cx, |window, cx| window.press(key, cx));
    }

    fn assert_state(
        &self,
        cx: &mut TestAppContext,
        sql: &str,
        cursor: usize,
        selected: Option<&str>,
    ) {
        cx.update(|cx| {
            let view = self.view.read(cx);
            assert_eq!(view.sql_text(cx), sql);
            assert_eq!(view.editor_state.read(cx).cursor(), cursor);
            assert_eq!(
                view.show_completions,
                selected.is_some(),
                "补全显示状态异常，文本 {sql:?}，光标位置 {cursor}"
            );
            if let Some(label) = selected {
                assert_eq!(view.completions[view.selected_completion_idx].label, label);
            }
        });
        cx.update_window(self.window.into(), |_, window, _| {
            assert_eq!(
                window.try_find("sql-completion-popover").is_some(),
                selected.is_some()
            );
        })
        .unwrap();
    }

    fn assert_popup_clear_of_current_line(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window.into(), |_, window, cx| {
            let popup = window.find("sql-completion-popover").bounds();
            let state = self.view.read(cx).editor_state.read(cx);
            let (caret, line_height) = state.cursor_layout().expect("当前帧应绘制光标");
            let top = caret.origin.y + state.scroll_offset().y;
            let bottom = top + line_height;
            assert!(
                popup.bottom() <= top || popup.origin.y >= bottom,
                "补全菜单 {popup:?} 遮挡当前行 {top:?}..{bottom:?}"
            );
            let viewport = window.viewport_size();
            assert!(popup.origin.x >= px(0.) && popup.right() <= viewport.width);
            assert!(popup.origin.y >= px(0.) && popup.bottom() <= viewport.height);
            let first = window.find("sql-comp-0").bounds();
            assert!(first.size.height > px(0.) && first.bottom() <= popup.bottom());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn arrows_select_tables_without_moving_caret_and_tab_accepts_once(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    let prefix = "SELECT * FROM exa";
    editor.input(cx, prefix);
    editor.assert_state(cx, prefix, prefix.len(), Some("example_a"));
    editor.press(cx, "down");
    editor.assert_state(cx, prefix, prefix.len(), Some("example_b"));
    editor.press(cx, "up");
    editor.assert_state(cx, prefix, prefix.len(), Some("example_a"));
    editor.press(cx, "down");
    editor.press(cx, "tab");
    let completed = "SELECT * FROM example_b";
    editor.assert_state(cx, completed, completed.len(), None);
}

#[gpui_kit::test]
fn enter_replaces_prefix_once_then_returns_to_newline(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "sel");
    editor.assert_state(cx, "sel", 3, Some("SELECT"));
    editor.press(cx, "enter");
    editor.assert_state(cx, "SELECT", 6, None);
    editor.press(cx, "enter");
    editor.assert_state(cx, "SELECT\n", 7, None);
}

#[gpui_kit::test]
fn escape_returns_tab_to_editor_indentation(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "sel");
    editor.assert_state(cx, "sel", 3, Some("SELECT"));
    editor.press(cx, "escape");
    editor.assert_state(cx, "sel", 3, None);
    editor.press(cx, "tab");
    let sql = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    let indent = sql.strip_prefix("sel").unwrap();
    assert!(!indent.is_empty() && indent.chars().all(|c| matches!(c, ' ' | '\t')));
    editor.assert_state(cx, &sql, sql.len(), None);
}

#[gpui_kit::test]
fn moving_caret_dismisses_completion(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "sel");
    editor.assert_state(cx, "sel", 3, Some("SELECT"));
    editor.press(cx, "left");
    editor.assert_state(cx, "sel", 2, None);
    editor.press(cx, "ctrl-space");
    editor.assert_state(cx, "sel", 2, Some("SELECT"));
    editor.press(cx, "tab");
    editor.assert_state(cx, "SELECT", 6, None);
}

#[gpui_kit::test]
fn ctrl_space_reopens_after_escape_and_blur_dismisses(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "sel");
    editor.assert_state(cx, "sel", 3, Some("SELECT"));
    editor.press(cx, "escape");
    editor.assert_state(cx, "sel", 3, None);
    editor.press(cx, "ctrl-space");
    editor.assert_state(cx, "sel", 3, Some("SELECT"));
    editor.dispatch(cx, |window, cx| window.blur(cx));
    editor.assert_state(cx, "sel", 3, None);
}

#[gpui_kit::test]
fn popup_avoids_first_middle_and_scrolled_lines(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    for lines in [0, 10, 20] {
        for _ in 0..lines {
            editor.press(cx, "enter");
        }
        editor.press(cx, "ctrl-space");
        editor.assert_popup_clear_of_current_line(cx);
        editor.press(cx, "escape");
    }
}

#[gpui_kit::test]
fn clicking_a_different_row_accepts_it_and_keeps_editor_focus(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "SELECT * FROM exa");
    editor.press(cx, "down");
    editor.assert_state(cx, "SELECT * FROM exa", 17, Some("example_b"));
    editor.dispatch(cx, |window, cx| window.click("sql-comp-0", cx));
    editor.assert_state(cx, "SELECT * FROM example_a", 23, None);
    editor.input(cx, " ");
    editor.assert_state(cx, "SELECT * FROM example_a ", 24, None);
}

#[gpui_kit::test]
fn wrapping_selection_scrolls_the_selected_row_into_view(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.press(cx, "ctrl-space");
    let count = cx.update(|cx| editor.view.read(cx).completions.len());
    assert!(count > 1);
    for (key, index) in [("up", count - 1), ("down", 0)] {
        editor.press(cx, key);
        cx.update_window(editor.window.into(), |_, window, cx| {
            let view = editor.view.read(cx);
            assert_eq!(view.selected_completion_idx, index);
            let scroll = &view.completion_scroll_handle;
            assert!(scroll.max_offset().y > px(0.));
            let row = window.find(format!("sql-comp-{index}")).bounds();
            let list = scroll.bounds();
            assert!(
                row.top() >= list.top() && row.bottom() <= list.bottom(),
                "选中项 {row:?} 未完整显示在候选列表 {list:?} 内"
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn object_warning_waits_for_completion_to_close(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "SELECT * FROM exa");
    editor.assert_state(cx, "SELECT * FROM exa", 17, Some("example_a"));
    cx.update(|cx| assert!(editor.view.read(cx).diagnostics.is_empty()));
    editor.press(cx, "escape");
    cx.update(|cx| assert_eq!(editor.view.read(cx).diagnostics[0].name, "exa"));
}

#[gpui_kit::test]
fn late_metadata_opens_only_at_the_requested_caret(cx: &mut TestAppContext) {
    for dismiss in [false, true] {
        let editor = EditorWindow::open(cx);
        let sql = "SELECT * FROM example_a a WHERE a.";
        editor.input(cx, sql);
        editor.assert_state(cx, sql, sql.len(), None);
        if dismiss {
            editor.press(cx, "escape");
        }
        editor.dispatch(cx, |_, cx| {
            editor.view.update(cx, |view, cx| {
                view.known_columns_map.insert(
                    ("main".into(), "example_a".into()),
                    (
                        "example_a".into(),
                        vec![super::JoinColumn {
                            name: "display_name".into(),
                            col_type: Some("TEXT".into()),
                        }],
                    ),
                );
                view.recompute_intelligence(false, cx);
                cx.notify();
            });
        });
        editor.assert_state(cx, sql, sql.len(), (!dismiss).then_some("display_name"));
        if !dismiss {
            editor.press(cx, "tab");
            let completed = format!("{sql}display_name");
            editor.assert_state(cx, &completed, completed.len(), None);
        }
    }
}

#[gpui_kit::test]
fn function_acceptance_leaves_caret_between_parentheses(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    editor.input(cx, "SELECT su");
    editor.assert_state(cx, "SELECT su", 9, Some("SUM()"));
    editor.press(cx, "tab");
    editor.assert_state(cx, "SELECT SUM()", 11, None);
    editor.input(cx, "1");
    editor.assert_state(cx, "SELECT SUM(1)", 12, None);
}

#[gpui_kit::test]
fn cmd_hover_and_cmd_click_jump_to_table_definition_and_goto_icon_is_removed(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    use zql_ui_shell::DocumentTabId;

    let editor = EditorWindow::open(cx);
    let sql = "SELECT * FROM ififiqsjk_report_plan";
    editor.dispatch(cx, |window, cx| {
        assert!(
            window.try_find("sql-ed-goto-def").is_none(),
            "top-right goto-definition icon must be removed"
        );
        editor
            .view
            .update(cx, |view, cx| view.set_sql(sql, window, cx));
    });

    let cmd_mod = if cfg!(target_os = "macos") {
        Modifiers {
            platform: true,
            ..Default::default()
        }
    } else {
        Modifiers {
            control: true,
            ..Default::default()
        }
    };

    let (table_pt, keyword_pt, trailing_space_pt) = cx
        .update_window(editor.window.into(), |_, _, cx| {
            let st = editor.view.read(cx).editor_state.read(cx);
            let tbl_start = sql.find("ififiqsjk_report_plan").unwrap();
            let tbl_bounds = st.range_to_bounds(&(tbl_start..sql.len())).unwrap();
            let kw_bounds = st.range_to_bounds(&(0..6)).unwrap();
            let trailing = gpui_kit::point(tbl_bounds.right() + px(48.0), tbl_bounds.center().y);
            (tbl_bounds.center(), kw_bounds.center(), trailing)
        })
        .unwrap();

    // 1. Cmd + hover over keyword or trailing empty space must not arm definition link
    editor.dispatch(cx, |window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(MouseMoveEvent {
                position: keyword_pt,
                pressed_button: None,
                modifiers: cmd_mod,
            }),
            cx,
        );
    });
    cx.update(|cx| assert!(editor.view.read(cx).hovered_def_ref.is_none()));

    editor.dispatch(cx, |window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(MouseMoveEvent {
                position: trailing_space_pt,
                pressed_button: None,
                modifiers: cmd_mod,
            }),
            cx,
        );
    });
    cx.update(|cx| assert!(editor.view.read(cx).hovered_def_ref.is_none()));

    // 2. Cmd + hover over table name highlights the exact identifier (even when not in first 200 sidebar items)
    editor.dispatch(cx, |window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(MouseMoveEvent {
                position: table_pt,
                pressed_button: None,
                modifiers: cmd_mod,
            }),
            cx,
        );
    });
    cx.update(|cx| {
        let hovered = editor
            .view
            .read(cx)
            .hovered_def_ref
            .clone()
            .expect("table reference should highlight under Cmd+hover");
        assert_eq!(hovered.name, "ififiqsjk_report_plan");
    });

    // 3. Cmd + click jumps directly to ObjectDetail tab and clears hover link
    editor.dispatch(cx, |window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: table_pt,
                modifiers: cmd_mod,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: table_pt,
                modifiers: cmd_mod,
                click_count: 1,
            }),
            cx,
        );
    });
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(view.hovered_def_ref.is_none());
        let app = view.app_state.read(cx);
        assert!(matches!(
            app.active_tab_id,
            Some(DocumentTabId::ObjectDetail { ref name, .. }) if name == "ififiqsjk_report_plan"
        ));
    });
}

#[gpui_kit::test]
fn editor_ignores_unrelated_updates_and_rechecks_replaced_catalog(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};

    let editor = EditorWindow::open(cx);
    editor.input(cx, "SELECT * FROM example_a;");
    let changes = Rc::new(Cell::new(0));
    let state = cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(view.diagnostics.is_empty());
        view.app_state.clone()
    });
    let observed = changes.clone();
    let _subscription =
        cx.update(|cx| cx.observe(&editor.view, move |_, _| observed.set(observed.get() + 1)));
    editor.dispatch(cx, |_, cx| {
        state.update(cx, |state, cx| {
            state.set_catalog(2, sample_catalog("main", &["other"]), cx);
        });
    });
    assert_eq!(changes.get(), 0);
    for (table, expected) in [("renamed", 1), ("example_a", 0)] {
        editor.dispatch(cx, |_, cx| {
            state.update(cx, |state, cx| {
                state.set_catalog(1, sample_catalog("main", &[table, "example_b"]), cx);
            });
        });
        cx.update(|cx| assert_eq!(editor.view.read(cx).diagnostics.len(), expected));
    }
    assert!(changes.get() >= 2);
}

#[gpui_kit::test]
fn format_whole_sql_after_blur_restores_focus_and_supports_cmd_z_undo_and_redo(
    cx: &mut TestAppContext,
) {
    let editor = EditorWindow::open(cx);
    let raw = "select id,name from example_a where id=1";
    editor.input(cx, raw);
    // Simulate clicking the top-right dock Format button (which blurs the editor first).
    editor.dispatch(cx, |window, cx| window.blur(cx));
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |view, cx| {
            view.format_sql(zql_core::DbType::MySql, window, cx);
        });
    });

    let formatted = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    assert_ne!(formatted, raw, "格式化应改变紧凑的单行 SQL");
    assert!(
        formatted.contains("SELECT") && formatted.contains('\n'),
        "格式化结果应包含规范关键字与换行: {formatted:?}"
    );

    let undo_key = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    let redo_key = if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    };

    // Immediately pressing Cmd+Z / Ctrl+Z without clicking back into the editor must undo the format.
    editor.press(cx, undo_key);
    let after_undo = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    assert_eq!(after_undo, raw, "格式化后直接按撤回应恢复原始 SQL");

    editor.press(cx, redo_key);
    let after_redo = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    assert_eq!(after_redo, formatted, "重做应恢复格式化后的 SQL");
}

#[gpui_kit::test]
fn format_selected_sql_supports_cmd_z_undo(cx: &mut TestAppContext) {
    let editor = EditorWindow::open(cx);
    let raw = "SELECT 1;\nselect a,b from example_a where a=2;";
    editor.input(cx, raw);
    let second_start = raw.find("select").unwrap();
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |view, cx| {
            view.editor_state.update(cx, |st, cx| {
                st.set_selected_range(second_start..raw.len(), cx)
            });
            view.format_sql(zql_core::DbType::MySql, window, cx);
        });
    });

    let formatted = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    assert!(formatted.starts_with("SELECT 1;\n"));
    assert_ne!(formatted, raw);

    let undo_key = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    editor.press(cx, undo_key);
    let after_undo = cx.update(|cx| editor.view.read(cx).sql_text(cx));
    assert_eq!(after_undo, raw, "局部选区格式化后按撤回应恢复原文本");
}

#[gpui_kit::test]
fn set_connection_switches_pure_rust_highlighter_dialect_and_preserves_status_colors(
    cx: &mut TestAppContext,
) {
    use zql_core::{ConnectionProfile, DbType, DriverMode, Environment, SshTunnelSummary};

    fn test_conn(id: i64, name: &str, db_type: DbType) -> ConnectionProfile {
        ConnectionProfile {
            id,
            name: name.to_string(),
            db_type,
            jdbc_url: "jdbc:sqlite::memory:".to_string(),
            username: String::new(),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: Vec::new(),
            default_schema: Some("main".to_string()),
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    let editor = EditorWindow::open(cx);
    cx.update(|cx| {
        zql_ui_shell::sync_gpui_theme(zql_ui_shell::ThemeMode::Light, cx);
        let warn_color = gpui_kit::component::theme::Theme::global(cx)
            .highlight_theme
            .style
            .status
            .warning(cx);
        assert!(
            warn_color.a > 0.0,
            "移除 tree-sitter-sql 后诊断波浪线状态色仍须保持非透明: {warn_color:?}"
        );
    });

    editor.dispatch(cx, |_, cx| {
        let app_state = editor.view.read(cx).app_state.clone();
        app_state.update(cx, |st, cx| {
            st.connections = vec![
                test_conn(1, "pg-dev", DbType::PostgreSql),
                test_conn(2, "mysql-dev", DbType::MySql),
            ];
            cx.notify();
        });
    });
    editor.input(
        cx,
        "-- 方言切换验证\nSELECT 'C:\\temp\\', COUNT(*), :uid FROM ghost_tbl;",
    );
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert_eq!(view.highlight_handle.db_type(), Some(DbType::PostgreSql));
        assert!(
            view.diagnostics.iter().any(|d| d.name == "ghost_tbl"),
            "未知表诊断应正常产出"
        );
    });

    editor.dispatch(cx, |_, cx| {
        editor.view.update(cx, |view, cx| {
            view.set_connection(2, Some("main".into()), cx);
        });
    });
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).highlight_handle.db_type(),
            Some(DbType::MySql),
            "切换连接后 SQL 编辑器高亮方言应同步更新为 MySQL"
        );
    });
}

#[gpui_kit::test]
fn tab_schema_is_isolated_from_sidebar_supports_cross_schema_dot_and_recovers_on_activate(
    cx: &mut TestAppContext,
) {
    use std::time::Instant;
    use zql_ui_shell::DocumentTabId;

    cx.update(gpui_kit::init);
    cx.update(zql_ui_shell::register_keybindings);

    let cat_with_schemas = |active: &str, tables: &[&str]| {
        let mut cat = sample_catalog(active, tables);
        cat.schemas = vec!["s1".into(), "s2".into()];
        cat
    };

    let mut view_slot = None;
    let mut state_slot = None;
    let window = cx.open_window(size(px(880.), px(480.)), |window, cx| {
        let engine = Arc::new(EngineHub::new(
            Arc::new(Store::open_in_memory("editor-schema-isolation-test").unwrap()),
            Arc::new(DialectRegistry::default()),
        ));
        let state = cx.new(|_| AppState::new(None));
        state.update(cx, |s, cx| {
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("s1".into());
            s.set_connection_namespaces(1, vec!["s1".into(), "s2".into()], cx);
            s.set_catalog(1, cat_with_schemas("s1", &["sidebar_only_tbl"]), cx);
            s.set_schema_catalog(
                1,
                Some("s2".into()),
                Arc::new(cat_with_schemas("s2", &["tab_s2_orders"])),
                cx,
            );
        });
        let editor = cx.new(|cx| {
            SqlEditorView::new(
                1,
                Some("s2".into()),
                engine,
                state.clone(),
                None,
                window,
                cx,
            )
            .with_tab_id(DocumentTabId::Sql("tab-s2".into()))
        });
        view_slot = Some(editor.clone());
        state_slot = Some(state);
        Root::new(editor, window, cx)
    });
    let editor = EditorWindow {
        window,
        view: view_slot.unwrap(),
    };
    let state = state_slot.unwrap();
    editor.dispatch(cx, |window, _| window.activate_window());
    editor.dispatch(cx, |window, cx| {
        window.click(("input", editor.view.read(cx).editor_state.entity_id()), cx);
    });

    // 1. Tab on S2 completes S2 tables even though sidebar is on S1
    editor.input(cx, "SELECT * FROM tab_s2");
    editor.assert_state(cx, "SELECT * FROM tab_s2", 20, Some("tab_s2_orders"));

    // 2. F12 object lookup must NOT fall back to sidebar's S1 catalog
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(
            view.find_catalog_object(None, "tab_s2_orders", cx)
                .is_some()
        );
        assert!(
            view.find_catalog_object(None, "sidebar_only_tbl", cx)
                .is_none(),
            "F12 跳转定义绝不能回退到左侧栏不同 Schema 的目录"
        );
    });

    // 3. Switching sidebar schema does NOT drift the tab's schema or completions
    editor.dispatch(cx, |_, cx| {
        state.update(cx, |s, cx| {
            s.explorer_schema = Some("s1".into());
            s.set_catalog(1, cat_with_schemas("s1", &["sidebar_refreshed_tbl"]), cx);
        });
    });
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert_eq!(view.metadata_schema.as_deref(), Some("s2"));
        assert!(
            view.completions.iter().any(|c| c.label == "tab_s2_orders")
                && !view
                    .completions
                    .iter()
                    .any(|c| c.label == "sidebar_refreshed_tbl")
        );
    });

    // 4. Cross-schema dot completion (`s1.sidebar_`) resolves from shared `schema_catalogs`
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |v, cx| v.set_sql("", window, cx));
    });
    editor.input(cx, "SELECT * FROM s1.sidebar_");
    editor.assert_state(
        cx,
        "SELECT * FROM s1.sidebar_",
        "SELECT * FROM s1.sidebar_".len(),
        Some("sidebar_refreshed_tbl"),
    );

    // 5. `on_tab_activated` clears failed fetch cooldown immediately
    editor.dispatch(cx, |_, cx| {
        editor.view.update(cx, |v, cx| {
            v.catalog_fetch_failed_at = Some(Instant::now());
            v.on_tab_activated(cx);
            assert!(v.catalog_fetch_failed_at.is_none());
        });
    });
}

#[gpui_kit::test]
fn unset_execution_schema_does_not_drift_to_sidebar_schema(cx: &mut TestAppContext) {
    use zql_core::{ConnectionProfile, DbType, DriverMode, Environment, SshTunnelSummary};

    cx.update(gpui_kit::init);
    cx.update(zql_ui_shell::register_keybindings);

    let mut view_slot = None;
    let mut state_slot = None;
    let window = cx.open_window(size(px(880.), px(480.)), |window, cx| {
        let engine = Arc::new(EngineHub::new(
            Arc::new(Store::open_in_memory("editor-unset-schema-test").unwrap()),
            Arc::new(DialectRegistry::default()),
        ));
        let state = cx.new(|_| AppState::new(None));
        state.update(cx, |s, cx| {
            s.connections = vec![ConnectionProfile {
                id: 1,
                name: "pg-dev".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/demo".into(),
                username: "postgres".into(),
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: Vec::new(),
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: SshTunnelSummary::default(),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }];
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("analytics".into());
            let mut analytics = sample_catalog("analytics", &["sidebar_analytics_tbl"]);
            analytics.schemas = vec!["public".into(), "analytics".into()];
            s.set_catalog(1, analytics, cx);
            let mut public_cat = sample_catalog("public", &["default_public_tbl"]);
            public_cat.schemas = vec!["public".into(), "analytics".into()];
            s.set_schema_catalog(1, Some("public".into()), Arc::new(public_cat), cx);
        });
        let editor =
            cx.new(|cx| SqlEditorView::new(1, None, engine, state.clone(), None, window, cx));
        view_slot = Some(editor.clone());
        state_slot = Some(state);
        Root::new(editor, window, cx)
    });
    let editor = EditorWindow {
        window,
        view: view_slot.unwrap(),
    };
    let _state = state_slot.unwrap();
    editor.dispatch(cx, |window, _| window.activate_window());
    editor.dispatch(cx, |window, cx| {
        window.click(("input", editor.view.read(cx).editor_state.entity_id()), cx);
    });

    // Even with `execution_schema == None` and sidebar browsing `analytics`, tab resolves the
    // connection's own default (`public`), NOT sidebar's `analytics`.
    editor.input(cx, "SELECT * FROM default_p");
    editor.assert_state(
        cx,
        "SELECT * FROM default_p",
        "SELECT * FROM default_p".len(),
        Some("default_public_tbl"),
    );
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert_eq!(view.metadata_schema.as_deref(), Some("public"));
        assert!(
            !view
                .completions
                .iter()
                .any(|c| c.label == "sidebar_analytics_tbl")
        );
    });
}

#[gpui_kit::test]
fn unset_schema_with_empty_namespaces_never_adopts_sidebar_catalog(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    use zql_core::{ConnectionProfile, DbType, DriverMode, Environment, SshTunnelSummary};

    cx.update(gpui_kit::init);
    cx.update(zql_ui_shell::register_keybindings);

    let mut view_slot = None;
    let mut state_slot = None;
    let window = cx.open_window(size(px(880.), px(480.)), |window, cx| {
        let engine = Arc::new(EngineHub::new(
            Arc::new(Store::open_in_memory("editor-unset-empty-ns-test").unwrap()),
            Arc::new(DialectRegistry::default()),
        ));
        let state = cx.new(|_| AppState::new(None));
        state.update(cx, |s, cx| {
            s.connections = vec![ConnectionProfile {
                id: 1,
                name: "pg-dev".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/demo".into(),
                username: "postgres".into(),
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: Vec::new(),
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: SshTunnelSummary::default(),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }];
            s.active_connection_id = Some(1);
            s.explorer_schema = Some("analytics".into());
            // Sidebar already loaded `analytics`, while namespaces for conn 1 have not populated yet
            let mut analytics = sample_catalog("analytics", &["sidebar_analytics_tbl"]);
            analytics.schemas.clear();
            s.set_catalog(1, analytics, cx);
        });
        let editor =
            cx.new(|cx| SqlEditorView::new(1, None, engine, state.clone(), None, window, cx));
        view_slot = Some(editor.clone());
        state_slot = Some(state);
        Root::new(editor, window, cx)
    });
    let editor = EditorWindow {
        window,
        view: view_slot.unwrap(),
    };
    let state = state_slot.unwrap();
    editor.dispatch(cx, |window, _| window.activate_window());
    editor.dispatch(cx, |window, cx| {
        window.click(("input", editor.view.read(cx).editor_state.entity_id()), cx);
    });

    // Must NOT hydrate `tab_schema_catalog` from sidebar's `analytics` catalog
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(view.metadata_schema.is_none());
        assert!(
            view.tab_schema_catalog.is_none(),
            "未解析页签 Schema 且命名空间为空时，绝不能预水合侧栏 analytics 目录"
        );
    });

    editor.input(cx, "SELECT * FROM sidebar_an");
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(
            !view
                .completions
                .iter()
                .any(|c| c.label == "sidebar_analytics_tbl"),
            "未解析页签 Schema 时绝不能补全侧栏 analytics 的表"
        );
    });

    // Switching sidebar to another schema (`billing`) must NOT jitter `AnalysisInputs` or leak
    let notify_count = Rc::new(Cell::new(0usize));
    let observed = notify_count.clone();
    let _sub =
        cx.update(|cx| cx.observe(&editor.view, move |_, _| observed.set(observed.get() + 1)));
    editor.dispatch(cx, |_, cx| {
        state.update(cx, |s, cx| {
            s.explorer_schema = Some("billing".into());
            let mut billing = sample_catalog("billing", &["sidebar_billing_tbl"]);
            billing.schemas.clear();
            s.set_catalog(1, billing, cx);
        });
    });
    assert_eq!(
        notify_count.get(),
        0,
        "侧栏切换其他 Schema 不应引起 execution_schema == None 的页签 AnalysisInputs 抖动"
    );
    cx.update(|cx| {
        let view = editor.view.read(cx);
        assert!(view.tab_schema_catalog.is_none());
    });
}

#[gpui_kit::test]
fn p0_editor_shortcuts_batch_comment_lines_case_and_find_replace_work_end_to_end(
    cx: &mut TestAppContext,
) {
    let editor = EditorWindow::open(cx);
    let mod_key =
        |mac: &'static str, other: &'static str| if cfg!(target_os = "macos") { mac } else { other };

    // 1. Batch line comment (`Cmd+/` / `Ctrl+/`) across multiple selected lines + single-step undo
    let multi_sql = "SELECT id\nFROM users\nWHERE active = 1";
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |v, cx| {
            v.set_sql(multi_sql, window, cx);
            v.editor_state.update(cx, |st, cx| {
                st.set_selected_range(0..multi_sql.len(), cx);
                st.focus(window, cx);
            });
        });
    });

    editor.press(cx, mod_key("cmd-/", "ctrl-/"));
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "-- SELECT id\n-- FROM users\n-- WHERE active = 1"
        );
    });

    // Second toggle uncomments all lines back
    editor.press(cx, mod_key("cmd-/", "ctrl-/"));
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), multi_sql);
    });

    // Single-step Undo restores the commented state atomically
    editor.press(cx, mod_key("cmd-z", "ctrl-z"));
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "-- SELECT id\n-- FROM users\n-- WHERE active = 1"
        );
    });

    // 2. Block comment (`Alt+Shift+A`) wraps and unwraps selection
    let block_sql = "SELECT a, b FROM users";
    let lo = block_sql.find("a, b").unwrap();
    let hi = lo + 4;
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |v, cx| {
            v.set_sql(block_sql, window, cx);
            v.editor_state.update(cx, |st, cx| {
                st.set_selected_range(lo..hi, cx);
                st.focus(window, cx);
            });
        });
    });
    editor.press(cx, "alt-shift-a");
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "SELECT /* a, b */ FROM users"
        );
    });
    editor.press(cx, "alt-shift-a");
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), block_sql);
    });

    // 3. Duplicate line (`Cmd+Shift+D` / `Ctrl+Shift+D`), move line up/down (`Alt+Up/Down`),
    //    join lines (`Ctrl+Shift+J`), delete line (`Cmd+Shift+K` / `Ctrl+Shift+K`), toggle case (`Cmd+Shift+U` / `Ctrl+Shift+U`)
    let line_sql = "select 1\nselect 2";
    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |v, cx| {
            v.set_sql(line_sql, window, cx);
            v.editor_state.update(cx, |st, cx| {
                st.set_selected_range(2..2, cx);
                st.focus(window, cx);
            });
        });
    });
    editor.press(cx, mod_key("shift-cmd-u", "ctrl-shift-u"));
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), "SELECT 1\nselect 2");
    });

    editor.press(cx, mod_key("shift-cmd-d", "ctrl-shift-d"));
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "SELECT 1\nSELECT 1\nselect 2"
        );
    });

    editor.press(cx, "alt-down");
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "SELECT 1\nselect 2\nSELECT 1"
        );
    });

    editor.press(cx, "alt-up");
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "SELECT 1\nSELECT 1\nselect 2"
        );
    });

    editor.press(cx, mod_key("shift-cmd-k", "ctrl-shift-k"));
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), "SELECT 1\nselect 2");
    });

    editor.dispatch(cx, |window, cx| {
        let ed_state = editor.view.read(cx).editor_state.clone();
        ed_state.update(cx, |st, cx| {
            st.set_selected_range(0..0, cx);
            st.focus(window, cx);
        });
    });
    editor.press(cx, "ctrl-shift-j");
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), "SELECT 1 select 2");
    });

    // 4. Find & Replace (`Alt+Cmd+F` on macOS / `Ctrl+H` elsewhere) opens SearchPanel in replace mode
    editor.press(cx, mod_key("alt-cmd-f", "ctrl-h"));
    cx.update(|cx| {
        let session = editor.view.read(cx).editor_state.read(cx).search_session();
        assert!(session.open, "find & replace shortcut must open search panel");
        assert!(
            session.replace_mode,
            "find & replace shortcut must enable replace mode"
        );
    });
}

#[gpui_kit::test]
fn p0_editor_shortcuts_honor_runtime_custom_overrides_and_readonly_guard(
    cx: &mut TestAppContext,
) {
    use std::collections::BTreeMap;

    let editor = EditorWindow::open(cx);
    let mod_key =
        |mac: &'static str, other: &'static str| if cfg!(target_os = "macos") { mac } else { other };

    // Rebind line comment, duplicate line, and find/replace at runtime (mirroring Settings panel)
    let mut overrides = BTreeMap::new();
    overrides.insert("sql.toggle_comment".into(), "alt-cmd-c".into());
    overrides.insert("sql.duplicate_line".into(), "alt-cmd-d".into());
    overrides.insert("sql.find_replace".into(), "alt-cmd-r".into());
    editor.dispatch(cx, |_, cx| {
        zql_ui_shell::register_keybindings_with_overrides(&overrides, cx);
    });

    editor.dispatch(cx, |window, cx| {
        editor.view.update(cx, |v, cx| {
            v.set_sql("SELECT 42", window, cx);
            v.editor_state.update(cx, |st, cx| {
                st.set_selected_range(0..0, cx);
                st.focus(window, cx);
            });
        });
    });

    // Old default `cmd-/` / `ctrl-/` no longer comments after customization
    editor.press(cx, mod_key("cmd-/", "ctrl-/"));
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), "SELECT 42");
    });

    // New custom binding `alt-cmd-c` comments cleanly
    editor.press(cx, "alt-cmd-c");
    cx.update(|cx| {
        assert_eq!(editor.view.read(cx).sql_text(cx), "-- SELECT 42");
    });

    // New custom binding `alt-cmd-d` duplicates line
    editor.press(cx, "alt-cmd-d");
    cx.update(|cx| {
        assert_eq!(
            editor.view.read(cx).sql_text(cx),
            "-- SELECT 42\n-- SELECT 42"
        );
    });

    // New custom binding `alt-cmd-r` opens Find & Replace
    editor.press(cx, "alt-cmd-r");
    cx.update(|cx| {
        let session = editor.view.read(cx).editor_state.read(cx).search_session();
        assert!(session.open && session.replace_mode);
    });
}

#[gpui_kit::test]
fn readonly_sql_editor_rejects_p0_edit_actions_while_allowing_find(cx: &mut TestAppContext) {
    use gpui_kit::{
        InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
        component::input::{Editor, EditorState},
        div,
    };
    use zql_ui_shell::{bind_sql_editor_actions, configure_sql_editor};

    struct ReadonlyHarness {
        editor: Entity<EditorState>,
        app_state: Entity<AppState>,
    }

    impl Render for ReadonlyHarness {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui_kit::Context<Self>,
        ) -> impl IntoElement {
            bind_sql_editor_actions(
                div().id("ro-sql-host").size_full(),
                self.editor.clone(),
                self.app_state.clone(),
            )
            .child(Editor::new(&self.editor).h_full().readonly(true))
        }
    }

    cx.update(gpui_kit::init);
    cx.update(zql_ui_shell::register_keybindings);

    let mut ed_slot = None;
    let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
        let app_state = cx.new(|_| AppState::new(None));
        let editor = cx.new(|cx| {
            configure_sql_editor(EditorState::new(window, cx), None)
                .searchable(true)
                .default_value("SELECT 42")
        });
        ed_slot = Some(editor.clone());
        let view = cx.new(|_| ReadonlyHarness { editor, app_state });
        Root::new(view, window, cx)
    });
    let editor = ed_slot.unwrap();
    let mod_key =
        |mac: &'static str, other: &'static str| if cfg!(target_os = "macos") { mac } else { other };

    cx.update_window(window.into(), |_, window, cx| {
        window.activate_window();
        window.render_frame(cx);
        editor.update(cx, |st, cx| {
            st.set_selected_range(0..9, cx);
            st.focus(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();

    // Every mutating P0 shortcut must be a no-op on a readonly editor
    for key in [
        mod_key("cmd-/", "ctrl-/"),
        "alt-shift-a",
        mod_key("shift-cmd-d", "ctrl-shift-d"),
        mod_key("shift-cmd-k", "ctrl-shift-k"),
        mod_key("shift-cmd-u", "ctrl-shift-u"),
    ] {
        cx.update_window(window.into(), |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                editor.read(cx).value().as_ref(),
                "SELECT 42",
                "readonly editor must reject {key}"
            );
        });
    }

    // Find (`Cmd+F` / `Ctrl+F`) still works on readonly editors (with replace disabled)
    cx.update_window(window.into(), |_, window, cx| {
        window.press(mod_key("cmd-f", "ctrl-f"), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let session = editor.read(cx).search_session();
        assert!(session.open, "find must open on readonly editor");
        assert!(!session.replace_mode, "readonly editor must not open replace mode");
    });
}
