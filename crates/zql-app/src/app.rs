use crate::menus::{
    CloseWindow, HideApp, HideOtherApps, MinimizeWindow, QuitApp, ShowAllApps, ZoomWindow,
    register_app_keybindings, sync_menus,
};
use crate::runtime::DesktopRuntime;
use crate::workbench::WorkbenchRootView;
use gpui_kit::{
    App, AppContext as _, Bounds, Focusable as _, TaskExt as _, TitlebarOptions, WeakEntity,
    WindowBounds, WindowOptions, component::TitleBar, point, px, size,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use zql_store::{PreferencesStore, UserPreferences};
use zql_ui_shell::{
    AppState, TRAFFIC_LIGHT_X, TRAFFIC_LIGHT_Y, ThemeMode, register_keybindings_with_overrides,
    shortcuts::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseActiveTab, CloseModal, NewSqlTab,
        OpenCommandPalette, OpenManagementCenter, OpenObjectSearch, ToggleExplorer, ToggleTheme,
    },
    sync_gpui_theme_with_source,
};

pub const WINDOW_DEFAULT_WIDTH: f32 = 1440.0;
pub const WINDOW_DEFAULT_HEIGHT: f32 = 920.0;
pub const WINDOW_MIN_WIDTH: f32 = 1040.0;
pub const WINDOW_MIN_HEIGHT: f32 = 700.0;

/// Parse an optional `WxH` window size override from `ZQL_WINDOW_SIZE` (e.g. `1080x760`).
pub fn parse_window_size_override(raw: &str) -> Option<(f32, f32)> {
    let trimmed = raw.trim();
    let (w_str, h_str) = trimmed
        .split_once('x')
        .or_else(|| trimmed.split_once('X'))?;
    let w = w_str.trim().parse::<f32>().ok()?;
    let h = h_str.trim().parse::<f32>().ok()?;
    if !w.is_finite() || !h.is_finite() || w < 640.0 || h < 480.0 || w > 7680.0 || h > 4320.0 {
        return None;
    }
    Some((w, h))
}

/// Determine whether automatic startup update check should run (P2-9):
/// must be enabled by user preference `auto_check_updates`, not in automated quit smoke mode,
/// and not in debug builds.
pub(crate) fn should_auto_check_updates_on_startup(
    auto_check_updates: bool,
    quit_after_ms: Option<u64>,
    is_debug: bool,
) -> bool {
    auto_check_updates && quit_after_ms.is_none() && !is_debug
}

