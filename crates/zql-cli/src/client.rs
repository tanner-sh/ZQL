use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use reqwest::{Client, Method, Response, StatusCode, Url, redirect};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::config::profiles::expand_header_value;
use crate::errors::{CliError, CliResult, ExitCode};
use crate::types::{InstanceSource, ResolvedInstance, SystemInfoDto};

pub const EXPECTED_API_VERSION: u32 = 1;
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Install the pure-Rust `ring` crypto provider for `rustls` idempotently.
#[allow(deprecated)]
pub fn ensure_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub method: Method,
    pub headers: BTreeMap<String, String>,
    pub json_body: Option<Value>,
    pub raw_body: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
    pub include_auth: bool,
    pub production_confirmation: Option<String>,
}

impl RequestOptions {
    pub fn get() -> Self {
        Self {
            method: Method::GET,
            include_auth: true,
            ..Default::default()
        }
    }

    pub fn post() -> Self {
        Self {
            method: Method::POST,
            include_auth: true,
            ..Default::default()
        }
    }
}

pub struct RawHttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Clone)]
pub struct ApiClient {
    pub instance: ResolvedInstance,
    pub timeout: Duration,
    pub quiet: bool,
    env: HashMap<String, String>,
    http: Client,
    system_info: Arc<RwLock<Option<SystemInfoDto>>>,
    warnings_emitted: Arc<RwLock<(bool, bool)>>,
}

