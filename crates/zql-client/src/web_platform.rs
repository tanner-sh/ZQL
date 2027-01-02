//! 浏览器平台桥接实现（`WebPlatformBridge`）。
//!
//! 在 `wasm32` 环境下对接浏览器 `<input type="file">`、`Blob` 下载、`navigator.clipboard`、
//! `navigator.languages` 以及 `window.open`；在非 `wasm32` 环境下保留安全编译桩。

use crate::http::i18n::ClientMsg;
use crate::{
    ClientFuture, ExportTarget, FilePickOptions, PickedFile, PlatformBridge, PlatformCapabilities,
    SaveOutcome, box_client_future,
};
use std::path::PathBuf;
use zql_core::{AuthMode, ErrorCode, ZqlError, ZqlResult};

/// Configuration options for the browser [`PlatformBridge`] implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebPlatformConfig {
    pub auth_mode: AuthMode,
}

impl WebPlatformConfig {
    pub const fn new(auth_mode: AuthMode) -> Self {
        Self { auth_mode }
    }

    pub const fn capabilities(self) -> PlatformCapabilities {
        PlatformCapabilities::web(self.auth_mode)
    }
}

/// Browser implementation of [`PlatformBridge`] backed by standard Web APIs (`web-sys`).
#[derive(Clone, Copy, Debug)]
pub struct WebPlatformBridge {
    config: WebPlatformConfig,
}

impl WebPlatformBridge {
    pub const fn new(config: WebPlatformConfig) -> Self {
        Self { config }
    }

    pub const fn with_auth_mode(auth_mode: AuthMode) -> Self {
        Self::new(WebPlatformConfig::new(auth_mode))
    }

    pub const fn config(&self) -> WebPlatformConfig {
        self.config
    }
}

/// Format an HTML `<input type="file" accept="...">` attribute from bare extensions.
#[cfg(any(target_family = "wasm", test))]
pub(crate) fn format_accept_attribute(extensions: &[String]) -> Option<String> {
    let items: Vec<String> = extensions
        .iter()
        .map(|ext| ext.trim().trim_start_matches('.'))
        .filter(|ext| !ext.is_empty())
        .map(|ext| format!(".{ext}"))
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items.join(","))
    }
}

/// Verify that a URL uses an allowed external navigation scheme before calling `window.open`.
pub(crate) fn is_safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://") || trimmed.starts_with("http://")
}

impl PlatformBridge for WebPlatformBridge {
    fn capabilities(&self) -> PlatformCapabilities {
        #[cfg(target_family = "wasm")]
        {
            let mut caps = PlatformCapabilities::web(self.config.auth_mode);
            caps.clipboard_async_read = wasm_impl::probe_clipboard_async_read();
            caps
        }
        #[cfg(not(target_family = "wasm"))]
        {
            PlatformCapabilities::web(self.config.auth_mode)
        }
    }

    fn system_locales(&self) -> Vec<String> {
        #[cfg(target_family = "wasm")]
        {
            wasm_impl::read_browser_locales()
        }
        #[cfg(not(target_family = "wasm"))]
        {
            Vec::new()
        }
    }