/// Launch the native GPUI desktop application bound to `runtime`.
pub fn run_desktop_app(runtime: DesktopRuntime, preloaded_prefs: Option<UserPreferences>) {
    // Enter the shared Tokio runtime on the GPUI main thread so all sibling UI crates
    // (`zql-ui-sql`, `zql-ui-table`, `zql-ui-mgmt`) share the exact same runtime handle.
    let _rt_guard = runtime.tokio_rt.enter();

    let services = runtime.services.clone();
    let tokio_rt = runtime.tokio_rt.clone();
    let shutdown_handle = runtime.shutdown_handle();
    let prefs_path = runtime.home.preferences_path();
    let server_base_url = runtime.server_base_url.clone();

    let quit_after_ms = std::env::var("ZQL_QUIT_AFTER_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0);

    let theme_override = std::env::var("ZQL_THEME")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .and_then(|v| match v.as_str() {
            "light" => Some(ThemeMode::Light),
            "dark" => Some(ThemeMode::Dark),
            _ => None,
        });

    let window_size_override = std::env::var("ZQL_WINDOW_SIZE")
        .ok()
        .and_then(|v| parse_window_size_override(&v));

    gpui_kit::application()
        .with_assets(crate::assets::ZqlAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);

            let prefs_store = PreferencesStore::new(prefs_path.clone());
            let mut initial_state =
                AppState::new_with_preloaded_prefs(Some(prefs_store), preloaded_prefs);
            if let Some(mode) = theme_override {
                initial_state.theme_mode = mode;
                initial_state.theme_follow_system = false;
            }
            // Bind app-level and shell-level shortcuts BEFORE building OS menus so every
            // native NSMenuItem picks up its effective key equivalent (⌘Q, ⌘W, ⌘,, ⌘H, ⌘M…).
            let initial_locale = initial_state.locale();
            register_app_keybindings(cx);
            register_keybindings_with_overrides(&initial_state.custom_shortcuts, cx);
            sync_menus(initial_locale, cx);
            sync_gpui_theme_with_source(
                initial_state.theme_mode,
                initial_state.theme_follow_system,
                initial_state.editor_font_family.as_deref(),
                initial_state.editor_font_size,
                cx,
            );

            let app_state = cx.new(|_| initial_state);
            let root_slot: Rc<RefCell<Option<WeakEntity<WorkbenchRootView>>>> =
                Rc::new(RefCell::new(None));

            // Global app-level shortcut fallbacks: even if a transient popover/unmounted widget
            // leaves window focus outside `WorkbenchRootView`, global shortcuts still fire and
            // heal focus back into the workbench — while strictly respecting blocking overlays (P1-6/UI-02).
            {
                let slot = root_slot.clone();
                cx.on_action(move |_: &ToggleExplorer, cx: &mut App| {
                    if let Some(weak) = slot.borrow().as_ref() {
                        let _ = weak.update(cx, |root, cx| {
                            if root.has_blocking_overlay(cx) {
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
                                    root.toggle_command_palette_action(Some(window), cx);
                                });
                            });
                        } else {
                            let _ = weak.update(cx, |root, cx| {
                                root.toggle_command_palette_action(None, cx);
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
                                    root.toggle_object_search_action(Some(window), cx);
                                });
                            });
                        } else {
                            let _ = weak.update(cx, |root, cx| {
                                root.toggle_object_search_action(None, cx);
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
                            if root.has_blocking_overlay(cx) {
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
                            if root.has_blocking_overlay(cx) {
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
                                    if root.has_blocking_overlay(cx) {
                                        return;
                                    }
                                    root.close_active_tab_action(Some(window), cx);
                                });
                            });
                        } else {
                            let _ = weak.update(cx, |root, cx| {
                                if root.has_blocking_overlay(cx) {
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
                cx.on_action(move |_: &CloseWindow, cx: &mut App| {
                    if let Some(weak) = slot.borrow().as_ref() {
                        if let Some(win) = cx.active_window() {
                            let _ = win.update(cx, |_, window, cx| {
                                let _ = weak.update(cx, |root, cx| {
                                    root.request_close_window_or_hide(Some(window), cx);
                                });
                            });
                        } else {
                            let _ = weak.update(cx, |root, cx| {
                                root.request_close_window_or_hide(None, cx);
                            });
                        }
                    }
                });
            }
            cx.on_action(move |_: &HideApp, cx: &mut App| {
                cx.hide();
            });
            cx.on_action(move |_: &HideOtherApps, cx: &mut App| {
                cx.hide_other_apps();
            });
            cx.on_action(move |_: &ShowAllApps, cx: &mut App| {
                cx.unhide_other_apps();
            });
            cx.on_action(move |_: &MinimizeWindow, cx: &mut App| {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, _| window.minimize_window());
                }
            });
            cx.on_action(move |_: &ZoomWindow, cx: &mut App| {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, _| window.zoom_window());
                }
            });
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
                                if root.has_blocking_overlay(cx) {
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

            // Global Cmd/Ctrl+Q fallback routing through WorkbenchRootView's Quit Guard
            {
                let slot = root_slot.clone();
                let shutdown = shutdown_handle.clone();
                cx.on_action(move |_: &QuitApp, cx: &mut App| {
                    let allow = slot
                        .borrow()
                        .as_ref()
                        .and_then(|weak| weak.update(cx, |root, cx| root.request_quit(cx)).ok())
                        .unwrap_or_else(|| {
                            shutdown.shutdown();
                            true
                        });
                    if allow {
                        cx.quit();
                    } else {
                        // Ensure the quit-confirmation dialog is visible even if the window was hidden.
                        cx.activate(true);
                        if let Some(win) = cx.windows().into_iter().next() {
                            let _ = win.update(cx, |_, window, _| window.activate_window());
                        }
                    }
                });
            }

            let (win_w, win_h) =
                window_size_override.unwrap_or((WINDOW_DEFAULT_WIDTH, WINDOW_DEFAULT_HEIGHT));
            let min_w = WINDOW_MIN_WIDTH.min(win_w);
            let min_h = WINDOW_MIN_HEIGHT.min(win_h);
            let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ZQL".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(TRAFFIC_LIGHT_X), px(TRAFFIC_LIGHT_Y))),
                }),
                ..TitleBar::window_options()
            };

            let services_for_win = services.clone();
            let rt_for_win = tokio_rt.clone();
            let shutdown_for_win = shutdown_handle.clone();
            let url_for_win = server_base_url.clone();
            let slot_for_win = root_slot.clone();

            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let root = cx.new(|cx| {
                    WorkbenchRootView::new(
                        app_state.clone(),
                        services_for_win.clone(),
                        rt_for_win.clone(),
                        shutdown_for_win.clone(),
                        url_for_win.clone(),
                        window,
                        cx,
                    )
                });
                let root_weak = root.downgrade();
                *slot_for_win.borrow_mut() = Some(root_weak.clone());

                let focus = root.read(cx).focus_handle(cx);
                window.focus(&focus, cx);

                let auto_check_updates = app_state.read(cx).auto_check_updates;
                let has_visual_script = std::env::var("ZQL_VISUAL_SCRIPT")
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty());
                if !has_visual_script
                    && should_auto_check_updates_on_startup(
                        auto_check_updates,
                        quit_after_ms,
                        cfg!(debug_assertions),
                    )
                {
                    crate::updates::check_updates_into_state(
                        app_state.clone(),
                        rt_for_win.clone(),
                        false,
                        auto_check_updates,
                        window,
                        cx,
                    );
                }
                // 将系统托盘图标 CPU 超采样光栅化与菜单注册延后至首窗口构建之后，不阻塞冷启动首帧呈现。
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if std::env::var("ZQL_TRAY").as_deref() != Ok("0") {
                    let app_state_tray = app_state.clone();
                    let url_for_tray = url_for_win.clone();
                    let root_for_tray = root_weak.clone();
                    window.defer(cx, move |window, cx| {
                        let tray_locale = app_state_tray.read(cx).locale();
                        let tray_handle =
                            crate::tray::install(window, cx, &url_for_tray, tray_locale);
                        let tray_available = tray_handle.is_some();
                        let _ = root_for_tray.update(cx, |r, _| {
                            r.set_tray_available(tray_available);
                            r.set_tray_handle(tray_handle);
                        });
                    });
                }

                let shutdown_for_close = shutdown_for_win.clone();
                window.on_window_should_close(cx, move |_window, cx| {
                    let tray_available = root_weak
                        .read_with(cx, |root, _| root.tray_available())
                        .unwrap_or(false);
                    if tray_available {
                        app_state.read(cx).flush_sql_session();
                        #[cfg(target_os = "macos")]
                        cx.hide();
                        #[cfg(not(target_os = "macos"))]
                        _window.minimize_window();
                        return false;
                    }
                    let should_close = root_weak
                        .update(cx, |root, cx| root.request_quit(cx))
                        .unwrap_or_else(|_| {
                            shutdown_for_close.shutdown();
                            true
                        });
                    if should_close {
                        cx.quit();
                    }
                    should_close
                });

                root
            })
            .detach_and_log_err(cx);

            // Optional automated smoke-test auto-quit timer (`ZQL_QUIT_AFTER_MS`)
            if let Some(ms) = quit_after_ms {
                let shutdown_for_timer = shutdown_handle.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(ms))
                        .await;
                    shutdown_for_timer.shutdown();
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }

            cx.activate(true);
        });

    runtime.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_window_size_override_accepts_valid_wxh() {
        assert_eq!(
            parse_window_size_override("1080x760"),
            Some((1080.0, 760.0))
        );
        assert_eq!(
            parse_window_size_override(" 1180X740 "),
            Some((1180.0, 740.0))
        );
        assert_eq!(
            parse_window_size_override("1440x920"),
            Some((1440.0, 920.0))
        );
    }

    #[test]
    fn parse_window_size_override_rejects_invalid_values() {
        assert_eq!(parse_window_size_override(""), None);
        assert_eq!(parse_window_size_override("1080"), None);
        assert_eq!(parse_window_size_override("300x200"), None);
        assert_eq!(parse_window_size_override("abcx760"), None);
        assert_eq!(parse_window_size_override("-1080x760"), None);
    }

    #[test]
    fn startup_update_check_respects_auto_check_updates_preference() {
        assert!(!should_auto_check_updates_on_startup(false, None, false));
        assert!(should_auto_check_updates_on_startup(true, None, false));
        assert!(!should_auto_check_updates_on_startup(
            true,
            Some(500),
            false
        ));
        assert!(!should_auto_check_updates_on_startup(true, None, true));
        assert!(!should_auto_check_updates_on_startup(
            false,
            Some(500),
            true
        ));
    }
}
