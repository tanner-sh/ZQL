//! Minimal read-only, zero-credential diagnostic bridge for `window.__ZQL_WEB__`.
//!
//! Only non-sensitive runtime status (`ready`, `startupMs`, `backend`, `authMode`,
//! `authenticated`, `theme`, `locale`, `errors`, `bootError`) is synchronized through the
//! private updater callback injected by `web/index.html`. Passwords, CSRF tokens, cookies,
//! SQL statements, and business rows are never written to browser diagnostics.

use zql_core::AuthMode;
use zql_ui_shell::ThemeMode;

/// Maximum characters kept for a single diagnostic error entry.
const MAX_DIAG_ERROR_CHARS: usize = 320;

/// Canonical wire label for `window.__ZQL_WEB__.authMode`.
pub const fn auth_mode_label(mode: AuthMode) -> &'static str {
    match mode {
        AuthMode::Disabled => "disabled",
        AuthMode::Local => "local",
    }
}

/// Canonical wire label for `window.__ZQL_WEB__.theme`.
pub const fn theme_mode_label(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
    }
}

/// Winc `app_bg` hex color synced to `document.body` to eliminate resize/reload flash.
pub const fn body_bg_hex(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Light => "#e3e4e7",
        ThemeMode::Dark => "#141416",
    }
}

/// Round elapsed milliseconds to 0.1 ms precision (clamped non-negative).
pub fn round_tenth_ms(ms: f64) -> f64 {
    if !ms.is_finite() || ms < 0.0 {
        0.0
    } else {
        (ms * 10.0).round() / 10.0
    }
}

/// Extract the active Web graphics backend label from `gpui_platform_web` startup logs.
pub fn detect_graphics_backend_from_log(message: &str) -> Option<&'static str> {
    if !message.contains("Browser graphics initialized successfully with") {
        return None;
    }
    if message.contains("BrowserWebGpu") {
        Some("WebGPU")
    } else if message.contains("Gl") {
        Some("WebGL2")
    } else {
        Some("WGPU")
    }
}

/// Infer a fallback graphics backend label from `GpuSpecs` strings if no log line was observed.
pub fn infer_backend_from_driver_info(driver_name: &str, driver_info: &str) -> &'static str {
    let combined = format!("{driver_name} {driver_info}").to_ascii_lowercase();
    if combined.contains("webgpu") {
        "WebGPU"
    } else if combined.contains("webgl") || combined.contains("opengl") || combined.contains("gl") {
        "WebGL2"
    } else {
        "WGPU"
    }
}

const SENSITIVE_MARKERS: &[&str] = &[
    "x-csrf-token",
    "csrftoken",
    "csrf_token",
    "zql_session",
    "authorization",
    "bearer",
    "zql_pat_",
    "zql_mcp_",
    "password",
    "passphrase",
    "private_key",
    "privatekey",
    "master_key",
    "masterkey",
    "set-cookie",
    "cookie:",
];

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

/// Defense-in-depth sanitizer for browser diagnostic error entries: strips control newlines,
/// case-insensitively redacts sensitive credential/token/cookie markers, and bounds entry length.
pub fn sanitize_diagnostic_error(raw: &str) -> String {
    let mut cleaned = raw.replace(['\r', '\n'], " ");
    if let Some(earliest) = SENSITIVE_MARKERS
        .iter()
        .filter_map(|marker| find_ascii_case_insensitive(&cleaned, marker))
        .min()
    {
        cleaned.truncate(earliest);
        cleaned.push_str("[REDACTED]");
    }
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= MAX_DIAG_ERROR_CHARS {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_DIAG_ERROR_CHARS).collect();
        out.push_str("...");
        out
    }
}

#[cfg(target_family = "wasm")]
pub mod wasm {
    use super::*;
    use gpui_kit::GpuSpecs;
    use log::{Level, Log, Metadata, Record};
    use std::cell::RefCell;
    use wasm_bindgen::{JsCast, JsValue};
    use zql_core::i18n::Locale;

    thread_local! {
        static DIAG_UPDATER: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
        static BOOT_STARTED_AT_MS: RefCell<f64> = const { RefCell::new(0.0) };
        static DETECTED_BACKEND: RefCell<String> = RefCell::new("Initializing".to_string());
    }

