//! Browser (`wasm32`) GPUI workbench host entrypoint.

use crate::i18n::WebAppMsg;
use crate::telemetry::wasm as diag;
use crate::{WEB_MONO_FONT_FAMILY, WEB_UI_FONT_FAMILY};
use gpui_kit::{
    App, AppContext as _, Application, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyBinding, ParentElement as _, Render, Styled as _, Subscription, TaskExt as _, WeakEntity,
    Window, WindowOptions,
    component::{
        Theme,
        input::{
            Copy, Cut, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
            DeleteToPreviousWordStart, Indent, MoveEnd, MoveHome, MoveToEnd, MoveToNextWord,
            MoveToPreviousWord, MoveToStart, Outdent, Redo, SelectAll, SelectToEnd,
            SelectToEndOfLine, SelectToNextWordEnd, SelectToPreviousWordStart, SelectToStart,
            SelectToStartOfLine, ToggleCodeActions, Undo,
        },
    },
    div,
    web::{CanvasFontFallback, WebBackendPreference, WebPlatform},
};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::{JsCast, prelude::*};
use zql_client::{
    PlatformBridge, WorkbenchClient, http::HttpWorkbenchClient, web_platform::WebPlatformBridge,
};
use zql_core::AuthMode;
use zql_core::i18n::Locale;
use zql_ui_shell::{
    AppState, WorkbenchEvent, register_keybindings_for_platform,
    shortcuts::{
        DeleteLine, DuplicateLine, ExecuteScript, ExecuteSql, FindInEditor, FindReplace, FormatSql,
        OpenCommandPalette, OpenObjectSearch, SaveActiveTab, TableRedo, TableUndo, ToggleCase,
        ToggleExplorer, ToggleLineComment, set_shortcut_display_is_mac, set_shortcut_web_mode,
    },
    sync_gpui_theme_with_source,
};
use zql_ui_workbench::{
    NoopHostHooks, WorkbenchHostHooks, WorkbenchRootView, ZqlAssets,
    register_global_workbench_actions,
};

struct WebWorkbenchHost {
    app_state: Entity<AppState>,
    workbench: Entity<WorkbenchRootView>,
    first_frame_done: bool,
    last_title_locale: Locale,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for WebWorkbenchHost {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.workbench.focus_handle(cx)
    }
}

impl WebWorkbenchHost {
    fn new(
        app_state: Entity<AppState>,
        workbench: Entity<WorkbenchRootView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (auth_mode, authenticated, theme_mode, locale) = read_diag_fields(&app_state, cx);
        diag::sync_runtime_state(auth_mode, authenticated, theme_mode, locale);
        diag::set_document_title(WebAppMsg::WindowTitle.get(locale));

        let obs = cx.observe(&app_state, |this, app_state, cx| {
            let (auth_mode, authenticated, theme_mode, locale) = read_diag_fields(&app_state, cx);
            diag::sync_runtime_state(auth_mode, authenticated, theme_mode, locale);

            if Theme::global(cx).font_family.as_ref() != WEB_UI_FONT_FAMILY {
                Theme::update(cx, |theme| {
                    theme.font_family = WEB_UI_FONT_FAMILY.into();
                });
            }

            if locale != this.last_title_locale {
                this.last_title_locale = locale;
                diag::set_document_title(WebAppMsg::WindowTitle.get(locale));
            }
            cx.notify();
        });

        // `register_keybindings_with_overrides` strips & rebuilds all `zql_shell::*` bindings on
        // remote preference hydration or Settings shortcut edits; re-apply macOS browser `cmd-*`
        // workbench bindings whenever keybindings reload.
        let keybindings_sub = cx.subscribe(
            &app_state,
            |_, app_state, ev: &WorkbenchEvent, cx| {
                if matches!(ev, WorkbenchEvent::KeybindingsChanged)
                    && cx.platform_info().is_mac()
                {
                    let overrides = app_state.read(cx).custom_shortcuts.clone();
                    bind_macos_web_workbench_keybindings(&overrides, cx);
                }
            },
        );

        Self {
            app_state,
            workbench,
            first_frame_done: false,
            last_title_locale: locale,
            _subscriptions: vec![obs, keybindings_sub],
        }
    }
}

