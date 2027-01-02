use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;
use zql_core::{AuditLogEntry, ErrorCode, ZqlError, ZqlResult};
use zql_store::{NewAuditEvent, Store};

use crate::auth::{ApiError, AuthMode, ServerMode, ServerState};
use crate::i18n::ZQL_LANG_HEADER;
use crate::i18n::auth::{
    AuthMsg, format_cors_invalid_header_value, format_cors_invalid_origin,
    format_cors_origin_components_only,
};

pub const REQUEST_ID_HEADER: &str = "x-request-id";
pub const TRUSTED_PROXIES_ENV: &str = "ZQL_TRUSTED_PROXIES";
pub const CORS_ALLOWED_ORIGINS_ENV: &str = "ZQL_CORS_ALLOWED_ORIGINS";
pub const COOKIE_SECURE_ENV: &str = "ZQL_COOKIE_SECURE";

pub const DEFAULT_LOGIN_WINDOW_SECS: u64 = 300;
pub const DEFAULT_LOGIN_MAX_PER_IP: usize = 15;
pub const DEFAULT_LOGIN_MAX_PER_USER: usize = 5;
pub const DEFAULT_LOGIN_MAX_BUCKETS: usize = 10_000;

/// Per-HTTP-request audit context populated by `audit_context_middleware` and stored in task-local
/// storage so all audit log writes during the request populate `remote_address`, `forwarded_for`,
/// `user_agent`, and `request_id`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestAuditContext {
    pub remote_address: Option<String>,
    pub forwarded_for: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: String,
}

tokio::task_local! {
    static CURRENT_AUDIT_CONTEXT: RequestAuditContext;
}

/// Read the active HTTP request's audit context if running inside `audit_context_middleware`.
pub fn current_audit_context() -> Option<RequestAuditContext> {
    CURRENT_AUDIT_CONTEXT.try_with(Clone::clone).ok()
}

/// Run an async future with an explicit `RequestAuditContext` bound to the current task.
pub async fn scope_audit_context<F: std::future::Future>(
    ctx: RequestAuditContext,
    fut: F,
) -> F::Output {
    CURRENT_AUDIT_CONTEXT.scope(ctx, fut).await
}

/// Fill missing HTTP audit metadata columns on `event` from the current request task-local context.
pub fn with_request_audit(mut event: NewAuditEvent) -> NewAuditEvent {
    if let Some(ctx) = current_audit_context() {
        if event.remote_address.is_none() {
            event.remote_address = ctx.remote_address;
        }
        if event.forwarded_for.is_none() {
            event.forwarded_for = ctx.forwarded_for;
        }
        if event.user_agent.is_none() {
            event.user_agent = ctx.user_agent;
        }
        if event.request_id.is_none() && !ctx.request_id.is_empty() {
            event.request_id = Some(ctx.request_id);
        }
    }
    event
}

/// Append an audit event while automatically attaching the active HTTP request audit context.
pub fn append_audit_with_context(store: &Store, event: NewAuditEvent) -> ZqlResult<AuditLogEntry> {
    let enriched = with_request_audit(event);
    store.append_audit_log(&enriched)
}

// ---------------------------------------------------------------------------
// Trusted Proxies & Client IP Resolution
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum IpRule {
    V4 { net: u32, mask: u32 },
    V6 { net: u128, mask: u128 },
}