impl ApiClient {
    pub fn new(
        instance: ResolvedInstance,
        timeout: Duration,
        quiet: bool,
        env: HashMap<String, String>,
    ) -> CliResult<Self> {
        ensure_rustls_provider();

        let base_url = Url::parse(&instance.url).map_err(|_| {
            CliError::usage(
                "INVALID_SERVER_URL",
                format!("Invalid server URL: '{}'.", instance.url),
            )
        })?;
        let expected_origin = base_url.origin();
        let expected_scheme = base_url.scheme().to_string();

        let redirect_policy = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 3 {
                return attempt.error("too many redirects");
            }
            if attempt.url().origin() != expected_origin || attempt.url().scheme() != expected_scheme
            {
                return attempt.error("cross-origin redirect rejected");
            }
            attempt.follow()
        });

        let mut builder = Client::builder()
            .timeout(timeout)
            .redirect(redirect_policy);

        if let Some(ca_path) = instance.ca_file.as_deref() {
            let pem = fs::read(ca_path).map_err(|err| {
                CliError::usage(
                    "TLS_CA_READ_FAILED",
                    format!("Failed to read CA file '{ca_path}': {err}"),
                )
            })?;
            let certs = reqwest::Certificate::from_pem_bundle(&pem).map_err(|err| {
                CliError::usage(
                    "TLS_CA_INVALID",
                    format!("Invalid PEM CA certificate '{ca_path}': {err}"),
                )
            })?;
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }

        match (instance.cert_file.as_deref(), instance.key_file.as_deref()) {
            (Some(cert_path), Some(key_path)) => {
                let mut combined = fs::read(cert_path).map_err(|err| {
                    CliError::usage(
                        "TLS_CERT_READ_FAILED",
                        format!("Failed to read client cert '{cert_path}': {err}"),
                    )
                })?;
                if !combined.ends_with(b"\n") {
                    combined.push(b'\n');
                }
                let key_bytes = fs::read(key_path).map_err(|err| {
                    CliError::usage(
                        "TLS_KEY_READ_FAILED",
                        format!("Failed to read client key '{key_path}': {err}"),
                    )
                })?;
                combined.extend_from_slice(&key_bytes);

                let identity = reqwest::Identity::from_pem(&combined).map_err(|err| {
                    CliError::usage(
                        "TLS_IDENTITY_INVALID",
                        format!("Invalid mTLS client certificate/key: {err}"),
                    )
                })?;
                builder = builder.identity(identity);
            }
            (Some(cert_path), None) => {
                let pem = fs::read(cert_path).map_err(|err| {
                    CliError::usage(
                        "TLS_CERT_READ_FAILED",
                        format!("Failed to read client cert '{cert_path}': {err}"),
                    )
                })?;
                let identity = reqwest::Identity::from_pem(&pem).map_err(|err| {
                    CliError::usage(
                        "TLS_IDENTITY_INVALID",
                        format!("Invalid mTLS client identity '{cert_path}': {err}"),
                    )
                })?;
                builder = builder.identity(identity);
            }
            (None, Some(_)) => {
                return Err(CliError::usage(
                    "TLS_CERT_REQUIRED",
                    "mTLS private key (--key) requires a matching client certificate (--cert).",
                ));
            }
            (None, None) => {}
        }

        let http = builder.build().map_err(|err| {
            CliError::execution(
                "HTTP_CLIENT_INIT_FAILED",
                format!("Failed to initialize HTTP client: {err}"),
            )
        })?;

        Ok(Self {
            instance,
            timeout,
            quiet,
            env,
            http,
            system_info: Arc::new(RwLock::new(None)),
            warnings_emitted: Arc::new(RwLock::new((false, false))),
        })
    }

    /// Probe `GET /api/system/info` without sending PAT to verify target identity and API version.
    pub async fn probe_system_info(&self, force: bool) -> CliResult<SystemInfoDto> {
        if !force
            && let Some(cached) = self.system_info.read().ok().and_then(|g| g.clone())
        {
            return Ok(cached);
        }

        let resp = self
            .send_raw(
                "/api/system/info",
                &RequestOptions {
                    method: Method::GET,
                    include_auth: false,
                    ..Default::default()
                },
            )
            .await?;

        if !resp.status.is_success() {
            return Err(map_error_response(resp.status, &resp.body));
        }

        let info: SystemInfoDto = serde_json::from_slice(&resp.body).map_err(|_| {
            CliError::unreachable(
                "INVALID_BACKEND",
                format!(
                    "Target {} is not a valid ZQL server.",
                    self.instance.url
                ),
            )
        })?;

        if info.product != "ZQL" {
            return Err(CliError::unreachable(
                "INVALID_BACKEND",
                format!(
                    "Target {} returned unexpected product '{}'.",
                    self.instance.url, info.product
                ),
            ));
        }

        if self.instance.source == InstanceSource::Desktop && info.mode != "desktop" {
            return Err(CliError::unreachable(
                "DESKTOP_NOT_RUNNING",
                format!(
                    "Endpoint {} is not ZQL Desktop (mode={}). Start ZQL Desktop first.",
                    self.instance.url, info.mode
                ),
            ));
        }

        if info.api_version != EXPECTED_API_VERSION {
            return Err(CliError::incompatible(
                "INCOMPATIBLE_API_VERSION",
                format!(
                    "CLI (api v{EXPECTED_API_VERSION}) is incompatible with server {} (api v{}).",
                    info.version, info.api_version
                ),
            ));
        }

        if !self.quiet
            && let Ok(mut flags) = self.warnings_emitted.write()
        {
            if !flags.0 && minor_mismatch(CLI_VERSION, &info.version) {
                flags.0 = true;
                eprintln!(
                    "Warning: CLI version ({CLI_VERSION}) differs from server version ({}).",
                    info.version
                );
            }
            if !flags.1 && info.auth_mode == "DISABLED" && info.mode != "desktop" {
                flags.1 = true;
                eprintln!(
                    "Warning: server authentication is DISABLED; anyone with network access has full privileges."
                );
            }
        }

        if let Ok(mut guard) = self.system_info.write() {
            *guard = Some(info.clone());
        }

        Ok(info)
    }

    /// Execute an authenticated JSON request after probing `/api/system/info`.
    pub async fn request_json<T: DeserializeOwned>(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<T> {
        self.probe_system_info(false).await?;
        let resp = self.send_raw(api_path, options).await?;
        if !resp.status.is_success() {
            return Err(map_error_response(resp.status, &resp.body));
        }
        serde_json::from_slice(&resp.body).map_err(|err| {
            CliError::execution(
                "INVALID_JSON",
                format!(
                    "Server returned invalid JSON (HTTP {}): {err}",
                    resp.status.as_u16()
                ),
            )
        })
    }

    /// Execute an authenticated request and return raw response bytes + headers.
    pub async fn request_raw(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<RawHttpResponse> {
        self.probe_system_info(false).await?;
        let resp = self.send_raw(api_path, options).await?;
        if !resp.status.is_success() {
            return Err(map_error_response(resp.status, &resp.body));
        }
        Ok(resp)
    }

    /// Execute an authenticated streaming request (used by `zql export`).
    pub async fn request_stream(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<Response> {
        self.probe_system_info(false).await?;
        let resp = self.dispatch(api_path, options).await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.bytes().await.unwrap_or_default();
            return Err(map_error_response(status, &body));
        }
        Ok(resp)
    }

    /// Build request headers for a given set of options (exposed for unit tests).
    pub fn build_headers(&self, options: &RequestOptions) -> CliResult<HeaderMap> {
        let mut map = HeaderMap::new();
        map.insert(
            USER_AGENT,
            HeaderValue::from_str(&format!("zql-cli/{CLI_VERSION}"))
                .unwrap_or_else(|_| HeaderValue::from_static("zql-cli")),
        );
        map.insert(
            HeaderName::from_static("x-zql-client"),
            HeaderValue::from_static("cli"),
        );
        if let Ok(val) = HeaderValue::from_str(&safe_client_host(&self.env)) {
            map.insert(HeaderName::from_static("x-zql-client-host"), val);
        }

        // Custom gateway headers from profile with env:VAR expansion
        for (k, raw_v) in &self.instance.headers {
            let expanded = expand_header_value(raw_v, &self.env)?;
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                CliError::usage("INVALID_HEADER", format!("Invalid header name: '{k}'."))
            })?;
            let value = HeaderValue::from_str(&expanded).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    format!("Invalid header value for '{k}'."),
                )
            })?;
            map.insert(name, value);
        }

        // PAT auth: never send PAT when authMode == DISABLED
        let auth_disabled = self
            .system_info
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|i| i.auth_mode == "DISABLED"))
            .unwrap_or(false);

        let will_send_pat = !auth_disabled && options.include_auth && self.instance.token.is_some();
        if self.instance.basic_auth.is_some() && will_send_pat {
            return Err(CliError::usage(
                "CONFLICTING_AUTH_HEADERS",
                "Profile configures both Basic Auth and a Personal Access Token, which conflict on the HTTP Authorization header. Remove one (`zql profile set <name> --clear-basic-auth` or `zql logout`), or pass gateway credentials via a custom header (`--header`).",
            ));
        }

        // Gateway Basic Auth (require non-empty password env var)
        if let Some(basic) = &self.instance.basic_auth {
            let password = self
                .env
                .get(&basic.password_env)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    CliError::usage(
                        "MISSING_ENV_VAR",
                        format!(
                            "Basic auth password environment variable '{}' is not set or empty.",
                            basic.password_env
                        ),
                    )
                })?;
            let encoded = BASE64.encode(format!("{}:{password}", basic.username));
            if let Ok(val) = HeaderValue::from_str(&format!("Basic {encoded}")) {
                map.insert(AUTHORIZATION, val);
            }
        }

        if auth_disabled {
            map.insert(
                HeaderName::from_static("x-user"),
                HeaderValue::from_static("admin"),
            );
        } else if will_send_pat
            && let Some(token) = &self.instance.token
            && let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            map.insert(AUTHORIZATION, val);
        }

        if let Some(confirm) = &options.production_confirmation {
            let encoded = percent_encode_header(confirm);
            if let Ok(val) = HeaderValue::from_str(&encoded) {
                map.insert(HeaderName::from_static("x-production-confirmation"), val);
            }
        }

        // Per-request custom headers (with env:VAR expansion)
        for (k, raw_v) in &options.headers {
            let expanded = expand_header_value(raw_v, &self.env)?;
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                CliError::usage("INVALID_HEADER", format!("Invalid header name: '{k}'."))
            })?;
            let value = HeaderValue::from_str(&expanded).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    format!("Invalid header value for '{k}'."),
                )
            })?;
            map.insert(name, value);
        }

        if options.json_body.is_some() && !map.contains_key(CONTENT_TYPE) {
            map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }

        Ok(map)
    }

    async fn send_raw(&self, api_path: &str, options: &RequestOptions) -> CliResult<RawHttpResponse> {
        let max_attempts = if options.method == Method::GET { 2 } else { 1 };
        let mut last_err: Option<CliError> = None;

        for attempt in 1..=max_attempts {
            match self.dispatch(api_path, options).await {
                Ok(resp) => {
                    let status = resp.status();
                    let headers = resp.headers().clone();
                    let body = resp.bytes().await.map_err(|err| self.map_network_error(err))?;
                    return Ok(RawHttpResponse {
                        status,
                        headers,
                        body,
                    });
                }
                Err(err) => {
                    if attempt < max_attempts && err.exit_code == ExitCode::Unreachable {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            CliError::unreachable(
                "NETWORK_ERROR",
                format!("Failed to reach {}.", self.instance.url),
            )
        }))
    }

    async fn dispatch(&self, api_path: &str, options: &RequestOptions) -> CliResult<Response> {
        if !api_path.starts_with('/') {
            return Err(CliError::usage(
                "INVALID_API_PATH",
                format!("API path must start with '/': '{api_path}'."),
            ));
        }

        let target_url = format!("{}{api_path}", self.instance.url);
        let headers = self.build_headers(options)?;
        let mut req = self
            .http
            .request(options.method.clone(), &target_url)
            .headers(headers);

        if let Some(timeout) = options.timeout {
            req = req.timeout(timeout);
        }

        if let Some(raw) = &options.raw_body {
            req = req.body(raw.clone());
        } else if let Some(json_val) = &options.json_body {
            let bytes = serde_json::to_vec(json_val).map_err(|err| {
                CliError::execution(
                    "JSON_ENCODE_FAILED",
                    format!("Failed to encode JSON body: {err}"),
                )
            })?;
            req = req.body(bytes);
        }

        req.send().await.map_err(|err| self.map_network_error(err))
    }

    fn map_network_error(&self, err: reqwest::Error) -> CliError {
        if err.is_timeout() {
            return CliError::unreachable(
                "REQUEST_TIMEOUT",
                format!("Request timed out after {}s.", self.timeout.as_secs()),
            );
        }
        if err.is_redirect() {
            return CliError::execution(
                "CROSS_ORIGIN_REDIRECT",
                format!("Redirect rejected for {}: {err}", self.instance.url),
            );
        }
        let hint = if self.instance.source == InstanceSource::Desktop {
            "Cannot reach local ZQL Desktop instance; make sure ZQL Desktop is running."
                .to_string()
        } else {
            format!("Cannot reach {}: {err}", self.instance.url)
        };
        CliError::unreachable("NETWORK_ERROR", hint)
    }
}

