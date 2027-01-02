//! Cross-platform HTTP & SSE transport helpers for [`super::HttpWorkbenchClient`].

use super::HttpWorkbenchClient;
#[cfg(any(target_family = "wasm", feature = "http-native"))]
use super::i18n::format_network_error;
use super::i18n::{ClientMsg, format_http_status_error, format_invalid_json_error};
use crate::{ClientEventStream, DownloadedFile, ExportOutcome, ExportTarget, FileSource};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use zql_core::i18n::current_locale;
#[cfg(any(target_family = "wasm", feature = "http-native", test))]
use zql_core::{ActiveOperationsSnapshot, BackendEvent};
use zql_core::{ErrorCode, ExportArtifact, ZqlError, ZqlResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    #[cfg(target_family = "wasm")]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub(crate) const fn is_mutating(self) -> bool {
        !matches!(self, Self::Get)
    }
}

pub(crate) enum RequestBody {
    Empty,
    Json(Vec<u8>),
    Binary {
        bytes: Vec<u8>,
        content_type: &'static str,
    },
}

pub(crate) struct HttpRequestSpec {
    pub(crate) method: HttpMethod,
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) body: RequestBody,
    pub(crate) extra_headers: Vec<(String, String)>,
}

impl HttpRequestSpec {
    pub(crate) fn new(method: HttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: RequestBody::Empty,
            extra_headers: Vec::new(),
        }
    }

    pub(crate) fn query(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.push((key.into(), value.into()));
        self
    }

    pub(crate) fn query_opt(mut self, key: impl Into<String>, value: Option<String>) -> Self {
        if let Some(v) = value
            && !v.is_empty()
        {
            self.query.push((key.into(), v));
        }
        self
    }

    pub(crate) fn query_opt_display<T: std::fmt::Display>(
        mut self,
        key: impl Into<String>,
        value: Option<T>,
    ) -> Self {
        if let Some(v) = value {
            self.query.push((key.into(), v.to_string()));
        }
        self
    }

    pub(crate) fn json<T: Serialize + ?Sized>(mut self, payload: &T) -> ZqlResult<Self> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|e| ZqlError::bad_request(format_invalid_json_error(e)))?;
        self.body = RequestBody::Json(bytes);
        Ok(self)
    }

    pub(crate) fn binary(mut self, bytes: Vec<u8>, content_type: &'static str) -> Self {
        self.body = RequestBody::Binary {
            bytes,
            content_type,
        };
        self
    }

    pub(crate) fn prod_confirmation(mut self, confirmation: Option<&str>) -> Self {
        if let Some(val) = confirmation.map(str::trim).filter(|s| !s.is_empty()) {
            self.extra_headers.push((
                "x-production-confirmation".to_string(),
                percent_encode(val),
            ));
        }
        self
    }

    pub(crate) fn source_prod_confirmation(mut self, confirmation: Option<&str>) -> Self {
        if let Some(val) = confirmation.map(str::trim).filter(|s| !s.is_empty()) {
            self.extra_headers.push((
                "x-source-production-confirmation".to_string(),
                percent_encode(val),
            ));
        }
        self
    }
}

pub(crate) struct RawResponse {
    pub(crate) status: u16,
    pub(crate) headers: HashMap<String, String>,
    pub(crate) body: Vec<u8>,
}

impl RawResponse {
    pub(crate) fn header(&self, lower_name: &str) -> Option<&str> {
        self.headers.get(lower_name).map(String::as_str)
    }
}

/// RFC 3986 percent-encoder for query parameters, path segments, and non-ASCII confirmation headers.
pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn build_url(base_url: &str, path: &str, query: &[(String, String)]) -> String {
    let mut url = String::with_capacity(base_url.len() + path.len() + 32);
    url.push_str(base_url.trim_end_matches('/'));
    if !path.starts_with('/') {
        url.push('/');
    }
    url.push_str(path);
    if !query.is_empty() {
        url.push('?');
        for (idx, (k, v)) in query.iter().enumerate() {
            if idx > 0 {
                url.push('&');
            }
            url.push_str(&percent_encode(k));
            url.push('=');
            url.push_str(&percent_encode(v));
        }
    }
    url
}

pub(crate) fn fallback_error_code(status: u16) -> ErrorCode {
    match status {
        400 => ErrorCode::BadRequest,
        401 => ErrorCode::AuthRequired,
        403 => ErrorCode::AccessDenied,
        404 => ErrorCode::NotFound,
        _ => ErrorCode::InternalError,
    }
}

/// Decode a non-2xx HTTP response into a structured [`ZqlError`], preserving exact error codes
/// (`ProductionConfirmationRequired`, `UnscopedMutationConfirmationRequired`, `DataEditConflict`,
/// etc.), confirmation texts, statements, and conflict details.
pub(crate) fn decode_error_response(status: u16, body: &[u8]) -> ZqlError {
    if !body.is_empty()
        && let Ok(mut parsed) = serde_json::from_slice::<ZqlError>(body)
    {
        if parsed.status == 0 {
            parsed.status = status;
        }
        return parsed;
    }
    let detail = std::str::from_utf8(body).unwrap_or_default().trim();
    let snippet: String = detail.chars().take(300).collect();
    ZqlError::new(
        status,
        fallback_error_code(status),
        format_http_status_error(status, &snippet),
    )
}

