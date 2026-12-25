use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use std::path::{Component, Path, PathBuf};

use crate::auth::{ServerMode, ServerState};
use crate::i18n::web::WebMsg;

pub const STATIC_DIR_ENV: &str = "ZQL_WEB_STATIC_DIR";

/// Default Content-Security-Policy for the embedded zero-build Web UI and hosted static SPA.
/// Allows inline `<script>` / `<style>` used by `web_ui/index.html` while blocking external
/// origins, plugins, base hijacking, cross-origin form submission, and clickjacking frames.
const DEFAULT_WEB_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

fn apply_security_headers(headers: &mut HeaderMap, include_csp: bool) {
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if include_csp {
        headers.insert(
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static(DEFAULT_WEB_CSP),
        );
    }
}

/// Pure-Rust embedded zero-Node Web workbench & admin console HTML.
pub const EMBEDDED_WEB_INDEX_HTML: &str = include_str!("web_ui/index.html");

/// Read optional `ZQL_WEB_STATIC_DIR` from environment.
pub fn static_dir_from_env() -> Option<PathBuf> {
    std::env::var(STATIC_DIR_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Fallback handler for `ServerMode::Web` static frontend hosting.
/// Never intercepts `/api/*` or `/mcp` (returns 404 JSON for unmatched API paths).
pub async fn web_static_fallback(State(state): State<ServerState>, uri: Uri) -> Response {
    let raw_path = uri.path();
    if raw_path == "/api"
        || raw_path.starts_with("/api/")
        || raw_path == "/mcp"
        || raw_path.starts_with("/mcp/")
    {
        let body = serde_json::json!({
            "status": 404,
            "code": "NOT_FOUND",
            "message": WebMsg::ApiPathNotFound.text(),
        })
        .to_string();
        let mut resp = (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
            body,
        )
            .into_response();
        apply_security_headers(resp.headers_mut(), false);
        return resp;
    }

    if state.mode != ServerMode::Web {
        return StatusCode::NOT_FOUND.into_response();
    }

    if let Some(ref root) = state.static_dir {
        return serve_from_dir(root, raw_path).await;
    }

    serve_embedded_index()
}

fn serve_embedded_index() -> Response {
    let mut resp = (StatusCode::OK, EMBEDDED_WEB_INDEX_HTML).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    apply_security_headers(resp.headers_mut(), true);
    resp
}

async fn serve_from_dir(root: &Path, raw_path: &str) -> Response {
    let Ok(canon_root) = tokio::fs::canonicalize(root).await else {
        return (StatusCode::NOT_FOUND, WebMsg::StaticDirNotFound.text()).into_response();
    };

    let rel = sanitize_relative_path(raw_path);
    let is_asset = raw_path.starts_with("/assets/");

    if let Some(rel_path) = rel
        && !rel_path.as_os_str().is_empty()
    {
        let candidate = canon_root.join(&rel_path);
        if let Ok(canon_file) = tokio::fs::canonicalize(&candidate).await
            && canon_file.starts_with(&canon_root)
            && canon_file.is_file()
        {
            return stream_static_file(&canon_file, is_asset).await;
        }
        // Missing file under `/assets/*` should return 404 rather than HTML
        if is_asset {
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    // SPA fallback to `<static_dir>/index.html`
    let index_path = canon_root.join("index.html");
    if let Ok(canon_index) = tokio::fs::canonicalize(&index_path).await
        && canon_index.starts_with(&canon_root)
        && canon_index.is_file()
    {
        return stream_static_file(&canon_index, false).await;
    }

    serve_embedded_index()
}

async fn stream_static_file(path: &Path, immutable: bool) -> Response {
    let Ok(file) = tokio::fs::File::open(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let stream = tokio_util::io::ReaderStream::new(file);
    let mut resp = Body::from_stream(stream).into_response();
    let mime = guess_mime_type(path);
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    let cache = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    apply_security_headers(resp.headers_mut(), mime.starts_with("text/html"));
    resp
}

fn sanitize_relative_path(raw_path: &str) -> Option<PathBuf> {
    let trimmed = raw_path.trim_start_matches('/');
    let mut out = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn guess_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("wasm") => "application/wasm",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