impl IpRule {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
            let ip: IpAddr = ip_part.trim().parse().ok()?;
            let prefix: u32 = prefix_part.trim().parse().ok()?;
            match ip {
                IpAddr::V4(v4) if prefix <= 32 => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        !0u32 << (32 - prefix)
                    };
                    let net = u32::from(v4) & mask;
                    Some(Self::V4 { net, mask })
                }
                IpAddr::V6(v6) if prefix <= 128 => {
                    let mask = if prefix == 0 {
                        0
                    } else {
                        !0u128 << (128 - prefix)
                    };
                    let net = u128::from(v6) & mask;
                    Some(Self::V6 { net, mask })
                }
                _ => None,
            }
        } else {
            let ip: IpAddr = trimmed.parse().ok()?;
            match ip {
                IpAddr::V4(v4) => Some(Self::V4 {
                    net: u32::from(v4),
                    mask: !0u32,
                }),
                IpAddr::V6(v6) => Some(Self::V6 {
                    net: u128::from(v6),
                    mask: !0u128,
                }),
            }
        }
    }

    fn matches(&self, ip: IpAddr) -> bool {
        match (self, ip) {
            (Self::V4 { net, mask }, IpAddr::V4(v4)) => (u32::from(v4) & *mask) == *net,
            (Self::V6 { net, mask }, IpAddr::V6(v6)) => (u128::from(v6) & *mask) == *net,
            (Self::V4 { net, mask }, IpAddr::V6(v6)) => v6
                .to_ipv4_mapped()
                .is_some_and(|v4| (u32::from(v4) & *mask) == *net),
            (Self::V6 { net, mask }, IpAddr::V4(v4)) => {
                let mapped = v4.to_ipv6_mapped();
                (u128::from(mapped) & *mask) == *net
            }
        }
    }
}

/// Configured set of trusted reverse proxy IPs / CIDRs (`ZQL_TRUSTED_PROXIES`).
#[derive(Clone, Debug, Default)]
pub struct TrustedProxies {
    rules: Vec<IpRule>,
}

impl TrustedProxies {
    pub fn from_spec(spec: &str) -> Self {
        let rules = spec
            .split([',', ';', ' '])
            .filter_map(IpRule::parse)
            .collect();
        Self { rules }
    }

    pub fn from_env() -> Self {
        std::env::var(TRUSTED_PROXIES_ENV)
            .map(|v| Self::from_spec(&v))
            .unwrap_or_default()
    }

    pub fn is_trusted(&self, ip: IpAddr) -> bool {
        self.rules.iter().any(|r| r.matches(ip))
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Resolve `(remote_address, forwarded_for)` given the direct TCP peer IP and optional
    /// `X-Forwarded-For` header. `X-Forwarded-For` is ONLY honored when `peer_ip` matches
    /// a configured trusted proxy.
    pub fn resolve_client(
        &self,
        peer_ip: Option<IpAddr>,
        xff_header: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let normalized_peer = peer_ip.map(normalize_ip);
        let Some(peer) = normalized_peer else {
            return (None, None);
        };
        if !self.is_trusted(peer) {
            return (Some(peer.to_string()), None);
        }
        let Some(raw_xff) = xff_header.and_then(|s| sanitize_header_value(s, 512)) else {
            return (Some(peer.to_string()), None);
        };

        // Walk right-to-left from our trusted proxy hop; stop immediately and fall back to
        // `peer_ip` if any segment encountered along the trusted chain is malformed/unparseable
        // (never skip invalid segments with `.filter_map`, which would allow left-side spoofing).
        let mut effective = peer;
        for part in raw_xff.split(',').rev() {
            let candidate = part.trim();
            let parsed = candidate
                .parse::<IpAddr>()
                .ok()
                .or_else(|| candidate.parse::<SocketAddr>().ok().map(|sa| sa.ip()))
                .map(normalize_ip);
            let Some(ip) = parsed else {
                effective = peer;
                break;
            };
            effective = ip;
            if !self.is_trusted(ip) {
                break;
            }
        }

        (Some(effective.to_string()), Some(raw_xff))
    }
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else if v6 == Ipv6Addr::LOCALHOST {
                IpAddr::V6(Ipv6Addr::LOCALHOST)
            } else {
                IpAddr::V6(v6)
            }
        }
        IpAddr::V4(Ipv4Addr::UNSPECIFIED) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        other => other,
    }
}