    pub fn install_bridge(started_at_ms: f64, updater: Option<js_sys::Function>) {
        BOOT_STARTED_AT_MS.with(|slot| {
            *slot.borrow_mut() = if started_at_ms.is_finite() && started_at_ms >= 0.0 {
                started_at_ms
            } else {
                0.0
            };
        });
        DIAG_UPDATER.with(|slot| {
            *slot.borrow_mut() = updater;
        });
    }

    fn emit_update(key: &str, value: &JsValue) -> bool {
        DIAG_UPDATER.with(|slot| {
            if let Some(func) = slot.borrow().as_ref() {
                let _ = func.call2(&JsValue::NULL, &JsValue::from_str(key), value);
                true
            } else {
                false
            }
        })
    }

    pub fn now_ms() -> f64 {
        web_sys::window()
            .and_then(|w| w.performance())
            .map(|p| p.now())
            .unwrap_or(0.0)
    }

    pub fn elapsed_since_boot_ms() -> f64 {
        let now = now_ms();
        let started = BOOT_STARTED_AT_MS.with(|s| *s.borrow());
        if started > 0.0 && now >= started {
            round_tenth_ms(now - started)
        } else {
            round_tenth_ms(now)
        }
    }

    pub fn set_detected_backend(name: &str) {
        DETECTED_BACKEND.with(|slot| *slot.borrow_mut() = name.to_string());
        emit_update("backend", &JsValue::from_str(name));
    }

    pub fn resolve_backend(gpu_specs: Option<&GpuSpecs>) -> String {
        let existing = DETECTED_BACKEND.with(|slot| slot.borrow().clone());
        if existing != "Initializing" && !existing.is_empty() {
            return existing;
        }
        let resolved = gpu_specs
            .map(|s| infer_backend_from_driver_info(&s.driver_name, &s.driver_info))
            .unwrap_or("WGPU");
        set_detected_backend(resolved);
        resolved.to_string()
    }

    pub fn push_error(message: &str) {
        let sanitized = sanitize_diagnostic_error(message);
        if !sanitized.is_empty() {
            emit_update("pushError", &JsValue::from_str(&sanitized));
        }
    }

    pub fn mark_ready(startup_ms: f64, backend: &str) {
        emit_update("backend", &JsValue::from_str(backend));
        emit_update("startupMs", &JsValue::from_f64(round_tenth_ms(startup_ms)));
        emit_update("ready", &JsValue::TRUE);
        emit_update("hideOverlay", &JsValue::TRUE);

        if let Some(doc) = web_sys::window().and_then(|w| w.document())
            && let Some(el) = doc.get_element_by_id("zql-boot-overlay")
            && let Ok(html_el) = el.dyn_into::<web_sys::HtmlElement>()
        {
            let _ = html_el.style().set_property("display", "none");
        }
    }