pub(crate) fn decode_json<T: DeserializeOwned>(resp: &RawResponse) -> ZqlResult<T> {
    if resp.body.is_empty() {
        return Err(ZqlError::internal(ClientMsg::EmptyResponseBody.text()));
    }
    serde_json::from_slice(&resp.body)
        .map_err(|e| ZqlError::internal(format_invalid_json_error(e)))
}

pub(crate) fn parse_content_disposition_filename(header: Option<&str>) -> Option<String> {
    let raw = header?;
    for part in raw.split(';').map(str::trim) {
        if let Some(rest) = part
            .strip_prefix("filename=")
            .or_else(|| part.strip_prefix("FILENAME="))
        {
            let cleaned = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

pub(crate) fn response_to_downloaded_file(
    resp: RawResponse,
    fallback_name: &str,
) -> DownloadedFile {
    let file_name = parse_content_disposition_filename(resp.header("content-disposition"))
        .unwrap_or_else(|| fallback_name.to_string());
    let content_type = resp
        .header("content-type")
        .unwrap_or("application/octet-stream")
        .to_string();
    DownloadedFile {
        file_name,
        content_type,
        bytes: resp.body,
    }
}

pub(crate) fn resolve_file_source(source: FileSource) -> ZqlResult<(String, Vec<u8>)> {
    match source {
        FileSource::Bytes { file_name, bytes } => Ok((file_name, bytes)),
        FileSource::LocalPath(path) => {
            #[cfg(not(target_family = "wasm"))]
            {
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("upload.bin")
                    .to_string();
                let bytes = std::fs::read(&path).map_err(|e| {
                    ZqlError::internal(super::i18n::format_local_file_io_error(e))
                })?;
                Ok((file_name, bytes))
            }
            #[cfg(target_family = "wasm")]
            {
                let _ = path;
                Err(ZqlError::bad_request(
                    ClientMsg::FileBytesRequiredOnWeb.text(),
                ))
            }
        }
    }
}

pub(crate) fn finalize_export_response(
    resp: RawResponse,
    target: ExportTarget,
    fallback_name: &str,
) -> ZqlResult<ExportOutcome> {
    let row_count = resp
        .header("x-export-row-count")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let truncated = resp
        .header("x-export-truncated")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let row_limit = resp
        .header("x-export-row-limit")
        .and_then(|v| v.trim().parse::<usize>().ok());
    let content_type = resp
        .header("content-type")
        .unwrap_or("application/octet-stream")
        .to_string();
    let file_name = parse_content_disposition_filename(resp.header("content-disposition"))
        .unwrap_or_else(|| match &target {
            ExportTarget::BrowserDownload { suggested_name } if !suggested_name.is_empty() => {
                suggested_name.clone()
            }
            _ => fallback_name.to_string(),
        });

    match target {
        ExportTarget::BrowserDownload { .. } => Ok(ExportOutcome::Artifact(ExportArtifact {
            file_name,
            content_type,
            bytes: resp.body,
            row_count,
            truncated,
            row_limit,
        })),
        ExportTarget::LocalFile(path) => {
            #[cfg(not(target_family = "wasm"))]
            {
                let byte_len = resp.body.len() as u64;
                std::fs::write(&path, &resp.body).map_err(|e| {
                    ZqlError::internal(super::i18n::format_local_file_io_error(e))
                })?;
                Ok(ExportOutcome::SavedToFile {
                    path,
                    summary: zql_core::FileExportSummary {
                        row_count,
                        byte_len,
                        truncated,
                        row_limit,
                    },
                })
            }
            #[cfg(target_family = "wasm")]
            {
                let _ = path;
                Err(ZqlError::new(
                    501,
                    ErrorCode::BadRequest,
                    ClientMsg::LocalExportUnsupportedOnWeb.text(),
                ))
            }
        }
    }
}

/// Pure incremental Server-Sent Events parser shared by native SSE transport and unit tests.
#[cfg(any(all(not(target_family = "wasm"), feature = "http-native"), test))]
#[derive(Default)]
pub(crate) struct SseFrameParser {
    pending_bytes: Vec<u8>,
    buf: String,
    current_event: Option<String>,
    current_data: Vec<String>,
}

#[cfg(any(all(not(target_family = "wasm"), feature = "http-native"), test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseFrame {
    pub(crate) event: String,
    pub(crate) data: String,
}

#[cfg(any(all(not(target_family = "wasm"), feature = "http-native"), test))]
impl SseFrameParser {
    pub(crate) fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        if !chunk.is_empty() {
            self.pending_bytes.extend_from_slice(chunk);
        }
        // Incrementally decode complete UTF-8 sequences while buffering incomplete trailing
        // multi-byte sequences (1..=3 bytes) across HTTP chunk boundaries.
        loop {
            match std::str::from_utf8(&self.pending_bytes) {
                Ok(valid) => {
                    self.buf.push_str(valid);
                    self.pending_bytes.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0
                        && let Ok(prefix) = std::str::from_utf8(&self.pending_bytes[..valid_up_to])
                    {
                        self.buf.push_str(prefix);
                    }
                    match err.error_len() {
                        None => {
                            self.pending_bytes.drain(..valid_up_to);
                            break;
                        }
                        Some(invalid_len) => {
                            self.buf.push('\u{FFFD}');
                            self.pending_bytes.drain(..(valid_up_to + invalid_len));
                        }
                    }
                }
            }
        }
        let mut frames = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            let mut line = self.buf[..pos].to_string();
            self.buf.drain(..=pos);
            if line.ends_with('\r') {
                line.pop();
            }
            if line.is_empty() {
                if !self.current_data.is_empty() {
                    let event = self
                        .current_event
                        .take()
                        .unwrap_or_else(|| "message".to_string());
                    let data = self.current_data.join("\n");
                    self.current_data.clear();
                    frames.push(SseFrame { event, data });
                } else {
                    self.current_event = None;
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                self.current_event = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.current_data
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
        frames
    }
}

#[cfg(any(target_family = "wasm", feature = "http-native", test))]
pub(crate) fn parse_operations_event_data(data: &str) -> Option<BackendEvent> {
    serde_json::from_str::<ActiveOperationsSnapshot>(data)
        .ok()
        .map(BackendEvent::OperationsChanged)
}

impl HttpWorkbenchClient {
    pub(crate) fn common_headers(&self, spec: &HttpRequestSpec) -> Vec<(String, String)> {
        let mut headers = Vec::with_capacity(spec.extra_headers.len() + 4);
        headers.push((
            "x-zql-lang".to_string(),
            current_locale().code().to_string(),
        ));
        if spec.method.is_mutating()
            && let Some(csrf) = self.csrf_token()
        {
            headers.push(("x-csrf-token".to_string(), csrf));
        }
        match &spec.body {
            RequestBody::Empty => {}
            RequestBody::Json(_) => {
                headers.push(("content-type".to_string(), "application/json".to_string()));
            }
            RequestBody::Binary { content_type, .. } => {
                headers.push(("content-type".to_string(), (*content_type).to_string()));
            }
        }
        headers.extend(spec.extra_headers.iter().cloned());
        headers
    }

    pub(crate) async fn send_raw(&self, spec: HttpRequestSpec) -> ZqlResult<RawResponse> {
        let url = build_url(&self.base_url, &spec.path, &spec.query);
        let headers = self.common_headers(&spec);
        let resp = self.execute_http(&url, spec.method, headers, spec.body).await?;
        if !(200..300).contains(&resp.status) {
            let err = decode_error_response(resp.status, &resp.body);
            if (resp.status == 401 || err.code == ErrorCode::AuthRequired)
                && !matches!(
                    spec.path.as_str(),
                    "/api/auth/login" | "/api/auth/status" | "/api/auth/logout"
                )
            {
                self.notify_auth_expired();
            }
            return Err(err);
        }
        Ok(resp)
    }

    pub(crate) async fn send_json<T: DeserializeOwned>(&self, spec: HttpRequestSpec) -> ZqlResult<T> {
        let resp = self.send_raw(spec).await?;
        decode_json(&resp)
    }

    pub(crate) async fn send_empty(&self, spec: HttpRequestSpec) -> ZqlResult<()> {
        let _ = self.send_raw(spec).await?;
        Ok(())
    }

    #[cfg(target_family = "wasm")]
    async fn execute_http(
        &self,
        url: &str,
        method: HttpMethod,
        headers: Vec<(String, String)>,
        body: RequestBody,
    ) -> ZqlResult<RawResponse> {
        wasm_transport::fetch_raw(url, &self.base_url, method, headers, body).await
    }

    #[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
    async fn execute_http(
        &self,
        url: &str,
        method: HttpMethod,
        headers: Vec<(String, String)>,
        body: RequestBody,
    ) -> ZqlResult<RawResponse> {
        self.native.fetch_raw(url, method, headers, body).await
    }

    #[cfg(all(not(target_family = "wasm"), not(feature = "http-native")))]
    async fn execute_http(
        &self,
        _url: &str,
        _method: HttpMethod,
        _headers: Vec<(String, String)>,
        body: RequestBody,
    ) -> ZqlResult<RawResponse> {
        match body {
            RequestBody::Empty => {}
            RequestBody::Json(bytes) | RequestBody::Binary { bytes, .. } => {
                let _ = bytes;
            }
        }
        Err(ZqlError::new(
            501,
            ErrorCode::BadRequest,
            ClientMsg::NativeHttpTransportNotEnabled.text(),
        ))
    }

    pub(crate) async fn open_operations_stream(
        &self,
        conn_id: Option<i64>,
    ) -> ZqlResult<ClientEventStream> {
        let mut query = Vec::new();
        if let Some(cid) = conn_id {
            query.push(("connectionId".to_string(), cid.to_string()));
        }
        let url = build_url(&self.base_url, "/api/operations/stream", &query);

        #[cfg(target_family = "wasm")]
        {
            wasm_transport::open_sse_stream(self.clone(), conn_id, url)
        }
        #[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
        {
            self.native.open_sse_stream(self.clone(), url).await
        }
        #[cfg(all(not(target_family = "wasm"), not(feature = "http-native")))]
        {
            let _ = url;
            Err(ZqlError::new(
                501,
                ErrorCode::BadRequest,
                ClientMsg::NativeHttpTransportNotEnabled.text(),
            ))
        }
    }
}

// ── Browser WASM Transport (`web_sys::fetch` + `EventSource`) ────────────────

#[cfg(target_family = "wasm")]
pub(crate) use wasm_transport::extract_js_error_message;

#[cfg(target_family = "wasm")]
mod wasm_transport {
    use super::*;
    use crate::AuthApi;
    use futures::Stream;
    use futures::channel::mpsc;
    use std::cell::RefCell;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll};
    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_futures::JsFuture;
    use zql_core::AuthMode;

    /// Extract a readable message from JS `Error`, `TypeError`, `DOMException`, or plain values
    /// without degrading non-enumerable Error objects into `"{}"`.
    pub(crate) fn extract_js_error_message(err: &JsValue) -> String {
        if let Some(s) = err.as_string() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(js_err) = err.dyn_ref::<js_sys::Error>() {
            let name: String = js_err.name().into();
            let message: String = js_err.message().into();
            let name = name.trim();
            let message = message.trim();
            if !name.is_empty() && !message.is_empty() {
                return format!("{name}: {message}");
            }
            if !message.is_empty() {
                return message.to_string();
            }
            if !name.is_empty() {
                return name.to_string();
            }
        }
        if err.is_object() {
            let name = js_sys::Reflect::get(err, &JsValue::from_str("name"))
                .ok()
                .and_then(|v| v.as_string())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let message = js_sys::Reflect::get(err, &JsValue::from_str("message"))
                .ok()
                .and_then(|v| v.as_string())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            match (name, message) {
                (Some(n), Some(m)) => return format!("{n}: {m}"),
                (None, Some(m)) => return m,
                (Some(n), None) => return n,
                (None, None) => {}
            }
            if let Some(obj) = err.dyn_ref::<js_sys::Object>() {
                let s: String = obj.to_string().into();
                let trimmed = s.trim();
                if !trimmed.is_empty() && trimmed != "[object Object]" {
                    return trimmed.to_string();
                }
            }
        }
        if let Ok(json_str) = js_sys::JSON::stringify(err)
            && let Some(s) = json_str.as_string()
        {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed != "{}" {
                return trimmed.to_string();
            }
        }
        format!("{err:?}")
    }

    fn is_js_abort_error(err: &JsValue) -> bool {
        if let Some(js_err) = err.dyn_ref::<js_sys::Error>() {
            let name: String = js_err.name().into();
            if name.eq_ignore_ascii_case("AbortError") {
                return true;
            }
        }
        if err.is_object()
            && let Ok(name_val) = js_sys::Reflect::get(err, &JsValue::from_str("name"))
            && let Some(name) = name_val.as_string()
            && name.eq_ignore_ascii_case("AbortError")
        {
            return true;
        }
        false
    }

    fn map_fetch_js_error(err: JsValue) -> ZqlError {
        let msg = extract_js_error_message(&err);
        if is_js_abort_error(&err) {
            ZqlError::new(499, ErrorCode::SqlCancelled, msg)
        } else {
            ZqlError::internal(format_network_error(msg))
        }
    }

    /// Aborts the in-flight browser `fetch` if the returned Rust `Future` is dropped early.
    struct FetchAbortGuard {
        controller: web_sys::AbortController,
        completed: bool,
    }

    impl Drop for FetchAbortGuard {
        fn drop(&mut self) {
            if !self.completed {
                self.controller.abort();
            }
        }
    }

    pub(super) async fn fetch_raw(
        url: &str,
        base_url: &str,
        method: HttpMethod,
        headers: Vec<(String, String)>,
        body: RequestBody,
    ) -> ZqlResult<RawResponse> {
        let window = web_sys::window()
            .ok_or_else(|| ZqlError::internal(ClientMsg::BrowserWindowUnavailable.text()))?;

        let controller = web_sys::AbortController::new()
            .map_err(|e| ZqlError::internal(format_network_error(extract_js_error_message(&e))))?;
        let signal = controller.signal();
        let mut abort_guard = FetchAbortGuard {
            controller,
            completed: false,
        };

        let init = web_sys::RequestInit::new();
        init.set_method(method.as_str());
        init.set_credentials(if base_url.is_empty() {
            web_sys::RequestCredentials::SameOrigin
        } else {
            web_sys::RequestCredentials::Include
        });
        init.set_mode(if base_url.is_empty() {
            web_sys::RequestMode::SameOrigin
        } else {
            web_sys::RequestMode::Cors
        });
        init.set_signal(Some(&signal));

        let js_headers = web_sys::Headers::new()
            .map_err(|e| ZqlError::internal(format_network_error(extract_js_error_message(&e))))?;
        for (k, v) in headers {
            js_headers.set(&k, &v).map_err(|e| {
                ZqlError::internal(format_network_error(extract_js_error_message(&e)))
            })?;
        }
        init.set_headers(&js_headers);

        match body {
            RequestBody::Empty => {}
            RequestBody::Json(bytes) => {
                let text = String::from_utf8(bytes)
                    .map_err(|e| ZqlError::bad_request(format_invalid_json_error(e)))?;
                init.set_body(&JsValue::from_str(&text));
            }
            RequestBody::Binary { bytes, .. } => {
                let arr = js_sys::Uint8Array::from(bytes.as_slice());
                init.set_body(&arr.into());
            }
        }

        let request = web_sys::Request::new_with_str_and_init(url, &init)
            .map_err(|e| ZqlError::internal(format_network_error(extract_js_error_message(&e))))?;

        let resp_val = JsFuture::from(window.fetch_with_request(&request))
            .await
            .map_err(map_fetch_js_error)?;
        let resp: web_sys::Response = resp_val
            .dyn_into()
            .map_err(|e| ZqlError::internal(format_network_error(extract_js_error_message(&e))))?;

        let status = resp.status();
        let resp_headers = resp.headers();
        let mut collected_headers = HashMap::new();
        for name in [
            "content-type",
            "content-disposition",
            "x-audit-export-rows",
            "x-audit-export-capped",
            "x-export-row-count",
            "x-export-truncated",
            "x-export-row-limit",
        ] {
            if let Ok(Some(val)) = resp_headers.get(name) {
                collected_headers.insert(name.to_string(), val);
            }
        }

        let body_bytes = if status == 204 {
            Vec::new()
        } else {
            let buf_promise = resp.array_buffer().map_err(|e| {
                ZqlError::internal(format_network_error(extract_js_error_message(&e)))
            })?;
            let buf = JsFuture::from(buf_promise)
                .await
                .map_err(map_fetch_js_error)?;
            js_sys::Uint8Array::new(&buf).to_vec()
        };

        abort_guard.completed = true;
        Ok(RawResponse {
            status,
            headers: collected_headers,
            body: body_bytes,
        })
    }

    struct ActiveEventSource {
        source: web_sys::EventSource,
        on_open: Closure<dyn FnMut(web_sys::Event)>,
        on_operations: Closure<dyn FnMut(web_sys::MessageEvent)>,
        on_timeout: Closure<dyn FnMut(web_sys::MessageEvent)>,
        on_error: Closure<dyn FnMut(web_sys::Event)>,
    }

    impl Drop for ActiveEventSource {
        fn drop(&mut self) {
            let target: &web_sys::EventTarget = self.source.as_ref();
            let _ = target.remove_event_listener_with_callback(
                "open",
                self.on_open.as_ref().unchecked_ref(),
            );
            let _ = target.remove_event_listener_with_callback(
                "operations",
                self.on_operations.as_ref().unchecked_ref(),
            );
            let _ = target.remove_event_listener_with_callback(
                "timeout",
                self.on_timeout.as_ref().unchecked_ref(),
            );
            let _ = target.remove_event_listener_with_callback(
                "error",
                self.on_error.as_ref().unchecked_ref(),
            );
            self.source.close();
        }
    }

    struct ReconnectState {
        client: HttpWorkbenchClient,
        conn_id: Option<i64>,
        url: String,
        tx: mpsc::UnboundedSender<BackendEvent>,
        active: Option<ActiveEventSource>,
        timer_id: Option<i32>,
        _timer_cb: Option<Closure<dyn FnMut()>>,
        backoff_ms: i32,
        auth_probe_in_flight: bool,
        closed: bool,
    }

    fn connect_event_source(state_rc: &Rc<RefCell<ReconnectState>>) -> ZqlResult<()> {
        let url = {
            let st = state_rc.borrow();
            if st.closed {
                return Ok(());
            }
            st.url.clone()
        };

        let source = web_sys::EventSource::new(&url)
            .map_err(|e| ZqlError::internal(format_network_error(extract_js_error_message(&e))))?;

        let st_open = Rc::downgrade(state_rc);
        let on_open = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            if let Some(rc) = st_open.upgrade() {
                rc.borrow_mut().backoff_ms = 1_000;
            }
        });

        let st_ops = Rc::downgrade(state_rc);
        let on_operations =
            Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
                if let Some(rc) = st_ops.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.backoff_ms = 1_000;
                    if let Some(data) = ev.data().as_string()
                        && let Some(event) = parse_operations_event_data(&data)
                    {
                        let _ = st.tx.unbounded_send(event);
                    }
                }
            });

        let st_timeout = Rc::downgrade(state_rc);
        let on_timeout =
            Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |_ev: web_sys::MessageEvent| {
                if let Some(rc) = st_timeout.upgrade() {
                    // Defer teardown/reconnect to a microtask so `ActiveEventSource::drop` never
                    // runs synchronously inside its own event handler closure.
                    wasm_bindgen_futures::spawn_local(async move {
                        schedule_reconnect(&rc, true);
                    });
                }
            });

        let st_err = Rc::downgrade(state_rc);
        let on_error = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            if let Some(rc) = st_err.upgrade() {
                let is_closed = rc
                    .borrow()
                    .active
                    .as_ref()
                    .is_some_and(|a| a.source.ready_state() == web_sys::EventSource::CLOSED);
                if is_closed {
                    wasm_bindgen_futures::spawn_local(async move {
                        handle_closed_event_source(rc).await;
                    });
                }
            }
        });

        let target: &web_sys::EventTarget = source.as_ref();
        let _ = target.add_event_listener_with_callback("open", on_open.as_ref().unchecked_ref());
        let _ = target.add_event_listener_with_callback(
            "operations",
            on_operations.as_ref().unchecked_ref(),
        );
        let _ = target
            .add_event_listener_with_callback("timeout", on_timeout.as_ref().unchecked_ref());
        let _ =
            target.add_event_listener_with_callback("error", on_error.as_ref().unchecked_ref());

        let mut st = state_rc.borrow_mut();
        st.active = Some(ActiveEventSource {
            source,
            on_open,
            on_operations,
            on_timeout,
            on_error,
        });
        Ok(())
    }

    async fn handle_closed_event_source(state_rc: Rc<RefCell<ReconnectState>>) {
        let (client, conn_id) = {
            let mut st = state_rc.borrow_mut();
            if st.closed || st.auth_probe_in_flight {
                return;
            }
            st.auth_probe_in_flight = true;
            st.active = None;
            (st.client.clone(), st.conn_id)
        };

        // Browser `EventSource` hides HTTP status codes on `error`; probe auth/permission state
        // before scheduling reconnect so 401/403 stops immediately instead of spinning forever.
        if let Ok(status) = AuthApi::status(&client).await
            && status.auth_mode != AuthMode::Disabled
            && !status.authenticated
        {
            let mut st = state_rc.borrow_mut();
            st.auth_probe_in_flight = false;
            st.closed = true;
            st.tx.close_channel();
            drop(st);
            client.notify_auth_expired();
            return;
        }

        if let Some(cid) = conn_id {
            match client
                .send_raw(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/connections/{cid}"),
                ))
                .await
            {
                Err(err)
                    if err.status == 401
                        || err.status == 403
                        || err.status == 404
                        || matches!(
                            err.code,
                            ErrorCode::AuthRequired | ErrorCode::AccessDenied | ErrorCode::NotFound
                        ) =>
                {
                    let mut st = state_rc.borrow_mut();
                    st.auth_probe_in_flight = false;
                    st.closed = true;
                    st.tx.close_channel();
                    return;
                }
                _ => {}
            }
        }

        {
            let mut st = state_rc.borrow_mut();
            st.auth_probe_in_flight = false;
            if st.closed {
                return;
            }
        }
        schedule_reconnect(&state_rc, false);
    }

    fn schedule_reconnect(state_rc: &Rc<RefCell<ReconnectState>>, immediate: bool) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let delay = {
            let mut st = state_rc.borrow_mut();
            if st.closed {
                return;
            }
            st.active = None;
            if let Some(prev) = st.timer_id.take() {
                window.clear_timeout_with_handle(prev);
            }
            if immediate {
                st.backoff_ms = 1_000;
                500
            } else {
                let d = st.backoff_ms;
                st.backoff_ms = (st.backoff_ms.saturating_mul(2)).min(30_000);
                d
            }
        };

        let weak = Rc::downgrade(state_rc);
        let cb = Closure::<dyn FnMut()>::new(move || {
            let Some(rc) = weak.upgrade() else {
                return;
            };
            wasm_bindgen_futures::spawn_local(async move {
                {
                    let mut st = rc.borrow_mut();
                    st.timer_id = None;
                    st._timer_cb = None;
                    if st.closed {
                        return;
                    }
                }
                if connect_event_source(&rc).is_err() {
                    schedule_reconnect(&rc, false);
                }
            });
        });
        if let Ok(handle) = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(cb.as_ref().unchecked_ref(), delay)
        {
            let mut st = state_rc.borrow_mut();
            st.timer_id = Some(handle);
            st._timer_cb = Some(cb);
        }
    }

    struct WasmEventSourceStream {
        rx: mpsc::UnboundedReceiver<BackendEvent>,
        state: Rc<RefCell<ReconnectState>>,
    }

    impl Stream for WasmEventSourceStream {
        type Item = BackendEvent;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Pin::new(&mut self.rx).poll_next(cx)
        }
    }

    impl Drop for WasmEventSourceStream {
        fn drop(&mut self) {
            let mut st = self.state.borrow_mut();
            st.closed = true;
            st.active = None;
            if let Some(timer) = st.timer_id.take()
                && let Some(window) = web_sys::window()
            {
                window.clear_timeout_with_handle(timer);
            }
            st._timer_cb = None;
        }
    }

    pub(super) fn open_sse_stream(
        client: HttpWorkbenchClient,
        conn_id: Option<i64>,
        url: String,
    ) -> ZqlResult<ClientEventStream> {
        let (tx, rx) = mpsc::unbounded();
        let state = Rc::new(RefCell::new(ReconnectState {
            client,
            conn_id,
            url,
            tx,
            active: None,
            timer_id: None,
            _timer_cb: None,
            backoff_ms: 1_000,
            auth_probe_in_flight: false,
            closed: false,
        }));
        connect_event_source(&state)?;
        Ok(Box::pin(WasmEventSourceStream { rx, state }))
    }
}