fn sanitize_header_value(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn resolve_request_id(headers: &axum::http::HeaderMap) -> String {
    headers
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| sanitize_header_value(s, 128))
        .filter(|s| s.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

/// Axum middleware that generates/propagates `X-Request-ID`, resolves client IP under
/// `ZQL_TRUSTED_PROXIES`, extracts `User-Agent`, and binds `RequestAuditContext` to the request.
pub async fn audit_context_middleware(
    State(state): State<ServerState>,
    mut req: Request,
    next: Next,
) -> Response {
    let request_id = resolve_request_id(req.headers());
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    let xff_raw = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok());
    let (remote_address, forwarded_for) = state.trusted_proxies.resolve_client(peer_ip, xff_raw);
    let user_agent = req
        .headers()
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| sanitize_header_value(s, 512));

    let audit_ctx = RequestAuditContext {
        remote_address,
        forwarded_for,
        user_agent,
        request_id: request_id.clone(),
    };

    req.extensions_mut().insert(audit_ctx.clone());
    let mut response = scope_audit_context(audit_ctx, next.run(req)).await;

    if let Ok(hv) = HeaderValue::from_str(&request_id) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(REQUEST_ID_HEADER), hv);
    }
    response
}

/// Configuration for server-side `Host` (DNS Rebinding) and `Origin`/`Sec-Fetch-Site`
/// (cross-site simple-POST CSRF) guards.
#[derive(Clone, Debug)]
pub struct HostOriginGuardConfig {
    pub mode: ServerMode,
    pub loopback_only: bool,
    pub allowed_origins: Arc<Vec<String>>,
    pub trusted_proxies: Arc<TrustedProxies>,
}

/// Normalize a list of validated CORS origin strings into lowercase without trailing slashes.
pub fn normalize_allowed_origins(allowed_origins: &[String]) -> Vec<String> {
    allowed_origins
        .iter()
        .map(|s| s.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Check whether a raw `Host` header value refers strictly to a loopback host
/// (`127.0.0.1[:port]`, `localhost[:port]`, or `[::1][:port]`).
pub fn is_allowed_loopback_host(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b"@/\\?#".contains(&b))
    {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after_bracket)) = rest.split_once(']') else {
            return false;
        };
        if !after_bracket.is_empty() {
            let Some(port_str) = after_bracket.strip_prefix(':') else {
                return false;
            };
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return false;
            }
        }
        return addr
            .parse::<Ipv6Addr>()
            .ok()
            .is_some_and(|ip| ip.is_loopback());
    }
    let host = match trimmed.split_once(':') {
        Some((h, port_str)) => {
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return false;
            }
            h
        }
        None => trimmed,
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1"
}

fn parse_host_and_port(raw: &str) -> Option<(String, Option<u16>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b"@/\\?#".contains(&b))
    {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr, after_bracket) = rest.split_once(']')?;
        let port = if after_bracket.is_empty() {
            None
        } else {
            let port_str = after_bracket.strip_prefix(':')?;
            Some(port_str.parse::<u16>().ok()?)
        };
        return Some((format!("[{}]", addr.to_ascii_lowercase()), port));
    }
    match trimmed.split_once(':') {
        Some((h, p)) => Some((h.to_ascii_lowercase(), Some(p.parse::<u16>().ok()?))),
        None => Some((trimmed.to_ascii_lowercase(), None)),
    }
}

fn origin_matches_host(origin: &str, host_header: &str) -> bool {
    let Ok(uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    let Some(scheme) = uri.scheme_str() else {
        return false;
    };
    if !matches!(scheme, "http" | "https") || uri.path() != "/" || uri.query().is_some() {
        return false;
    }
    let Some(origin_host_raw) = uri.host() else {
        return false;
    };
    let origin_host = origin_host_raw.to_ascii_lowercase();
    let origin_port = uri
        .port_u16()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });

    let Some((req_host, req_port_opt)) = parse_host_and_port(host_header) else {
        return false;
    };
    let req_port = req_port_opt.unwrap_or(if scheme == "https" { 443 } else { 80 });
    origin_host == req_host && origin_port == req_port
}