    fn pick_file(
        &self,
        opts: FilePickOptions,
    ) -> ClientFuture<'static, ZqlResult<Option<PickedFile>>> {
        #[cfg(target_family = "wasm")]
        {
            box_client_future(wasm_impl::pick_file(opts))
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let _ = opts;
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::BadRequest,
                    ClientMsg::BrowserApiUnavailable.text(),
                ))
            })
        }
    }

    fn pick_directory(&self, _title: &str) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>> {
        box_client_future(async {
            Err(ZqlError::new(
                501,
                ErrorCode::BadRequest,
                ClientMsg::WebDirectoryPickerUnsupported.text(),
            ))
        })
    }

    fn save_bytes(
        &self,
        suggested_name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> ClientFuture<'static, ZqlResult<SaveOutcome>> {
        let name = suggested_name.to_string();
        let mime = mime.to_string();
        #[cfg(target_family = "wasm")]
        {
            box_client_future(async move { wasm_impl::trigger_browser_download(&name, &mime, &bytes) })
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let _ = (name, mime, bytes);
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::BadRequest,
                    ClientMsg::BrowserApiUnavailable.text(),
                ))
            })
        }
    }

    fn choose_export_target(
        &self,
        suggested_name: &str,
    ) -> ClientFuture<'static, ZqlResult<Option<ExportTarget>>> {
        let suggested = suggested_name.to_string();
        box_client_future(async move {
            Ok(Some(ExportTarget::BrowserDownload {
                suggested_name: suggested,
            }))
        })
    }

    fn open_url(&self, url: &str) {
        if is_safe_external_url(url) {
            #[cfg(target_family = "wasm")]
            wasm_impl::open_url(url);
        }
    }

    fn reveal_path(&self, _path: &str) {}

    fn open_with_system(&self, _path: &str) {}

    fn read_clipboard_text(&self) -> ClientFuture<'static, ZqlResult<Option<String>>> {
        #[cfg(target_family = "wasm")]
        {
            box_client_future(wasm_impl::read_clipboard_text())
        }
        #[cfg(not(target_family = "wasm"))]
        {
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::BadRequest,
                    ClientMsg::BrowserApiUnavailable.text(),
                ))
            })
        }
    }

    fn write_clipboard_text(&self, text: String) {
        #[cfg(target_family = "wasm")]
        {
            wasm_impl::write_clipboard_text(text);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let _ = text;
        }
    }
}

#[cfg(target_family = "wasm")]
mod wasm_impl {
    use super::*;
    use crate::http::i18n::{
        format_browser_download_error, format_clipboard_error, format_file_pick_error,
    };
    use crate::http::transport::extract_js_error_message;
    use futures::channel::oneshot;
    use std::cell::RefCell;
    use std::rc::Rc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_futures::JsFuture;

    /// Upper bound on single browser file read into WASM linear memory (100 MiB).
    const MAX_WEB_PICK_FILE_BYTES: u64 = 100 * 1024 * 1024;
    /// Retain Blob object URLs long enough for large exports or Safari download confirmation prompts.
    const DOWNLOAD_REVOKE_DELAY_MS: i32 = 45_000;

