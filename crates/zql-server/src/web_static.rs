use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use std::path::{Component, Path, PathBuf};

use crate::auth::{ServerMode, ServerState};
use crate::i18n::web::WebMsg;

pub const STATIC_DIR_ENV: &str = "ZQL_WEB_STATIC_DIR";

/// Default Content-Security-Policy for the embedded zero-build Web UI and hosted GPUI WASM SPA.
/// Allows inline `<script>` / `<style>` used by `web_ui/index.html` and `'wasm-unsafe-eval'`
/// required for WebAssembly instantiation while blocking external origins, plugins, base
/// hijacking, cross-origin form submission, and clickjacking frames.
pub const DEFAULT_WEB_CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

fn apply_security_headers(headers: &mut HeaderMap, include_csp: bool) {
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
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

fn not_found_response() -> Response {
    let mut resp = StatusCode::NOT_FOUND.into_response();
    apply_security_headers(resp.headers_mut(), false);
    resp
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

/// Resolve the static Web UI directory using the 4-tier priority order:
/// 1. Explicit CLI `--static-dir <DIR>`
/// 2. Environment variable `ZQL_WEB_STATIC_DIR`
/// 3. `<exe_dir>/web-dist` (only when it contains `index.html`)
/// 4. `<exe_dir>/../share/zql/web-dist` (only when it contains `index.html`)
///
/// Falls back to `None` (serving the embedded zero-build `EMBEDDED_WEB_INDEX_HTML`).
pub fn resolve_static_dir_with(
    cli_static_dir: Option<PathBuf>,
    env_static_dir: Option<PathBuf>,
    exe_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = cli_static_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir);
    }
    if let Some(dir) = env_static_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir);
    }
    if let Some(base) = exe_dir {
        let sibling = base.join("web-dist");
        if sibling.join("index.html").is_file() {
            return Some(sibling);
        }
        if let Some(parent) = base.parent() {
            let shared = parent.join("share").join("zql").join("web-dist");
            if shared.join("index.html").is_file() {
                return Some(shared);
            }
        }
    }
    None
}

/// Resolve the static Web UI directory using live `ZQL_WEB_STATIC_DIR` and `std::env::current_exe()`.
pub fn resolve_static_dir(cli_static_dir: Option<PathBuf>) -> Option<PathBuf> {
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(Path::parent);
    resolve_static_dir_with(cli_static_dir, static_dir_from_env(), exe_dir)
}

/// Fallback handler for `ServerMode::Web` static frontend hosting.
/// Never intercepts `/api/*` or `/mcp` (returns 404 JSON for unmatched API paths).
pub async fn web_static_fallback(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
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
        return serve_from_dir(root, raw_path, &headers).await;
    }

    serve_embedded_index()
}

fn serve_embedded_index() -> Response {
    let mut resp = (StatusCode::OK, EMBEDDED_WEB_INDEX_HTML).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    apply_security_headers(resp.headers_mut(), true);
    resp
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrecompressedEncoding {
    Brotli,
    Gzip,
}

impl PrecompressedEncoding {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Brotli => ".br",
            Self::Gzip => ".gz",
        }
    }

    const fn header_value(self) -> &'static str {
        match self {
            Self::Brotli => "br",
            Self::Gzip => "gzip",
        }
    }

    const fn priority(self) -> u8 {
        match self {
            Self::Brotli => 2,
            Self::Gzip => 1,
        }
    }
}