/// Axum middleware enforcing:
/// 1. Loopback-only `Host` validation (DNS Rebinding protection) in desktop / loopback mode;
/// 2. Server-side `Origin` & `Sec-Fetch-Site` enforcement on non-safe `/api/*` requests to
///    block cross-site simple `POST` / `PUT` / `PATCH` / `DELETE` attacks (even without CORS
///    preflight), while preserving CLI/curl/MCP requests without `Origin` and whitelisted frontends.
pub async fn host_and_origin_guard_middleware(
    State(cfg): State<HostOriginGuardConfig>,
    req: Request,
    next: Next,
) -> Response {
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| normalize_ip(ci.0.ip()));

    // Extract single Host header (reject multiple or non-UTF8 Host headers in loopback mode).
    let mut host_values = req.headers().get_all(axum::http::header::HOST).iter();
    let host_header = match (host_values.next(), host_values.next()) {
        (Some(_), Some(_)) => {
            return ApiError(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                AuthMsg::HostNotAllowedLoopback.text(),
            ))
            .into_response();
        }
        (Some(val), None) => match val.to_str() {
            Ok(s) => Some(s.trim().to_string()),
            Err(_) => {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::HostNotAllowedLoopback.text(),
                ))
                .into_response();
            }
        },
        (None, _) => req.uri().authority().map(|a| a.as_str().trim().to_string()),
    };

    // 1. Loopback Host validation (DNS Rebinding defense)
    let bypass_for_trusted_proxy =
        cfg.mode == ServerMode::Web && peer_ip.is_some_and(|ip| cfg.trusted_proxies.is_trusted(ip));
    if cfg.loopback_only && !bypass_for_trusted_proxy {
        if let Some(ref host) = host_header {
            if !is_allowed_loopback_host(host) {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::HostNotAllowedLoopback.text(),
                ))
                .into_response();
            }
        } else if peer_ip.is_some() {
            // Direct TCP connection with missing Host header in loopback mode is rejected;
            // in-process Axum `oneshot` tests without ConnectInfo and without Host remain compatible.
            return ApiError(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                AuthMsg::HostNotAllowedLoopback.text(),
            ))
            .into_response();
        }
    }

    // 2. Server-side Origin / Sec-Fetch-Site enforcement for non-safe `/api/*` requests
    let path = req.uri().path();
    let is_api_path = path == "/api" || path.starts_with("/api/");
    let is_unsafe_method = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if is_api_path && is_unsafe_method {
        let mut sfs_values = req.headers().get_all("sec-fetch-site").iter();
        let sec_fetch_site = match (sfs_values.next(), sfs_values.next()) {
            (Some(first), None) => match first.to_str() {
                Ok(v) => Some(v.trim().to_ascii_lowercase()),
                Err(_) => {
                    return ApiError(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        AuthMsg::CrossOriginRequestForbidden.text(),
                    ))
                    .into_response();
                }
            },
            (None, _) => None,
            (Some(_), Some(_)) => {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CrossOriginRequestForbidden.text(),
                ))
                .into_response();
            }
        };
        let is_cross_site_fetch = sec_fetch_site.as_deref() == Some("cross-site");
        let sec_fetch_allows_same_origin =
            matches!(sec_fetch_site.as_deref(), None | Some("same-origin"));

        let mut origin_values = req.headers().get_all(axum::http::header::ORIGIN).iter();
        let origin_hv = match (origin_values.next(), origin_values.next()) {
            (Some(first), None) => Some(first),
            (None, _) => None,
            (Some(_), Some(_)) => {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CrossOriginRequestForbidden.text(),
                ))
                .into_response();
            }
        };

        if let Some(origin_hv) = origin_hv {
            let Ok(origin_raw) = origin_hv.to_str() else {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CrossOriginRequestForbidden.text(),
                ))
                .into_response();
            };
            let normalized_origin = origin_raw.trim().trim_end_matches('/').to_ascii_lowercase();
            if normalized_origin.is_empty() || normalized_origin == "null" {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CrossOriginRequestForbidden.text(),
                ))
                .into_response();
            }
            let in_allowlist = cfg
                .allowed_origins
                .iter()
                .any(|allowed| allowed == &normalized_origin);
            let same_origin = sec_fetch_allows_same_origin
                && host_header
                    .as_deref()
                    .is_some_and(|h| origin_matches_host(&normalized_origin, h));

            if !in_allowlist && !same_origin {
                return ApiError(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CrossOriginRequestForbidden.text(),
                ))
                .into_response();
            }
        } else if is_cross_site_fetch {
            // Browser explicitly signaled a cross-site request without an allowlisted Origin.
            return ApiError(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                AuthMsg::CrossOriginRequestForbidden.text(),
            ))
            .into_response();
        }
    }

    next.run(req).await
}

