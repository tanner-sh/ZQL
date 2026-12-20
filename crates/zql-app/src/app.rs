use crate::menus::{QuitApp, register_menus};
use crate::runtime::DesktopRuntime;
use crate::workbench::WorkbenchRootView;
use gpui_kit::{
    App, AppContext as _, Bounds, Focusable as _, TaskExt as _, TitlebarOptions, WeakEntity,
    WindowBounds, WindowOptions, px, size,
};
use zql_store::PreferencesStore;
use zql_ui_shell::{AppState, ThemeMode, register_keybindings, sync_gpui_theme};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub const WINDOW_DEFAULT_WIDTH: f32 = 1440.0;
pub const WINDOW_DEFAULT_HEIGHT: f32 = 920.0;
pub const WINDOW_MIN_WIDTH: f32 = 1040.0;
pub const WINDOW_MIN_HEIGHT: f32 = 700.0;

/// Launch the native GPUI desktop application bound to `runtime`.
pub fn run_desktop_app(runtime: DesktopRuntime) {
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

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            register_keybindings(cx);
            register_menus(cx);

            let prefs_store = PreferencesStore::new(prefs_path.clone());
            let mut initial_state = AppState::new(Some(prefs_store));
            if let Some(mode) = theme_override {
                initial_state.theme_mode = mode;
            }
            let initial_theme = initial_state.theme_mode;
            sync_gpui_theme(initial_theme, cx);

            let app_state = cx.new(|_| initial_state);
            let root_slot: Rc<RefCell<Option<WeakEntity<WorkbenchRootView>>>> =
                Rc::new(RefCell::new(None));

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
                    }
                });
            }

            let bounds = Bounds::centered(
                None,
                size(px(WINDOW_DEFAULT_WIDTH), px(WINDOW_DEFAULT_HEIGHT)),
                cx,
            );
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ZQL".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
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

                if quit_after_ms.is_none() && !cfg!(debug_assertions) {
                    crate::updates::request(window, cx, false);
                }
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let tray_available = std::env::var("ZQL_TRAY").as_deref() != Ok("0")
                    && crate::tray::install(window, cx, &url_for_win);
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let tray_available = false;

                let shutdown_for_close = shutdown_for_win.clone();
                window.on_window_should_close(cx, move |_window, cx| {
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