/// Supplement `Input` editing shortcuts for macOS browsers running `wasm32-unknown-unknown`
/// (`gpui-base` compiles its `cmd-*` / `alt-*` macOS table behind `#[cfg(target_os = "macos")]`).
///
/// Note: `cmd-v` is intentionally NOT intercepted here so `gpui_platform_web::register_paste`
/// handles native browser `ClipboardEvent` paste synchronously without permission prompts or
/// breaking on non-HTTPS LAN deployments; `ctrl-*` defaults remain intact alongside `cmd-*`.
fn bind_macos_web_input_keybindings(cx: &mut App) {
    const INPUT_CTX: Option<&str> = Some("Input");
    cx.bind_keys([
        KeyBinding::new("cmd-a", SelectAll, INPUT_CTX),
        KeyBinding::new("cmd-c", Copy, INPUT_CTX),
        KeyBinding::new("cmd-x", Cut, INPUT_CTX),
        KeyBinding::new("cmd-z", Undo, INPUT_CTX),
        KeyBinding::new("cmd-shift-z", Redo, INPUT_CTX),
        KeyBinding::new("cmd-left", MoveHome, INPUT_CTX),
        KeyBinding::new("cmd-right", MoveEnd, INPUT_CTX),
        KeyBinding::new("cmd-up", MoveToStart, INPUT_CTX),
        KeyBinding::new("cmd-down", MoveToEnd, INPUT_CTX),
        KeyBinding::new("shift-cmd-left", SelectToStartOfLine, INPUT_CTX),
        KeyBinding::new("shift-cmd-right", SelectToEndOfLine, INPUT_CTX),
        KeyBinding::new("cmd-shift-up", SelectToStart, INPUT_CTX),
        KeyBinding::new("cmd-shift-down", SelectToEnd, INPUT_CTX),
        KeyBinding::new("alt-left", MoveToPreviousWord, INPUT_CTX),
        KeyBinding::new("alt-right", MoveToNextWord, INPUT_CTX),
        KeyBinding::new("alt-shift-left", SelectToPreviousWordStart, INPUT_CTX),
        KeyBinding::new("alt-shift-right", SelectToNextWordEnd, INPUT_CTX),
        KeyBinding::new("cmd-backspace", DeleteToBeginningOfLine, INPUT_CTX),
        KeyBinding::new("cmd-delete", DeleteToEndOfLine, INPUT_CTX),
        KeyBinding::new("alt-backspace", DeleteToPreviousWordStart, INPUT_CTX),
        KeyBinding::new("alt-delete", DeleteToNextWordEnd, INPUT_CTX),
        KeyBinding::new("cmd-]", Indent, INPUT_CTX),
        KeyBinding::new("cmd-[", Outdent, INPUT_CTX),
        KeyBinding::new("cmd-.", ToggleCodeActions, INPUT_CTX),
    ]);
}

/// Supplement non-browser-reserved `cmd-*` `zql_shell::*` workbench shortcuts on macOS browsers
/// (`zql-ui-shell::shortcuts` selects `default_other` at compile time under `wasm32`).
///
/// Browser-reserved shortcuts (`cmd-,`, `cmd-w`, `cmd-t`, `cmd-n`, `cmd-shift-t`) remain mapped
/// to Web-safe `alt-*` bindings registered by `register_keybindings_for_platform`.
fn bind_macos_web_workbench_keybindings(overrides: &BTreeMap<String, String>, cx: &mut App) {
    let mut bindings = Vec::with_capacity(15);
    macro_rules! push_if_default {
        ($id:literal, $key:literal, $action:expr, $ctx:expr) => {
            if !overrides.contains_key($id) {
                bindings.push(KeyBinding::new($key, $action, $ctx));
            }
        };
    }

    push_if_default!("sql.execute", "cmd-enter", ExecuteSql, None);
    push_if_default!("sql.execute_script", "cmd-shift-enter", ExecuteScript, None);
    push_if_default!("sql.format", "cmd-shift-f", FormatSql, None);
    push_if_default!("sql.toggle_comment", "cmd-/", ToggleLineComment, None);
    push_if_default!("sql.find", "cmd-f", FindInEditor, None);
    push_if_default!("sql.find_replace", "alt-cmd-f", FindReplace, None);
    push_if_default!("sql.duplicate_line", "shift-cmd-d", DuplicateLine, None);
    push_if_default!("sql.delete_line", "shift-cmd-k", DeleteLine, None);
    push_if_default!("sql.toggle_case", "shift-cmd-u", ToggleCase, None);
    push_if_default!("sql.save", "cmd-s", SaveActiveTab, None);
    push_if_default!("table.undo", "cmd-z", TableUndo, Some("EditableTable"));
    push_if_default!(
        "table.redo",
        "cmd-shift-z",
        TableRedo,
        Some("EditableTable")
    );
    push_if_default!("view.command_palette", "cmd-k", OpenCommandPalette, None);
    push_if_default!("view.object_search", "cmd-p", OpenObjectSearch, None);
    push_if_default!("view.toggle_explorer", "cmd-b", ToggleExplorer, None);

    if !bindings.is_empty() {
        cx.bind_keys(bindings);
    }
}

fn read_diag_fields(
    app_state: &Entity<AppState>,
    cx: &App,
) -> (AuthMode, bool, zql_ui_shell::ThemeMode, Locale) {
    let state = app_state.read(cx);
    let auth = state.auth_state();
    (auth.auth_mode, !auth.needs_login, state.theme_mode, state.locale())
}

impl Render for WebWorkbenchHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.first_frame_done {
            self.first_frame_done = true;
            let startup_ms = diag::elapsed_since_boot_ms();
            let backend = diag::resolve_backend(window.gpu_specs().as_ref());
            let (auth_mode, authenticated, theme_mode, locale) =
                read_diag_fields(&self.app_state, cx);
            diag::sync_runtime_state(auth_mode, authenticated, theme_mode, locale);
            diag::mark_ready(startup_ms, &backend);
        }

        div()
            .size_full()
            .font_family(WEB_UI_FONT_FAMILY)
            .child(self.workbench.clone())
    }
}