// ---------------------------------------------------------------------------
// CORS Configuration & Validation
// ---------------------------------------------------------------------------

/// Parse `ZQL_CORS_ALLOWED_ORIGINS` (comma-separated origins).
pub fn cors_origins_from_env() -> Vec<String> {
    std::env::var(CORS_ALLOWED_ORIGINS_ENV)
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Parse `ZQL_COOKIE_SECURE` (`true` / `1`).
pub fn cookie_secure_from_env() -> bool {
    std::env::var(COOKIE_SECURE_ENV)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// Validate and build `tower_http::cors::CorsLayer`.
/// Rejects wildcard `*` in `ServerMode::Web` or `AuthMode::Local` (credentials + `*` is forbidden).
pub fn build_cors_layer(
    mode: ServerMode,
    auth_mode: AuthMode,
    allowed_origins: &[String],
) -> ZqlResult<CorsLayer> {
    let strict_credentials = mode == ServerMode::Web || auth_mode == AuthMode::Local;
    let mut parsed_origins: Vec<HeaderValue> = Vec::new();

    for raw in allowed_origins {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "*" || trimmed.contains('*') {
            if strict_credentials {
                return Err(ZqlError::bad_request(
                    AuthMsg::CorsWildcardForbiddenStrict.text(),
                ));
            }
            return Err(ZqlError::bad_request(AuthMsg::CorsWildcardForbidden.text()));
        }
        let uri: axum::http::Uri = trimmed
            .parse()
            .map_err(|_| ZqlError::bad_request(format_cors_invalid_origin(trimmed)))?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.host().is_none()
            || uri.path() != "/"
            || uri.query().is_some()
        {
            return Err(ZqlError::bad_request(format_cors_origin_components_only(
                trimmed,
            )));
        }
        let normalized = trimmed.trim_end_matches('/').to_string();
        let hv = HeaderValue::from_str(&normalized)
            .map_err(|_| ZqlError::bad_request(format_cors_invalid_header_value(&normalized)))?;
        parsed_origins.push(hv);
    }

    let methods = [
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::OPTIONS,
    ];
    let allow_headers = [
        AUTHORIZATION,
        CONTENT_TYPE,
        ACCEPT,
        ACCEPT_LANGUAGE,
        HeaderName::from_static(ZQL_LANG_HEADER),
        HeaderName::from_static("x-csrf-token"),
        HeaderName::from_static(REQUEST_ID_HEADER),
        HeaderName::from_static("x-production-confirmation"),
        HeaderName::from_static("x-source-production-confirmation"),
        HeaderName::from_static("x-file-name"),
        HeaderName::from_static("x-expected-sha256"),
        HeaderName::from_static("mcp-session-id"),
        HeaderName::from_static("x-user"),
    ];
    let expose_headers = [
        HeaderName::from_static(REQUEST_ID_HEADER),
        HeaderName::from_static("x-audit-export-rows"),
        HeaderName::from_static("x-audit-export-capped"),
        HeaderName::from_static("x-export-row-count"),
        HeaderName::from_static("x-export-truncated"),
        HeaderName::from_static("x-export-row-limit"),
        HeaderName::from_static("mcp-session-id"),
        HeaderName::from_static("content-disposition"),
        HeaderName::from_static("retry-after"),
    ];

    let layer = CorsLayer::new()
        .allow_methods(methods)
        .allow_headers(allow_headers)
        .expose_headers(expose_headers);

    if parsed_origins.is_empty() {
        // Same-origin only: do not emit Access-Control-Allow-Origin for cross-origin requests.
        Ok(layer)
    } else {
        Ok(layer
            .allow_origin(AllowOrigin::list(parsed_origins))
            .allow_credentials(true))
    }
}

// ---------------------------------------------------------------------------
// Dual-Dimension Login Rate Limiter (IP + Username, 5-minute sliding window)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RateBucketMap {
    entries: HashMap<String, VecDeque<Instant>>,
    access_order: VecDeque<String>,
}

impl RateBucketMap {
    fn prune_key(&mut self, key: &str, now: Instant, window: Duration) -> Option<Instant> {
        let q = self.entries.get_mut(key)?;
        while let Some(&front) = q.front() {
            if now.saturating_duration_since(front) >= window {
                q.pop_front();
            } else {
                break;
            }
        }
        if q.is_empty() {
            self.entries.remove(key);
            None
        } else {
            q.front().copied()
        }
    }

    fn count_and_oldest(
        &mut self,
        key: &str,
        now: Instant,
        window: Duration,
    ) -> (usize, Option<Instant>) {
        let oldest = self.prune_key(key, now, window);
        let count = self.entries.get(key).map_or(0, VecDeque::len);
        (count, oldest)
    }

    fn record(&mut self, key: String, now: Instant, window: Duration, max_buckets: usize) {
        self.prune_key(&key, now, window);
        if !self.entries.contains_key(&key) {
            self.evict_if_needed(now, window, max_buckets);
            self.access_order.push_back(key.clone());
        }
        self.entries.entry(key).or_default().push_back(now);
    }

    fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }

    fn evict_if_needed(&mut self, now: Instant, window: Duration, max_buckets: usize) {
        if self.entries.len() < max_buckets {
            return;
        }
        // First sweep expired buckets.
        self.entries.retain(|_, q| {
            while let Some(&front) = q.front() {
                if now.saturating_duration_since(front) >= window {
                    q.pop_front();
                } else {
                    break;
                }
            }
            !q.is_empty()
        });
        // If still at/over capacity, evict oldest entries in FIFO/LRU order.
        while self.entries.len() >= max_buckets {
            if let Some(oldest_key) = self.access_order.pop_front() {
                self.entries.remove(&oldest_key);
            } else {
                if let Some(any_key) = self.entries.keys().next().cloned() {
                    self.entries.remove(&any_key);
                } else {
                    break;
                }
            }
        }
        // Keep access_order bounded so it doesn't grow unboundedly on churn.
        if self.access_order.len() > max_buckets.saturating_mul(2) {
            let live = &self.entries;
            self.access_order.retain(|k| live.contains_key(k));
        }
    }
}