/// Map non-2xx HTTP responses into structured `[CODE] message` CLI errors with actionable hints.
pub fn map_error_response(status: StatusCode, body: &[u8]) -> CliError {
    let text = String::from_utf8_lossy(body).trim().to_string();
    let payload: Value = if text.is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({ "message": text }))
    };

    let code = payload
        .get("code")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("HTTP_{}", status.as_u16()));

    let message = payload
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Request failed (HTTP {}).", status.as_u16()));

    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return CliError::auth(code, message).with_details(payload);
    }

    match code.as_str() {
        "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED" => CliError::usage(
            code,
            format!("{message} Re-run with --confirm-unscoped to proceed."),
        )
        .with_details(payload),
        "SCRIPT_DELIMITER_DETECTED" => CliError::usage(
            code,
            format!("{message} Specify the script delimiter with --delimiter."),
        )
        .with_details(payload),
        "LARGE_SCRIPT_CONFIRMATION_REQUIRED" => CliError::usage(
            code,
            format!(
                "{message} Use `zql sql script submit` or pass --allow-large-script for synchronous execution."
            ),
        )
        .with_details(payload),
        "SQL_EXPORT_TARGET_REQUIRED" => CliError::usage(
            code,
            format!("{message} Specify --target-table <table> for SQL query exports."),
        )
        .with_details(payload),
        "PRODUCTION_CONFIRMATION_REQUIRED" => {
            let expected = payload
                .get("confirmationText")
                .and_then(Value::as_str)
                .unwrap_or("<connection-name>");
            CliError::execution(
                code,
                format!("{message} Re-run with --confirm-prod {expected}."),
            )
            .with_details(payload)
        }
        _ => CliError::execution(code, message).with_details(payload),
    }
}

pub fn minor_mismatch(cli_ver: &str, server_ver: &str) -> bool {
    match (parse_major_minor(cli_ver), parse_major_minor(server_ver)) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    }
}

fn parse_major_minor(version: &str) -> Option<(u32, u32)> {
    let trimmed = version.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor_part = parts.next()?;
    let minor_digits: String = minor_part
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let minor = minor_digits.parse().ok()?;
    Some((major, minor))
}

fn safe_client_host(env: &HashMap<String, String>) -> String {
    let user = env
        .get("USER")
        .or_else(|| env.get("USERNAME"))
        .map(String::as_str)
        .unwrap_or("unknown");
    let host = env
        .get("HOSTNAME")
        .or_else(|| env.get("COMPUTERNAME"))
        .map(String::as_str)
        .unwrap_or("localhost");
    format!("{user}@{host}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | ':' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect()
}

fn percent_encode_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// Percent-encode a query parameter value.
pub fn encode_query_component(input: &str) -> String {
    percent_encode_header(input)
}