// ── Native Transport (`reqwest` + pure-Rust Cookie Jar + SSE parser) ─────────

#[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
#[derive(Clone)]
pub(crate) struct NativeTransport {
    client: reqwest::Client,
    cookies: std::sync::Arc<std::sync::RwLock<HashMap<String, String>>>,
}

#[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
impl NativeTransport {
    pub(crate) fn new() -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            cookies: std::sync::Arc::new(std::sync::RwLock::new(HashMap::new())),
        }
    }

    fn cookie_header_value(&self) -> Option<String> {
        let guard = self.cookies.read().ok()?;
        if guard.is_empty() {
            return None;
        }
        let joined = guard
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        Some(joined)
    }

    fn absorb_set_cookies(&self, headers: &reqwest::header::HeaderMap) {
        let Ok(mut jar) = self.cookies.write() else {
            return;
        };
        for raw in headers.get_all(reqwest::header::SET_COOKIE) {
            let Ok(text) = raw.to_str() else {
                continue;
            };
            let mut parts = text.split(';').map(str::trim);
            let Some(first) = parts.next() else {
                continue;
            };
            let Some((name, val)) = first.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let val = val.trim();
            if name.is_empty() {
                continue;
            }
            let expired = val.is_empty()
                || parts.any(|attr| {
                    attr.eq_ignore_ascii_case("max-age=0")
                        || attr.to_ascii_lowercase().starts_with("max-age=-")
                });
            if expired {
                jar.remove(name);
            } else {
                jar.insert(name.to_string(), val.to_string());
            }
        }
    }

    pub(crate) async fn fetch_raw(
        &self,
        url: &str,
        method: HttpMethod,
        headers: Vec<(String, String)>,
        body: RequestBody,
    ) -> ZqlResult<RawResponse> {
        let req_method = match method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Patch => reqwest::Method::PATCH,
            HttpMethod::Delete => reqwest::Method::DELETE,
        };
        let mut builder = self.client.request(req_method, url);
        if let Some(cookie) = self.cookie_header_value() {
            builder = builder.header(reqwest::header::COOKIE, cookie);
        }
        for (k, v) in headers {
            builder = builder.header(k, v);
        }
        match body {
            RequestBody::Empty => {}
            RequestBody::Json(bytes) => {
                builder = builder.body(bytes);
            }
            RequestBody::Binary { bytes, .. } => {
                builder = builder.body(bytes);
            }
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| ZqlError::internal(format_network_error(e)))?;
        self.absorb_set_cookies(resp.headers());

        let status = resp.status().as_u16();
        let mut collected = HashMap::new();
        for (k, v) in resp.headers() {
            if let Ok(val) = v.to_str() {
                collected.insert(k.as_str().to_ascii_lowercase(), val.to_string());
            }
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| ZqlError::internal(format_network_error(e)))?
            .to_vec();

        Ok(RawResponse {
            status,
            headers: collected,
            body,
        })
    }

    pub(crate) async fn open_sse_stream(
        &self,
        client: HttpWorkbenchClient,
        url: String,
    ) -> ZqlResult<ClientEventStream> {
        use futures::StreamExt as _;
        use std::collections::VecDeque;

        const MAX_CONSECUTIVE_ERRORS: u32 = 16;

        async fn sleep_backoff(delay: std::time::Duration) {
            let (tx, rx) = futures::channel::oneshot::channel::<()>();
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let _ = tx.send(());
            });
            let _ = rx.await;
        }

        fn is_auth_or_forbidden(err: &ZqlError) -> bool {
            err.status == 401
                || err.status == 403
                || matches!(
                    err.code,
                    ErrorCode::AuthRequired | ErrorCode::AccessDenied
                )
        }

        let connect =
            |transport: NativeTransport, client: HttpWorkbenchClient, target: String| async move {
                let mut builder = transport
                    .client
                    .get(&target)
                    .header(reqwest::header::ACCEPT, "text/event-stream")
                    .header("x-zql-lang", current_locale().code());
                if let Some(cookie) = transport.cookie_header_value() {
                    builder = builder.header(reqwest::header::COOKIE, cookie);
                }
                let resp = builder
                    .send()
                    .await
                    .map_err(|e| ZqlError::internal(format_network_error(e)))?;
                transport.absorb_set_cookies(resp.headers());
                let status = resp.status().as_u16();
                if !(200..300).contains(&status) {
                    let body = resp.bytes().await.unwrap_or_default();
                    let err = decode_error_response(status, &body);
                    if status == 401 || err.code == ErrorCode::AuthRequired {
                        client.notify_auth_expired();
                    }
                    return Err(err);
                }
                Ok(resp.bytes_stream())
            };

        let initial_stream = connect(self.clone(), client.clone(), url.clone()).await?;
        let transport = self.clone();

        struct NativeSseState<S> {
            transport: NativeTransport,
            client: HttpWorkbenchClient,
            url: String,
            stream: S,
            parser: SseFrameParser,
            pending: VecDeque<BackendEvent>,
            consecutive_errors: u32,
            backoff_ms: u64,
            rotate_on_next: bool,
        }

        let state = NativeSseState {
            transport,
            client,
            url,
            stream: initial_stream,
            parser: SseFrameParser::default(),
            pending: VecDeque::new(),
            consecutive_errors: 0,
            backoff_ms: 1_000,
            rotate_on_next: false,
        };

        let ev_stream = futures::stream::unfold(state, move |mut st| async move {
            loop {
                if let Some(ev) = st.pending.pop_front() {
                    return Some((ev, st));
                }

                let mut need_transient_retry = false;
                if st.rotate_on_next {
                    st.rotate_on_next = false;
                    // Normal server-side SSE rotation (`event: timeout`): reset backoff/error
                    // counters and reconnect immediately without capping long-lived sessions.
                    st.consecutive_errors = 0;
                    st.backoff_ms = 1_000;
                    match connect(st.transport.clone(), st.client.clone(), st.url.clone()).await {
                        Ok(next_stream) => {
                            st.stream = next_stream;
                            st.parser = SseFrameParser::default();
                        }
                        Err(err) if is_auth_or_forbidden(&err) => return None,
                        Err(_) => {
                            need_transient_retry = true;
                        }
                    }
                }

                if !need_transient_retry {
                    match st.stream.next().await {
                        Some(Ok(chunk)) => {
                            st.consecutive_errors = 0;
                            st.backoff_ms = 1_000;
                            for frame in st.parser.push_bytes(&chunk) {
                                if frame.event == "timeout" {
                                    st.rotate_on_next = true;
                                } else if frame.event == "operations"
                                    && let Some(ev) = parse_operations_event_data(&frame.data)
                                {
                                    st.pending.push_back(ev);
                                }
                            }
                            continue;
                        }
                        Some(Err(_)) | None => {
                            need_transient_retry = true;
                        }
                    }
                }

                if need_transient_retry {
                    let mut reconnected = false;
                    while st.consecutive_errors < MAX_CONSECUTIVE_ERRORS {
                        st.consecutive_errors += 1;
                        let delay = std::time::Duration::from_millis(st.backoff_ms);
                        st.backoff_ms = (st.backoff_ms.saturating_mul(2)).min(30_000);
                        sleep_backoff(delay).await;
                        match connect(st.transport.clone(), st.client.clone(), st.url.clone()).await
                        {
                            Ok(next_stream) => {
                                st.stream = next_stream;
                                st.parser = SseFrameParser::default();
                                reconnected = true;
                                break;
                            }
                            Err(err) if is_auth_or_forbidden(&err) => return None,
                            Err(_) => {}
                        }
                    }
                    if !reconnected {
                        return None;
                    }
                }
            }
        });

        Ok(Box::pin(ev_stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_builder_and_percent_encoding_handle_unicode_and_symbols() {
        assert_eq!(
            build_url(
                "http://127.0.0.1:8080/",
                "/api/metadata/1/search",
                &[
                    ("keyword".into(), "订单 & a=b".into()),
                    ("limit".into(), "50".into()),
                ]
            ),
            "http://127.0.0.1:8080/api/metadata/1/search?keyword=%E8%AE%A2%E5%8D%95%20%26%20a%3Db&limit=50"
        );
        assert_eq!(
            build_url("", "/api/auth/status", &[]),
            "/api/auth/status"
        );
    }

    #[test]
    fn decode_error_response_preserves_structured_guard_errors() {
        let payload = serde_json::to_vec(
            &ZqlError::conflict(
                ErrorCode::ProductionConfirmationRequired,
                "Production confirmation required",
            )
            .with_confirmation_text("prod-orders")
            .with_statements(vec!["DELETE FROM orders".into()]),
        )
        .unwrap();
        let parsed = decode_error_response(409, &payload);
        assert_eq!(parsed.status, 409);
        assert_eq!(parsed.code, ErrorCode::ProductionConfirmationRequired);
        assert_eq!(parsed.confirmation_text.as_deref(), Some("prod-orders"));
        assert_eq!(parsed.statements, vec!["DELETE FROM orders"]);

        let plain = decode_error_response(502, b"Bad Gateway");
        assert_eq!(plain.status, 502);
        assert_eq!(plain.code, ErrorCode::InternalError);
    }

    #[test]
    fn content_disposition_and_sse_frame_parser() {
        assert_eq!(
            parse_content_disposition_filename(Some("attachment; filename=\"backup-42.sql\""))
                .as_deref(),
            Some("backup-42.sql")
        );

        let mut parser = SseFrameParser::default();
        let part1 = b": keep-alive\n\nevent: operations\ndata: {\"total\":0,\"backups\":0,";
        assert!(parser.push_bytes(part1).is_empty());
        let part2 = b"\"restores\":0,\"sqlFiles\":0,\"scheduledQueries\":0,\"migrations\":0,\"items\":[]}\n\n";
        let frames = parser.push_bytes(part2);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event, "operations");
        let parsed = parse_operations_event_data(&frames[0].data).unwrap();
        assert!(matches!(parsed, BackendEvent::OperationsChanged(snap) if snap.total == 0));
    }

    #[test]
    fn sse_frame_parser_preserves_multibyte_utf8_across_chunks() {
        let mut parser = SseFrameParser::default();
        let snap = ActiveOperationsSnapshot::from_items(vec![zql_core::ActiveOperationItem {
            id: "op:1".into(),
            kind: zql_core::OperationKind::SqlFile,
            connection_id: Some(1),
            title: "订单备份与恢复测试".into(),
            status: "RUNNING".into(),
            phase: Some("EXECUTING".into()),
            progress_current: 1,
            progress_total: 2,
            started_at: "2026-01-01T00:00:00Z".into(),
        }]);
        let raw = format!(
            "event: operations\ndata: {}\n\n",
            serde_json::to_string(&snap).unwrap()
        );
        let bytes = raw.as_bytes();
        // Feed byte-by-byte to split every 3-byte Chinese UTF-8 character across chunk boundaries.
        let mut frames = Vec::new();
        for b in bytes {
            frames.extend(parser.push_bytes(&[*b]));
        }
        assert_eq!(frames.len(), 1);
        assert!(!frames[0].data.contains('\u{FFFD}'));
        assert!(frames[0].data.contains("订单备份与恢复测试"));
        let parsed = parse_operations_event_data(&frames[0].data).unwrap();
        match parsed {
            BackendEvent::OperationsChanged(decoded) => {
                assert_eq!(decoded.items.len(), 1);
                assert_eq!(decoded.items[0].title, "订单备份与恢复测试");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn finalize_export_response_parses_row_count_header() {
        let mut headers = HashMap::new();
        headers.insert("content-type".into(), "text/csv; charset=utf-8".into());
        headers.insert(
            "content-disposition".into(),
            "attachment; filename=\"orders.csv\"".into(),
        );
        headers.insert("x-export-row-count".into(), "42".into());
        headers.insert("x-export-truncated".into(), "true".into());
        headers.insert("x-export-row-limit".into(), "100".into());

        let outcome = finalize_export_response(
            RawResponse {
                status: 200,
                headers,
                body: b"id\n1\n".to_vec(),
            },
            ExportTarget::BrowserDownload {
                suggested_name: "fallback.csv".into(),
            },
            "fallback.csv",
        )
        .unwrap();
        match outcome {
            ExportOutcome::Artifact(art) => {
                assert_eq!(art.file_name, "orders.csv");
                assert_eq!(art.row_count, 42);
                assert!(art.truncated);
                assert_eq!(art.row_limit, Some(100));
            }
            other => panic!("expected Artifact, got {other:?}"),
        }
    }
}