struct LoginRateState {
    by_ip: RateBucketMap,
    by_user: RateBucketMap,
}

/// Dual-dimension (`remote_address` + `username`) sliding-window brute-force limiter.
pub struct LoginRateLimiter {
    window: Duration,
    max_per_ip: usize,
    max_per_user: usize,
    max_buckets: usize,
    state: Mutex<LoginRateState>,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new(
            Duration::from_secs(DEFAULT_LOGIN_WINDOW_SECS),
            DEFAULT_LOGIN_MAX_PER_IP,
            DEFAULT_LOGIN_MAX_PER_USER,
            DEFAULT_LOGIN_MAX_BUCKETS,
        )
    }
}

impl LoginRateLimiter {
    pub fn new(
        window: Duration,
        max_per_ip: usize,
        max_per_user: usize,
        max_buckets: usize,
    ) -> Self {
        Self {
            window,
            max_per_ip: max_per_ip.max(1),
            max_per_user: max_per_user.max(1),
            max_buckets: max_buckets.max(1),
            state: Mutex::new(LoginRateState {
                by_ip: RateBucketMap::default(),
                by_user: RateBucketMap::default(),
            }),
        }
    }

    /// Check whether a login attempt for `(ip, username)` is allowed.
    /// Returns `Err(retry_after_secs)` if either dimension exceeded its window cap.
    pub fn check(&self, ip: &str, username: &str) -> Result<(), u64> {
        self.check_at(ip, username, Instant::now())
    }