/// Parse `Accept-Encoding` headers with RFC 9110 `q=` quality weights, returning accepted
/// precompressed encodings in preference order (preferring `br` over `gzip` on equal weights).
fn preferred_encodings(headers: &HeaderMap) -> Vec<PrecompressedEncoding> {
    let mut br_q: Option<f32> = None;
    let mut gzip_q: Option<f32> = None;

    for val in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for item in raw.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split(';');
            let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let mut q = 1.0_f32;
            let mut valid_q = true;
            for param in parts {
                let p = param.trim();
                if let Some((k, v)) = p.split_once('=')
                    && k.trim().eq_ignore_ascii_case("q")
                {
                    match v.trim().parse::<f32>() {
                        Ok(parsed) if parsed.is_finite() && (0.0..=1.0).contains(&parsed) => {
                            q = parsed;
                        }
                        _ => {
                            valid_q = false;
                        }
                    }
                }
            }
            if !valid_q {
                continue;
            }
            match coding.as_str() {
                "br" => br_q = Some(q),
                "gzip" | "x-gzip" => {
                    gzip_q = Some(gzip_q.map_or(q, |prev| prev.max(q)));
                }
                _ => {}
            }
        }
    }

    let mut accepted: Vec<(PrecompressedEncoding, f32)> = Vec::with_capacity(2);
    if let Some(q) = br_q
        && q > 0.0
    {
        accepted.push((PrecompressedEncoding::Brotli, q));
    }
    if let Some(q) = gzip_q
        && q > 0.0
    {
        accepted.push((PrecompressedEncoding::Gzip, q));
    }
    accepted.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| b.0.priority().cmp(&a.0.priority()))
    });
    accepted.into_iter().map(|(enc, _)| enc).collect()
}

fn append_extension(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn is_already_compressed(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("br" | "gz")
    )
}

/// Returns `true` when `raw_path` / `rel_path` targets a static asset that must return `404`
/// instead of falling back to `index.html` (preventing WASM/JS/font MIME mismatch errors).
fn is_static_asset_path(raw_path: &str, rel_path: &Path) -> bool {
    if raw_path.starts_with("/assets/") {
        return true;
    }
    matches!(
        rel_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some(
            "wasm"
                | "js"
                | "mjs"
                | "cjs"
                | "css"
                | "ttf"
                | "otf"
                | "woff"
                | "woff2"
                | "eot"
                | "svg"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "ico"
                | "avif"
                | "json"
                | "map"
                | "txt"
                | "xml"
                | "br"
                | "gz"
                | "webmanifest"
        )
    )
}

async fn serve_from_dir(root: &Path, raw_path: &str, headers: &HeaderMap) -> Response {
    let Ok(canon_root) = tokio::fs::canonicalize(root).await else {
        let mut resp = (StatusCode::NOT_FOUND, WebMsg::StaticDirNotFound.text()).into_response();
        apply_security_headers(resp.headers_mut(), false);
        return resp;
    };

    let Some(rel_path) = sanitize_relative_path(raw_path) else {
        return not_found_response();
    };
    let encodings = preferred_encodings(headers);
    let immutable = raw_path.starts_with("/assets/");

    if !rel_path.as_os_str().is_empty() {
        let candidate = canon_root.join(&rel_path);
        if let Some(resp) =
            try_serve_negotiated_file(&canon_root, &candidate, &encodings, immutable).await
        {
            return resp;
        }
        // Missing static assets (under `/assets/*` or with static resource extensions) must
        // return 404 rather than SPA HTML fallback.
        if is_static_asset_path(raw_path, &rel_path) {
            return not_found_response();
        }
    }

    // SPA fallback to `<static_dir>/index.html` (also supporting precompressed `.br`/`.gz`).
    let index_path = canon_root.join("index.html");
    if let Some(resp) =
        try_serve_negotiated_file(&canon_root, &index_path, &encodings, false).await
    {
        return resp;
    }

    serve_embedded_index()
}

async fn try_serve_negotiated_file(
    canon_root: &Path,
    candidate: &Path,
    encodings: &[PrecompressedEncoding],
    immutable: bool,
) -> Option<Response> {
    // Block symlink escapes before serving either original or companion artifacts.
    if tokio::fs::symlink_metadata(candidate).await.is_ok() {
        match tokio::fs::canonicalize(candidate).await {
            Ok(c) if c.starts_with(canon_root) => {}
            _ => return Some(not_found_response()),
        }
    }

    let original_mime = guess_mime_type(candidate);
    let negotiable = !is_already_compressed(candidate);

    if negotiable {
        for &enc in encodings {
            let companion = append_extension(candidate, enc.suffix());
            if let Ok(canon_comp) = tokio::fs::canonicalize(&companion).await
                && canon_comp.starts_with(canon_root)
                && canon_comp.is_file()
            {
                return Some(
                    stream_static_file(&canon_comp, original_mime, Some(enc), true, immutable)
                        .await,
                );
            }
        }
    }

    if let Ok(canon_file) = tokio::fs::canonicalize(candidate).await
        && canon_file.starts_with(canon_root)
        && canon_file.is_file()
    {
        return Some(
            stream_static_file(&canon_file, original_mime, None, negotiable, immutable).await,
        );
    }

    None
}

