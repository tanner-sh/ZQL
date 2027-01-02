//! 桌面与 Web 共享的全局工作台快捷键兜底注册。
//!
//! 即便瞬态弹层或卸载控件导致窗口焦点短暂脱离 [`WorkbenchRootView`]，全局快捷键仍可路由回
//! 工作台根视图，同时严格遵守阻塞浮层门禁（P1-6 / UI-02）与内层下拉单层关闭守卫
//! (`GlobalState::is_in_deferred_context`)。

use crate::workbench::WorkbenchRootView;
use gpui_kit::{App, WeakEntity};
use std::cell::RefCell;
use std::rc::Rc;
use zql_ui_shell::shortcuts::{
    ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ActivateTab9, CloseActiveTab, CloseModal, NewSqlTab,
    OpenCommandPalette, OpenManagementCenter, OpenObjectSearch, ToggleExplorer, ToggleTheme,
};

/// 注册跨端全局工作台动作兜底（不含桌面原生窗口/退出动作）。
pub fn register_global_workbench_actions(
    root_slot: Rc<RefCell<Option<WeakEntity<WorkbenchRootView>>>>,
    cx: &mut App,
) {
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &ToggleExplorer, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                let _ = weak.update(cx, |root, cx| {
                    if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                        return;
                    }
                    root.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                });
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &ToggleTheme, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                let _ = weak.update(cx, |root, cx| {
                    if root.has_blocking_overlay(cx) {
                        return;
                    }
                    root.app_state.update(cx, |s, cx| s.toggle_theme(cx));
                });
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &OpenCommandPalette, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = weak.update(cx, |root, cx| {
                            if !root.is_login_gate_active(cx) {
                                root.toggle_command_palette_action(Some(window), cx);
                            }
                        });
                    });
                } else {
                    let _ = weak.update(cx, |root, cx| {
                        if !root.is_login_gate_active(cx) {
                            root.toggle_command_palette_action(None, cx);
                        }
                    });
                }
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &OpenObjectSearch, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = weak.update(cx, |root, cx| {
                            if !root.is_login_gate_active(cx) {
                                root.toggle_object_search_action(Some(window), cx);
                            }
                        });
                    });
                } else {
                    let _ = weak.update(cx, |root, cx| {
                        if !root.is_login_gate_active(cx) {
                            root.toggle_object_search_action(None, cx);
                        }
                    });
                }
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &OpenManagementCenter, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                let _ = weak.update(cx, |root, cx| {
                    if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                        return;
                    }
                    root.app_state.update(cx, |s, cx| {
                        s.open_settings(None, cx);
                    });
                });
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &NewSqlTab, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                let _ = weak.update(cx, |root, cx| {
                    if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                        return;
                    }
                    root.open_new_sql_tab_action(cx);
                });
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &CloseActiveTab, cx: &mut App| {
            if let Some(weak) = slot.borrow().as_ref() {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = weak.update(cx, |root, cx| {
                            if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                                return;
                            }
                            root.close_active_tab_action(Some(window), cx);
                        });
                    });
                } else {
                    let _ = weak.update(cx, |root, cx| {
                        if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                            return;
                        }
                        root.close_active_tab_action(None, cx);
                    });
                }
            }
        });
    }
    {
        let slot = root_slot.clone();
        cx.on_action(move |_: &CloseModal, cx: &mut App| {
            if gpui_kit::component::GlobalState::is_in_deferred_context(cx) {
                return;
            }
            if let Some(weak) = slot.borrow().as_ref() {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = weak.update(cx, |root, cx| {
                            root.close_topmost_modal(window, cx);
                        });
                    });
                } else {
                    let _ = weak.update(cx, |root, cx| {
                        root.app_state.update(cx, |s, cx| s.close_all_modals(cx));
                    });
                }
            }
        });
    }
    macro_rules! bind_global_tab_switch {
        ($action:ty, $idx:expr) => {{
            let slot = root_slot.clone();
            cx.on_action(move |_: &$action, cx: &mut App| {
                if let Some(weak) = slot.borrow().as_ref() {
                    let _ = weak.update(cx, |root, cx| {
                        if root.is_login_gate_active(cx) || root.has_blocking_overlay(cx) {
                            return;
                        }
                        root.app_state
                            .update(cx, |s, cx| s.activate_tab_index($idx, cx));
                    });
                }
            });
        }};
    }
    bind_global_tab_switch!(ActivateTab1, 0);
    bind_global_tab_switch!(ActivateTab2, 1);
    bind_global_tab_switch!(ActivateTab3, 2);
    bind_global_tab_switch!(ActivateTab4, 3);
    bind_global_tab_switch!(ActivateTab5, 4);
    bind_global_tab_switch!(ActivateTab6, 5);
    bind_global_tab_switch!(ActivateTab7, 6);
    bind_global_tab_switch!(ActivateTab8, 7);
    bind_global_tab_switch!(ActivateTab9, 8);
}