    pub fn check_at(&self, ip: &str, username: &str, now: Instant) -> Result<(), u64> {
        let ip_key = normalize_rate_key(ip, "unknown");
        let user_key = normalize_rate_key(username, "unknown");
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (ip_count, ip_oldest) = guard.by_ip.count_and_oldest(&ip_key, now, self.window);
        let (user_count, user_oldest) = guard.by_user.count_and_oldest(&user_key, now, self.window);

        let mut retry_after: Option<u64> = None;
        if ip_count >= self.max_per_ip {
            let secs = ip_oldest
                .map(|t| {
                    self.window
                        .saturating_sub(now.saturating_duration_since(t))
                        .as_secs()
                        .max(1)
                })
                .unwrap_or_else(|| self.window.as_secs().max(1));
            retry_after = Some(retry_after.map_or(secs, |prev| prev.max(secs)));
        }
        if user_count >= self.max_per_user {
            let secs = user_oldest
                .map(|t| {
                    self.window
                        .saturating_sub(now.saturating_duration_since(t))
                        .as_secs()
                        .max(1)
                })
                .unwrap_or_else(|| self.window.as_secs().max(1));
            retry_after = Some(retry_after.map_or(secs, |prev| prev.max(secs)));
        }

        if let Some(secs) = retry_after {
            Err(secs)
        } else {
            Ok(())
        }
    }

    pub fn record_failure(&self, ip: &str, username: &str) {
        self.record_failure_at(ip, username, Instant::now());
    }

    pub fn record_failure_at(&self, ip: &str, username: &str, now: Instant) {
        let ip_key = normalize_rate_key(ip, "unknown");
        let user_key = normalize_rate_key(username, "unknown");
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .by_ip
            .record(ip_key, now, self.window, self.max_buckets);
        guard
            .by_user
            .record(user_key, now, self.window, self.max_buckets);
    }

    pub fn record_success(&self, _ip: &str, username: &str) {
        let user_key = normalize_rate_key(username, "unknown");
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.by_user.remove(&user_key);
    }
}