/// Boot the full ZQL GPUI workbench inside a browser canvas.
///
/// Expects pre-fetched static Latin/monospace font buffers (`Inter`, `Noto Sans`, `Fira Mono`),
/// the page boot timestamp (`performance.now()`), and an optional private JS diagnostic callback
/// backing the frozen read-only `window.__ZQL_WEB__` object.
#[wasm_bindgen]
pub fn start_zql_web(
    font_buffers: js_sys::Array,
    started_at_ms: f64,
    diag_updater: Option<js_sys::Function>,
) {
    diag::install_bridge(started_at_ms, diag_updater);
    diag::init_logging_and_panic_hook();

    let mut fonts: Vec<Cow<'static, [u8]>> = Vec::with_capacity(font_buffers.length() as usize);
    for item in font_buffers.iter() {
        if let Ok(arr) = item.dyn_into::<js_sys::Uint8Array>() {
            let bytes = arr.to_vec();
            if !bytes.is_empty() {
                fonts.push(Cow::Owned(bytes));
            }
        }
    }

    log::info!(
        "Starting ZQL GPUI-on-WASM workbench (single-threaded, WebBackendPreference::Auto, CanvasFontFallback::EmojiAndCjk, {} static fonts)",
        fonts.len()
    );

    let platform = WebPlatform::new_with_backend_and_font_fallback(
        false,
        WebBackendPreference::Auto,
        CanvasFontFallback::EmojiAndCjk,
    );

    Application::with_platform(Rc::new(platform))
        .with_assets(ZqlAssets)
        .run(move |cx| {
            if let Err(err) = cx.text_system().add_fonts(fonts) {
                let msg = format!("{}: {err:#}", WebAppMsg::FontRegisterFailed.text());
                log::error!("{msg}");
                diag::push_error(&msg);
            }

            gpui_kit::init(cx);
            let is_mac_browser = cx.platform_info().is_mac();
            set_shortcut_display_is_mac(is_mac_browser);
            set_shortcut_web_mode(true);
            if is_mac_browser {
                bind_macos_web_input_keybindings(cx);
            }

            // Seed Web default font families BEFORE the first `sync_gpui_theme_with_source` call
            // so `zql_ui_shell`'s cached default monospace font locks onto `Fira Mono` instead of
            // an OS-only font name missing from the browser font database.
            Theme::update(cx, |theme| {
                theme.font_family = WEB_UI_FONT_FAMILY.into();
                theme.mono_font_family = WEB_MONO_FONT_FAMILY.into();
            });

            let client: Arc<dyn WorkbenchClient> = Arc::new(HttpWorkbenchClient::same_origin());
            // Start conservatively with `AuthMode::Local` so `WorkbenchRootView` always runs
            // `GET /api/auth/status` + remote preference hydration before exposing workspace chrome.
            let bridge: Arc<dyn PlatformBridge> =
                Arc::new(WebPlatformBridge::with_auth_mode(AuthMode::Local));

            let initial_state = AppState::new_with_prefs_status(
                client,
                bridge,
                None,
                true,  // enable debounced remote preference autosave
                false, // wait for `apply_remote_preferences` before allowing PUT /api/preferences
            );

            let initial_locale = initial_state.locale();
            register_keybindings_for_platform(&initial_state.custom_shortcuts, true, cx);
            if cx.platform_info().is_mac() {
                bind_macos_web_workbench_keybindings(&initial_state.custom_shortcuts, cx);
            }
            sync_gpui_theme_with_source(
                initial_state.theme_mode,
                initial_state.theme_follow_system,
                initial_state.editor_font_family.as_deref(),
                initial_state.editor_font_size,
                cx,
            );
            Theme::update(cx, |theme| {
                theme.font_family = WEB_UI_FONT_FAMILY.into();
            });

            let app_state = cx.new(|cx| {
                let mut state = initial_state;
                state.attach_preferences_autosave(cx);
                state
            });

            let root_slot: Rc<RefCell<Option<WeakEntity<WorkbenchRootView>>>> =
                Rc::new(RefCell::new(None));
            register_global_workbench_actions(root_slot.clone(), cx);

            let slot_for_win = root_slot.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                window.set_window_title(WebAppMsg::WindowTitle.get(initial_locale));

                let hooks: Arc<dyn WorkbenchHostHooks> = Arc::new(NoopHostHooks);
                let workbench =
                    cx.new(|cx| WorkbenchRootView::new(app_state.clone(), hooks, window, cx));
                *slot_for_win.borrow_mut() = Some(workbench.downgrade());

                let host =
                    cx.new(|cx| WebWorkbenchHost::new(app_state.clone(), workbench.clone(), cx));
                let focus = host.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                host
            })
            .detach_and_log_err(cx);
        });
}