async fn stream_static_file(
    path: &Path,
    content_type: &'static str,
    encoding: Option<PrecompressedEncoding>,
    vary_accept_encoding: bool,
    immutable: bool,
) -> Response {
    let Ok(file) = tokio::fs::File::open(path).await else {
        return not_found_response();
    };
    let content_len = file.metadata().await.ok().map(|m| m.len());
    let stream = tokio_util::io::ReaderStream::new(file);
    let mut resp = Body::from_stream(stream).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Some(enc) = encoding {
        resp.headers_mut().insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(enc.header_value()),
        );
    }
    if vary_accept_encoding {
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if let Some(len) = content_len
        && let Ok(hv) = HeaderValue::from_str(&len.to_string())
    {
        resp.headers_mut().insert(header::CONTENT_LENGTH, hv);
    }
    let cache = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    apply_security_headers(resp.headers_mut(), content_type.starts_with("text/html"));
    resp
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn sanitize_relative_path(raw_path: &str) -> Option<PathBuf> {
    if raw_path.contains(['\0', '\\']) {
        return None;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%00") || lower.contains("%5c") || lower.contains("%2f") {
        return None;
    }
    let decoded = percent_decode_path(raw_path);
    if decoded.contains(['\0', '\\']) {
        return None;
    }
    for candidate in [raw_path, decoded.as_str()] {
        let trimmed = candidate.trim_start_matches('/');
        for comp in Path::new(trimmed).components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
    }
    let trimmed = decoded.trim_start_matches('/');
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
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("avif") => "image/avif",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::sync::Arc;
    use uuid::Uuid;
    use zql_ops::AppServices;
    use zql_store::{AppHome, CryptoService, Store};

    fn test_web_state(static_dir: Option<PathBuf>) -> (ServerState, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zql-web-static-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(
            Store::open_with_crypto(
                AppHome::new(&dir),
                Arc::new(CryptoService::new("web-static-test-key")),
            )
            .unwrap(),
        );
        let services = AppServices::from_store(store);
        let mut state = ServerState::new(services, ServerMode::Web, crate::auth::AuthMode::Local);
        state.static_dir = static_dir;
        (state, dir)
    }

    #[test]
    fn resolve_static_dir_honors_four_tier_priority_and_skips_dirs_without_index_html() {
        let root = std::env::temp_dir().join(format!("zql-static-discover-{}", Uuid::new_v4()));
        let bin_dir = root.join("bin");
        let sibling_dist = bin_dir.join("web-dist");
        let shared_dist = root.join("share").join("zql").join("web-dist");
        let cli_dir = root.join("cli-dist");
        let env_dir = root.join("env-dist");

        std::fs::create_dir_all(&sibling_dist).unwrap();
        std::fs::create_dir_all(&shared_dist).unwrap();
        std::fs::create_dir_all(&cli_dir).unwrap();
        std::fs::create_dir_all(&env_dir).unwrap();

        // Tier 4 fallback to embedded None when neither candidate dir contains index.html
        assert_eq!(resolve_static_dir_with(None, None, Some(&bin_dir)), None);

        // `<exe_dir>/web-dist` exists without index.html -> skipped; `<exe_dir>/../share/zql/web-dist`
        // with index.html is picked (Tier 4)
        std::fs::write(shared_dist.join("index.html"), "<html>shared</html>").unwrap();
        assert_eq!(
            resolve_static_dir_with(None, None, Some(&bin_dir)),
            Some(shared_dist.clone())
        );

        // Adding index.html to `<exe_dir>/web-dist` makes Tier 3 win over Tier 4
        std::fs::write(sibling_dist.join("index.html"), "<html>sibling</html>").unwrap();
        assert_eq!(
            resolve_static_dir_with(None, None, Some(&bin_dir)),
            Some(sibling_dist.clone())
        );

        // Environment variable (Tier 2) beats Tier 3 & Tier 4
        assert_eq!(
            resolve_static_dir_with(None, Some(env_dir.clone()), Some(&bin_dir)),
            Some(env_dir.clone())
        );

        // Explicit CLI `--static-dir` (Tier 1) beats Tier 2, Tier 3 & Tier 4
        assert_eq!(
            resolve_static_dir_with(Some(cli_dir.clone()), Some(env_dir), Some(&bin_dir)),
            Some(cli_dir)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn default_csp_allows_wasm_unsafe_eval_and_keeps_strict_directives() {
        assert!(DEFAULT_WEB_CSP.contains("script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'"));
        assert!(DEFAULT_WEB_CSP.contains("default-src 'self'"));
        assert!(DEFAULT_WEB_CSP.contains("object-src 'none'"));
        assert!(DEFAULT_WEB_CSP.contains("frame-ancestors 'none'"));
        assert!(DEFAULT_WEB_CSP.contains("base-uri 'self'"));
        assert!(DEFAULT_WEB_CSP.contains("form-action 'self'"));
    }

    #[test]
    fn mime_types_cover_wasm_fonts_images_and_sourcemaps() {
        assert_eq!(guess_mime_type(Path::new("app.wasm")), "application/wasm");
        assert_eq!(guess_mime_type(Path::new("NotoSans.ttf")), "font/ttf");
        assert_eq!(guess_mime_type(Path::new("FiraMono.otf")), "font/otf");
        assert_eq!(guess_mime_type(Path::new("Inter.woff2")), "font/woff2");
        assert_eq!(guess_mime_type(Path::new("Inter.woff")), "font/woff");
        assert_eq!(guess_mime_type(Path::new("favicon.ico")), "image/x-icon");
        assert_eq!(guess_mime_type(Path::new("hero.webp")), "image/webp");
        assert_eq!(
            guess_mime_type(Path::new("bundle.mjs")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            guess_mime_type(Path::new("app.js.map")),
            "application/json; charset=utf-8"
        );
    }

    #[test]
    fn accept_encoding_negotiation_prefers_br_and_honors_q_weights() {
        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, deflate, br"),
        );
        assert_eq!(
            preferred_encodings(&h),
            vec![PrecompressedEncoding::Brotli, PrecompressedEncoding::Gzip]
        );

        let mut h_q0 = HeaderMap::new();
        h_q0.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br;q=0, gzip;q=0.8"),
        );
        assert_eq!(preferred_encodings(&h_q0), vec![PrecompressedEncoding::Gzip]);

        let mut h_pref_gzip = HeaderMap::new();
        h_pref_gzip.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("br;q=0.4, gzip;q=0.9"),
        );
        assert_eq!(
            preferred_encodings(&h_pref_gzip),
            vec![PrecompressedEncoding::Gzip, PrecompressedEncoding::Brotli]
        );
    }

    #[tokio::test]
    async fn static_dir_negotiates_br_gz_serves_fonts_blocks_traversal_and_404s_missing_assets() {
        let root_parent =
            std::env::temp_dir().join(format!("zql-static-root-{}", Uuid::new_v4()));
        let static_dir = root_parent.join("dist");
        std::fs::create_dir_all(static_dir.join("assets/fonts")).unwrap();
        std::fs::write(root_parent.join("secret.txt"), "TOP_SECRET").unwrap();
        std::fs::write(static_dir.join("index.html"), "<html>GPUI WASM</html>").unwrap();
        std::fs::write(static_dir.join("app_bg.wasm"), b"RAW_WASM_BYTES").unwrap();
        std::fs::write(static_dir.join("app_bg.wasm.br"), b"BR_WASM_BYTES").unwrap();
        std::fs::write(static_dir.join("app_bg.wasm.gz"), b"GZ_WASM_BYTES").unwrap();
        std::fs::write(
            static_dir.join("assets/fonts/NotoSans.ttf"),
            b"TTF_FONT_DATA",
        )
        .unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(
            root_parent.join("secret.txt"),
            static_dir.join("escape_link"),
        )
        .unwrap();

        let (state, home_dir) = test_web_state(Some(static_dir.clone()));

        // 1. Brotli negotiation on `.wasm` preserves `application/wasm` MIME + `Vary: Accept-Encoding`
        let mut h_br = HeaderMap::new();
        h_br.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, deflate, br"),
        );
        let resp = web_static_fallback(
            State(state.clone()),
            h_br,
            "/app_bg.wasm".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/wasm"
        );
        assert_eq!(resp.headers().get(header::CONTENT_ENCODING).unwrap(), "br");
        assert_eq!(
            resp.headers().get(header::VARY).unwrap(),
            "Accept-Encoding"
        );
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"BR_WASM_BYTES");

        // 2. Gzip negotiation returns `.gz` when `br` is absent
        let mut h_gz = HeaderMap::new();
        h_gz.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let resp = web_static_fallback(
            State(state.clone()),
            h_gz,
            "/app_bg.wasm".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/wasm"
        );
        assert_eq!(
            resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"GZ_WASM_BYTES");

        // 3. No Accept-Encoding returns raw `.wasm` without Content-Encoding
        let resp = web_static_fallback(
            State(state.clone()),
            HeaderMap::new(),
            "/app_bg.wasm".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(
            resp.headers().get(header::VARY).unwrap(),
            "Accept-Encoding"
        );
        let body = to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"RAW_WASM_BYTES");

        // 4. `.ttf` font served with `font/ttf` and immutable cache under `/assets/`
        let resp = web_static_fallback(
            State(state.clone()),
            HeaderMap::new(),
            "/assets/fonts/NotoSans.ttf".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(header::CONTENT_TYPE).unwrap(), "font/ttf");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );

        // 5. Missing static assets (`.wasm`, `.js`, `.ttf`, `.json`, `.map`) MUST return 404, NOT HTML
        for missing in [
            "/missing.wasm",
            "/pkg/app.js",
            "/fonts/missing.ttf",
            "/missing.otf",
            "/manifest.json",
            "/app.js.map",
            "/favicon.ico",
        ] {
            let resp = web_static_fallback(
                State(state.clone()),
                HeaderMap::new(),
                missing.parse::<Uri>().unwrap(),
            )
            .await;
            assert_eq!(
                resp.status(),
                StatusCode::NOT_FOUND,
                "{missing} must return 404 instead of SPA fallback"
            );
        }

        // 6. SPA frontend route falls back to `index.html` with CSP including `'wasm-unsafe-eval'`
        let resp = web_static_fallback(
            State(state.clone()),
            HeaderMap::new(),
            "/workbench/connections/42".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let csp = resp
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("'wasm-unsafe-eval'"), "CSP={csp}");
        let html = to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&html[..], b"<html>GPUI WASM</html>");

        // 7. Path traversal & symlink escapes return 404 and never leak parent files
        for evil in [
            "/../secret.txt",
            "/%2e%2e/secret.txt",
            "/assets/../../secret.txt",
            "/assets/..%2f..%2fsecret.txt",
        ] {
            let resp = web_static_fallback(
                State(state.clone()),
                HeaderMap::new(),
                evil.parse::<Uri>().unwrap(),
            )
            .await;
            assert_eq!(
                resp.status(),
                StatusCode::NOT_FOUND,
                "traversal path {evil} must return 404"
            );
        }

        #[cfg(unix)]
        {
            let resp = web_static_fallback(
                State(state.clone()),
                HeaderMap::new(),
                "/escape_link".parse::<Uri>().unwrap(),
            )
            .await;
            assert_eq!(
                resp.status(),
                StatusCode::NOT_FOUND,
                "symlink escape /escape_link must return 404"
            );
        }

        // 8. Without `static_dir`, embedded zero-build `web_ui/index.html` fallback remains intact
        let mut embedded_state = state.clone();
        embedded_state.static_dir = None;
        let resp = web_static_fallback(
            State(embedded_state),
            HeaderMap::new(),
            "/".parse::<Uri>().unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            resp.headers()
                .get("content-security-policy")
                .unwrap()
                .to_str()
                .unwrap()
                .contains("'wasm-unsafe-eval'")
        );
        let embedded_html = to_bytes(resp.into_body(), 512 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&embedded_html).contains("ZQL Web"));

        let _ = std::fs::remove_dir_all(&root_parent);
        let _ = std::fs::remove_dir_all(&home_dir);
    }
}