fn normalize_rate_key(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(128).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_proxies_honors_xff_only_for_trusted_peers() {
        let proxies = TrustedProxies::from_spec("127.0.0.1, 10.0.0.0/8, ::1");
        let trusted_peer: IpAddr = "10.1.2.3".parse().unwrap();
        let untrusted_peer: IpAddr = "203.0.113.5".parse().unwrap();

        let (remote, xff) =
            proxies.resolve_client(Some(trusted_peer), Some("198.51.100.7, 10.0.0.2"));
        assert_eq!(remote.as_deref(), Some("198.51.100.7"));
        assert_eq!(xff.as_deref(), Some("198.51.100.7, 10.0.0.2"));

        let (remote2, xff2) = proxies.resolve_client(Some(untrusted_peer), Some("1.2.3.4"));
        assert_eq!(remote2.as_deref(), Some("203.0.113.5"));
        assert_eq!(xff2, None);

        // R-18: port stripping works AND encountering an invalid token right-to-left immediately
        // stops traversal and falls back to peer_ip instead of skipping malformed tokens.
        let (remote_port, _) =
            proxies.resolve_client(Some(trusted_peer), Some("198.51.100.9:54321, [::1]:8080"));
        assert_eq!(remote_port.as_deref(), Some("198.51.100.9"));

        let (remote_invalid, _) =
            proxies.resolve_client(Some(trusted_peer), Some("198.51.100.7, unknown, 10.0.0.2"));
        assert_eq!(remote_invalid.as_deref(), Some("10.1.2.3"));
    }

    #[test]
    fn loopback_host_and_origin_match_helpers_reject_spoofing() {
        assert!(is_allowed_loopback_host("127.0.0.1"));
        assert!(is_allowed_loopback_host("127.0.0.1:15173"));
        assert!(is_allowed_loopback_host("localhost"));
        assert!(is_allowed_loopback_host("LOCALHOST:8080"));
        assert!(is_allowed_loopback_host("[::1]"));
        assert!(is_allowed_loopback_host("[::1]:15173"));

        assert!(!is_allowed_loopback_host("rebind.attacker.example:15173"));
        assert!(!is_allowed_loopback_host(
            "localhost.attacker.example:15173"
        ));
        assert!(!is_allowed_loopback_host("127.0.0.1.attacker.example"));
        assert!(!is_allowed_loopback_host("user@127.0.0.1:15173"));
        assert!(!is_allowed_loopback_host("127.0.0.1:notaport"));
        assert!(!is_allowed_loopback_host("0.0.0.0:15173"));

        assert!(origin_matches_host(
            "http://127.0.0.1:15173",
            "127.0.0.1:15173"
        ));
        assert!(origin_matches_host(
            "http://localhost:8080",
            "LOCALHOST:8080"
        ));
        assert!(origin_matches_host("http://[::1]:8080", "[::1]:8080"));
        assert!(!origin_matches_host(
            "http://127.0.0.1:3000",
            "127.0.0.1:15173"
        ));
        assert!(!origin_matches_host(
            "https://evil.example",
            "127.0.0.1:15173"
        ));
    }

    #[test]
    fn cors_rejects_wildcard_in_web_or_local_mode() {
        assert!(build_cors_layer(ServerMode::Web, AuthMode::Local, &["*".into()]).is_err());
        assert!(
            build_cors_layer(
                ServerMode::Web,
                AuthMode::Local,
                &["https://*.example.com".into()]
            )
            .is_err()
        );
        assert!(
            build_cors_layer(
                ServerMode::Web,
                AuthMode::Local,
                &["https://console.example.com".into()]
            )
            .is_ok()
        );
    }

    #[test]
    fn login_rate_limiter_enforces_ip_and_username_dimensions_and_caps_memory() {
        let limiter = LoginRateLimiter::new(Duration::from_secs(300), 4, 2, 3);
        let t0 = Instant::now();

        assert!(limiter.check_at("10.0.0.1", "alice", t0).is_ok());
        limiter.record_failure_at("10.0.0.1", "alice", t0);
        limiter.record_failure_at("10.0.0.1", "alice", t0);
        assert!(limiter.check_at("10.0.0.1", "alice", t0).is_err());
        // Different IP still blocked for alice (username dimension)
        assert!(limiter.check_at("10.0.0.2", "alice", t0).is_err());
        // Different user from same IP still allowed until IP cap (4)
        assert!(limiter.check_at("10.0.0.1", "bob", t0).is_ok());
        limiter.record_failure_at("10.0.0.1", "bob", t0);
        limiter.record_failure_at("10.0.0.1", "charlie", t0);
        // Now IP 10.0.0.1 has 4 failures -> even new user blocked
        assert!(limiter.check_at("10.0.0.1", "dave", t0).is_err());

        // Window expiry resets
        let t1 = t0 + Duration::from_secs(301);
        assert!(limiter.check_at("10.0.0.1", "alice", t1).is_ok());
    }
}