    fn browser_window() -> ZqlResult<web_sys::Window> {
        web_sys::window()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))
    }

    pub(super) fn probe_clipboard_async_read() -> bool {
        let Some(window) = web_sys::window() else {
            return false;
        };
        if !window.is_secure_context() {
            return false;
        }
        let nav = window.navigator();
        let Ok(clip) = js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("clipboard")) else {
            return false;
        };
        if clip.is_undefined() || clip.is_null() {
            return false;
        }
        js_sys::Reflect::get(&clip, &JsValue::from_str("readText"))
            .map(|v| v.is_function())
            .unwrap_or(false)
    }

    pub(super) fn read_browser_locales() -> Vec<String> {
        let Some(window) = web_sys::window() else {
            return Vec::new();
        };
        let nav = window.navigator();
        let mut out = Vec::new();
        let langs = nav.languages();
        for idx in 0..langs.length() {
            if let Some(tag) = langs.get(idx).as_string() {
                let trimmed = tag.trim();
                if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
                    out.push(trimmed.to_string());
                }
            }
        }
        if out.is_empty()
            && let Some(tag) = nav.language()
        {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// RAII guard that detaches DOM event listeners before dropping JS closures and removes the
    /// hidden `<input type="file">`, preventing dangling closure invocations when the future drops.
    struct FilePickerCleanup {
        input: web_sys::HtmlInputElement,
        on_change: Option<Closure<dyn FnMut(web_sys::Event)>>,
        on_cancel: Option<Closure<dyn FnMut(web_sys::Event)>>,
    }

    impl Drop for FilePickerCleanup {
        fn drop(&mut self) {
            let target: &web_sys::EventTarget = self.input.as_ref();
            if let Some(cb) = self.on_change.take() {
                let _ = target
                    .remove_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
                drop(cb);
            }
            if let Some(cb) = self.on_cancel.take() {
                let _ = target
                    .remove_event_listener_with_callback("cancel", cb.as_ref().unchecked_ref());
                drop(cb);
            }
            self.input.remove();
        }
    }

    /// RAII guard that revokes a Blob Object URL on early error returns.
    struct ObjectUrlGuard {
        url: Option<String>,
    }

    impl ObjectUrlGuard {
        fn new(url: String) -> Self {
            Self { url: Some(url) }
        }

        fn as_str(&self) -> &str {
            self.url.as_deref().unwrap_or_default()
        }

        fn disarm(&mut self) -> Option<String> {
            self.url.take()
        }
    }

    impl Drop for ObjectUrlGuard {
        fn drop(&mut self) {
            if let Some(url) = self.url.take() {
                let _ = web_sys::Url::revoke_object_url(&url);
            }
        }
    }

    pub(super) async fn pick_file(opts: FilePickOptions) -> ZqlResult<Option<PickedFile>> {
        let window = browser_window()?;
        let document = window
            .document()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;
        let body = document
            .body()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;

        let element = document.create_element("input").map_err(|e| {
            ZqlError::internal(format_file_pick_error(extract_js_error_message(&e)))
        })?;
        let input: web_sys::HtmlInputElement = element
            .clone()
            .dyn_into()
            .map_err(|_| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;
        input.set_type("file");
        // `pick_file` returns a single `Option<PickedFile>`; keep DOM picker single-select.
        input.set_multiple(false);
        if let Some(accept) = format_accept_attribute(&opts.extensions) {
            input.set_accept(&accept);
        }
        let _ = element.set_attribute("style", "display:none");
        body.append_child(&element).map_err(|e| {
            ZqlError::internal(format_file_pick_error(extract_js_error_message(&e)))
        })?;
        let mut cleanup = FilePickerCleanup {
            input: input.clone(),
            on_change: None,
            on_cancel: None,
        };

        let (tx, rx) = oneshot::channel::<Option<web_sys::File>>();
        let tx = Rc::new(RefCell::new(Some(tx)));

        let input_for_change = input.clone();
        let tx_change = tx.clone();
        let on_change = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            let selected = input_for_change.files().and_then(|files| files.get(0));
            if let Some(sender) = tx_change.borrow_mut().take() {
                let _ = sender.send(selected);
            }
        });

        let tx_cancel = tx.clone();
        let on_cancel = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            if let Some(sender) = tx_cancel.borrow_mut().take() {
                let _ = sender.send(None);
            }
        });

        let target: &web_sys::EventTarget = input.as_ref();
        target
            .add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref())
            .map_err(|e| {
                ZqlError::internal(format_file_pick_error(extract_js_error_message(&e)))
            })?;
        cleanup.on_change = Some(on_change);
        if target
            .add_event_listener_with_callback("cancel", on_cancel.as_ref().unchecked_ref())
            .is_ok()
        {
            cleanup.on_cancel = Some(on_cancel);
        }

        input.click();

        let file_opt = rx.await.ok().flatten();
        drop(cleanup);

        let Some(file) = file_opt else {
            return Ok(None);
        };
        let file_name = file.name();
        let file_size = file.size();
        if !file_size.is_finite() || file_size > MAX_WEB_PICK_FILE_BYTES as f64 {
            let max_mib = MAX_WEB_PICK_FILE_BYTES / (1024 * 1024);
            return Err(ZqlError::new(
                413,
                ErrorCode::SqlFileTooLarge,
                format_file_pick_error(format!("{file_name} > {max_mib} MiB")),
            ));
        }
        let buffer = JsFuture::from(file.array_buffer()).await.map_err(|e| {
            ZqlError::internal(format_file_pick_error(extract_js_error_message(&e)))
        })?;
        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
        Ok(Some(PickedFile::Bytes { file_name, bytes }))
    }

    pub(super) fn trigger_browser_download(
        suggested_name: &str,
        mime: &str,
        bytes: &[u8],
    ) -> ZqlResult<SaveOutcome> {
        let window = browser_window()?;
        let document = window
            .document()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;
        let body = document
            .body()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;

        let array = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::new();
        parts.push(&array.buffer());
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type(mime);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag).map_err(
            |e| ZqlError::internal(format_browser_download_error(extract_js_error_message(&e))),
        )?;
        let object_url = web_sys::Url::create_object_url_with_blob(&blob).map_err(|e| {
            ZqlError::internal(format_browser_download_error(extract_js_error_message(&e)))
        })?;
        let mut url_guard = ObjectUrlGuard::new(object_url);

        let element = document.create_element("a").map_err(|e| {
            ZqlError::internal(format_browser_download_error(extract_js_error_message(&e)))
        })?;
        let anchor: web_sys::HtmlAnchorElement = element
            .clone()
            .dyn_into()
            .map_err(|_| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;
        anchor.set_href(url_guard.as_str());
        anchor.set_download(suggested_name);
        let _ = element.set_attribute("style", "display:none");

        body.append_child(&element).map_err(|e| {
            ZqlError::internal(format_browser_download_error(extract_js_error_message(&e)))
        })?;
        anchor.click();
        element.remove();

        if let Some(revoke_url) = url_guard.disarm() {
            let url_for_cb = revoke_url.clone();
            let revoke = Closure::once(move || {
                let _ = web_sys::Url::revoke_object_url(&url_for_cb);
            });
            if window
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    revoke.as_ref().unchecked_ref(),
                    DOWNLOAD_REVOKE_DELAY_MS,
                )
                .is_ok()
            {
                revoke.forget();
            } else {
                let _ = web_sys::Url::revoke_object_url(&revoke_url);
            }
        }

        Ok(SaveOutcome::TriggeredBrowserDownload {
            file_name: suggested_name.to_string(),
        })
    }

    pub(super) fn open_url(url: &str) {
        if let Some(window) = web_sys::window() {
            let _ = window.open_with_url_and_target_and_features(
                url,
                "_blank",
                "noopener,noreferrer",
            );
        }
    }

    pub(super) async fn read_clipboard_text() -> ZqlResult<Option<String>> {
        let window = browser_window()?;
        if !window.is_secure_context() {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                ClientMsg::ClipboardInsecureContext.text(),
            ));
        }
        let clipboard = window.navigator().clipboard();
        let val = JsFuture::from(clipboard.read_text()).await.map_err(|e| {
            ZqlError::forbidden(
                ErrorCode::AccessDenied,
                format_clipboard_error(extract_js_error_message(&e)),
            )
        })?;
        Ok(val.as_string().filter(|s| !s.is_empty()))
    }

    pub(super) fn write_clipboard_text(text: String) {
        let Some(window) = web_sys::window() else {
            return;
        };
        if !window.is_secure_context() {
            return;
        }
        let clipboard = window.navigator().clipboard();
        let promise = clipboard.write_text(&text);
        wasm_bindgen_futures::spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_platform_config_and_helpers() {
        let bridge = WebPlatformBridge::with_auth_mode(AuthMode::Local);
        let caps = bridge.capabilities();
        assert!(caps.is_web);
        assert_eq!(caps.auth_mode, AuthMode::Local);
        assert!(!caps.local_filesystem);
        assert!(!caps.native_file_dialogs);
        assert!(!caps.reveal_in_os);
        assert!(!caps.local_mcp_client_config);
        assert!(!caps.native_window_controls);

        assert_eq!(
            format_accept_attribute(&["sql".into(), ".csv".into(), "  ".into()]).as_deref(),
            Some(".sql,.csv")
        );
        assert_eq!(format_accept_attribute(&[]), None);

        assert!(is_safe_external_url("https://example.com/docs"));
        assert!(is_safe_external_url("http://127.0.0.1:8080/"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("file:///etc/passwd"));
    }

    #[test]
    fn web_platform_choose_export_target_and_directory_error() {
        let bridge = WebPlatformBridge::with_auth_mode(AuthMode::Local);
        let target = futures::executor::block_on(bridge.choose_export_target("report.csv"))
            .unwrap()
            .unwrap();
        assert_eq!(
            target,
            ExportTarget::BrowserDownload {
                suggested_name: "report.csv".to_string()
            }
        );

        let dir_err = futures::executor::block_on(bridge.pick_directory("Select dir")).unwrap_err();
        assert_eq!(dir_err.status, 501);

        let read_err = futures::executor::block_on(
            bridge.read_file_bytes(PathBuf::from("demo.sql"), 1024),
        )
        .unwrap_err();
        assert_eq!(read_err.status, 501);
    }
}