    pub fn sync_runtime_state(
        auth_mode: AuthMode,
        authenticated: bool,
        theme: ThemeMode,
        locale: Locale,
    ) {
        emit_update("authMode", &JsValue::from_str(auth_mode_label(auth_mode)));
        emit_update("authenticated", &JsValue::from_bool(authenticated));
        emit_update("theme", &JsValue::from_str(theme_mode_label(theme)));
        emit_update("locale", &JsValue::from_str(locale.code()));

        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            if let Some(root) = doc.document_element() {
                let _ = root.set_attribute("lang", locale.code());
                let _ = root.set_attribute("data-theme", theme_mode_label(theme));
            }
            if let Some(body) = doc.body() {
                let _ = body
                    .style()
                    .set_property("background-color", body_bg_hex(theme));
            }
        }
    }

    pub fn set_document_title(title: &str) {
        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            doc.set_title(title);
        }
    }

    struct WebLogger;

    impl Log for WebLogger {
        fn enabled(&self, _metadata: &Metadata) -> bool {
            true
        }

        fn log(&self, record: &Record) {
            let msg = format!("[{}] {}: {}", record.level(), record.target(), record.args());
            if let Some(backend) = detect_graphics_backend_from_log(&msg) {
                set_detected_backend(backend);
            }
            let sanitized = sanitize_diagnostic_error(&msg);
            match record.level() {
                Level::Error => {
                    // Emit through `logError` so `index.html` records the sanitized string once
                    // and forwards it directly to the original `console.error` without re-entering
                    // the wrapped `console.error` hook (preventing double-logging or unsanitized leaks).
                    if !emit_update("logError", &JsValue::from_str(&sanitized)) {
                        web_sys::console::error_1(&JsValue::from_str(&sanitized));
                    }
                }
                Level::Warn => web_sys::console::warn_1(&JsValue::from_str(&sanitized)),
                Level::Info => web_sys::console::info_1(&JsValue::from_str(&sanitized)),
                Level::Debug | Level::Trace => {
                    web_sys::console::log_1(&JsValue::from_str(&sanitized))
                }
            }
        }

        fn flush(&self) {}
    }

    pub fn init_logging_and_panic_hook() {
        std::panic::set_hook(Box::new(|info| {
            let msg = format!("[WASM PANIC] {info}");
            push_error(&msg);
            console_error_panic_hook::hook(info);
        }));

        let _ = log::set_logger(&WebLogger);
        log::set_max_level(log::LevelFilter::Info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_log_detection_and_driver_fallback() {
        assert_eq!(
            detect_graphics_backend_from_log(
                "[INFO] gpui_platform_web: Browser graphics initialized successfully with BrowserWebGpu"
            ),
            Some("WebGPU")
        );
        assert_eq!(
            detect_graphics_backend_from_log(
                "[INFO] gpui_platform_web: Browser graphics initialized successfully with Gl"
            ),
            Some("WebGL2")
        );
        assert_eq!(
            detect_graphics_backend_from_log(
                "[INFO] gpui_platform_web: Browser graphics initialized successfully with Vulkan"
            ),
            Some("WGPU")
        );
        assert_eq!(detect_graphics_backend_from_log("unrelated log line"), None);

        assert_eq!(infer_backend_from_driver_info("WebGPU", "ANGLE"), "WebGPU");
        assert_eq!(infer_backend_from_driver_info("OpenGL ES", "ANGLE"), "WebGL2");
        assert_eq!(infer_backend_from_driver_info("", ""), "WGPU");
    }

    #[test]
    fn sanitize_diagnostic_error_redacts_secrets_and_caps_length() {
        for (raw, secret) in [
            ("auth header Bearer super-secret-token", "super-secret-token"),
            ("header X-CSRF-Token: csrf_abc_999", "csrf_abc_999"),
            ("x-csrf-token=csrf_lower_888", "csrf_lower_888"),
            ("payload {\"csrfToken\":\"tok_777\"}", "tok_777"),
            ("field csrf_token=tok_666", "tok_666"),
            ("Cookie: zql_session=sess_secret_555", "sess_secret_555"),
            ("Authorization: Basic dXNlcjpwdw==", "dXNlcjpwdw=="),
            ("token leaked zql_pat_abcdef123456", "abcdef123456"),
            ("mcp leaked zql_mcp_xyz987654", "xyz987654"),
            ("SSH PassPhrase=my_passphrase", "my_passphrase"),
            ("key private_key=-----BEGIN OPENSSH-----", "BEGIN OPENSSH"),
            ("form Password=hunter2", "hunter2"),
        ] {
            let scrubbed = sanitize_diagnostic_error(raw);
            assert!(
                !scrubbed.contains(secret),
                "secret {secret:?} leaked in {scrubbed:?} from {raw:?}"
            );
            assert!(
                scrubbed.contains("[REDACTED]"),
                "expected [REDACTED] in {scrubbed:?} from {raw:?}"
            );
        }

        let long = "x".repeat(500);
        let capped = sanitize_diagnostic_error(&long);
        assert!(capped.ends_with("..."));
        assert_eq!(capped.chars().count(), MAX_DIAG_ERROR_CHARS + 3);
    }

    #[test]
    fn label_and_rounding_helpers_are_stable() {
        assert_eq!(auth_mode_label(AuthMode::Local), "local");
        assert_eq!(auth_mode_label(AuthMode::Disabled), "disabled");
        assert_eq!(theme_mode_label(ThemeMode::Light), "light");
        assert_eq!(theme_mode_label(ThemeMode::Dark), "dark");
        assert_eq!(body_bg_hex(ThemeMode::Light), "#e3e4e7");
        assert_eq!(body_bg_hex(ThemeMode::Dark), "#141416");
        assert_eq!(round_tenth_ms(123.456), 123.5);
        assert_eq!(round_tenth_ms(-5.0), 0.0);
        assert_eq!(round_tenth_ms(f64::NAN), 0.0);
    }
}
