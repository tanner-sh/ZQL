use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use reqwest::header::{
    ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT,
};
use reqwest::{Client, Method, Response, StatusCode, Url, redirect};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use zql_core::i18n::{Locale, current_locale};

use crate::config::instance::is_insecure_remote_http_url;
use crate::config::profiles::expand_header_value_for;
use crate::errors::{CliError, CliResult, ExitCode};
use crate::i18n::{self, CliMsg};
use crate::types::{InstanceSource, ResolvedInstance, SystemInfoDto};

pub const EXPECTED_API_VERSION: u32 = 1;
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Install the pure-Rust `ring` crypto provider for `rustls` idempotently.
#[allow(deprecated)]
pub fn ensure_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Return whether `url` targets plain HTTP on the local loopback interface
/// (`127.0.0.0/8`, `localhost`, or `[::1]`).
pub fn is_loopback_http_url(url: &Url) -> bool {
    if url.scheme() != "http" {
        return false;
    }
    match url.host_str() {
        Some(host) => {
            host.eq_ignore_ascii_case("localhost")
                || host == "[::1]"
                || host == "::1"
                || host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        None => false,
    }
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

#[derive(Default)]
struct EmittedWarnings {
    version_mismatch: bool,
    auth_disabled: bool,
    insecure_http_creds: bool,
}

#[derive(Clone)]
pub struct ApiClient {
    pub instance: ResolvedInstance,
    pub timeout: Duration,
    pub quiet: bool,
    pub locale: Locale,
    env: HashMap<String, String>,
    http: Client,
    system_info: Arc<RwLock<Option<SystemInfoDto>>>,
    warnings_emitted: Arc<RwLock<EmittedWarnings>>,
}

impl ApiClient {
    pub fn new(
        instance: ResolvedInstance,
        timeout: Duration,
        quiet: bool,
        env: HashMap<String, String>,
    ) -> CliResult<Self> {
        Self::new_with_locale(instance, timeout, quiet, env, current_locale())
    }

    pub fn new_with_locale(
        instance: ResolvedInstance,
        timeout: Duration,
        quiet: bool,
        env: HashMap<String, String>,
        locale: Locale,
    ) -> CliResult<Self> {
        let base_url = Url::parse(&instance.url).map_err(|_| {
            CliError::usage(
                "INVALID_SERVER_URL",
                i18n::format_invalid_server_url(&instance.url, locale),
            )
        })?;
        let expected_origin = base_url.origin();
        let expected_scheme = base_url.scheme().to_string();
        let has_custom_tls = instance.ca_file.is_some()
            || instance.cert_file.is_some()
            || instance.key_file.is_some();
        let skip_tls_setup = is_loopback_http_url(&base_url) && !has_custom_tls;

        ensure_rustls_provider();

        let redirect_policy = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 3 {
                return attempt.error(CliMsg::RedirectTooMany.get(locale));
            }
            if attempt.url().origin() != expected_origin
                || attempt.url().scheme() != expected_scheme
            {
                return attempt.error(CliMsg::RedirectCrossOriginRejected.get(locale));
            }
            attempt.follow()
        });

        let mut builder = Client::builder().timeout(timeout).redirect(redirect_policy);

        if skip_tls_setup {
            // Plain loopback HTTP (with same-origin/same-scheme redirect policy) skips OS proxy
            // probing and OS trust-store/keychain certificate loading.
            builder = builder.no_proxy().tls_certs_only(std::iter::empty());
        }

        if let Some(ca_path) = instance.ca_file.as_deref() {
            let pem = fs::read(ca_path).map_err(|err| {
                CliError::usage(
                    "TLS_CA_READ_FAILED",
                    i18n::format_tls_ca_read_failed(ca_path, err, locale),
                )
            })?;
            let certs = reqwest::Certificate::from_pem_bundle(&pem).map_err(|err| {
                CliError::usage(
                    "TLS_CA_INVALID",
                    i18n::format_tls_ca_invalid(ca_path, err, locale),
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
                        i18n::format_tls_cert_read_failed(cert_path, err, locale),
                    )
                })?;
                if !combined.ends_with(b"\n") {
                    combined.push(b'\n');
                }
                let key_bytes = fs::read(key_path).map_err(|err| {
                    CliError::usage(
                        "TLS_KEY_READ_FAILED",
                        i18n::format_tls_key_read_failed(key_path, err, locale),
                    )
                })?;
                combined.extend_from_slice(&key_bytes);

                let identity = reqwest::Identity::from_pem(&combined).map_err(|err| {
                    CliError::usage(
                        "TLS_IDENTITY_INVALID",
                        i18n::format_tls_identity_pair_invalid(err, locale),
                    )
                })?;
                builder = builder.identity(identity);
            }
            (Some(cert_path), None) => {
                let pem = fs::read(cert_path).map_err(|err| {
                    CliError::usage(
                        "TLS_CERT_READ_FAILED",
                        i18n::format_tls_cert_read_failed(cert_path, err, locale),
                    )
                })?;
                let identity = reqwest::Identity::from_pem(&pem).map_err(|err| {
                    CliError::usage(
                        "TLS_IDENTITY_INVALID",
                        i18n::format_tls_identity_file_invalid(cert_path, err, locale),
                    )
                })?;
                builder = builder.identity(identity);
            }
            (None, Some(_)) => {
                return Err(CliError::usage(
                    "TLS_CERT_REQUIRED",
                    CliMsg::TlsCertRequired.get(locale),
                ));
            }
            (None, None) => {}
        }

        let http = builder.build().map_err(|err| {
            CliError::execution(
                "HTTP_CLIENT_INIT_FAILED",
                i18n::format_http_client_init_failed(err, locale),
            )
        })?;

        Ok(Self {
            instance,
            timeout,
            quiet,
            locale,
            env,
            http,
            system_info: Arc::new(RwLock::new(None)),
            warnings_emitted: Arc::new(RwLock::new(EmittedWarnings::default())),
        })
    }

    /// Return a cloned client configured with a different negotiated language.
    pub fn with_locale(mut self, locale: Locale) -> Self {
        self.locale = locale;
        self
    }

    /// Pre-populate cached `/api/system/info` metadata (e.g. reused after an explicit probe).
    pub fn seed_system_info(&self, info: SystemInfoDto) {
        if let Ok(mut guard) = self.system_info.write() {
            *guard = Some(info);
        }
    }

    /// Whether a business request must probe `/api/system/info` beforehand.
    ///
    /// Local Desktop instances discovered from `cli-endpoint.json` run without a PAT on loopback
    /// (`authMode = DISABLED`), so single-shot commands can skip the extra upfront RTT and only
    /// fall back to probing when the target returns an unexpected error or malformed response.
    fn should_probe_before_request(&self) -> bool {
        !(self.instance.source == InstanceSource::Desktop && self.instance.token.is_none())
    }

    fn has_probed_system_info(&self) -> bool {
        self.system_info.read().ok().is_some_and(|g| g.is_some())
    }

    /// Probe `GET /api/system/info` without sending PAT to verify target identity and API version.
    pub async fn probe_system_info(&self, force: bool) -> CliResult<SystemInfoDto> {
        if !force && let Some(cached) = self.system_info.read().ok().and_then(|g| g.clone()) {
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
            return Err(map_error_response_for(resp.status, &resp.body, self.locale));
        }

        let info: SystemInfoDto = serde_json::from_slice(&resp.body).map_err(|_| {
            CliError::unreachable(
                "INVALID_BACKEND",
                i18n::format_invalid_backend_url(&self.instance.url, self.locale),
            )
        })?;

        if info.product != "ZQL" {
            return Err(CliError::unreachable(
                "INVALID_BACKEND",
                i18n::format_unexpected_backend_product(
                    &self.instance.url,
                    &info.product,
                    self.locale,
                ),
            ));
        }

        if self.instance.source == InstanceSource::Desktop && info.mode != "desktop" {
            return Err(CliError::unreachable(
                "DESKTOP_NOT_RUNNING",
                i18n::format_endpoint_not_desktop(&self.instance.url, &info.mode, self.locale),
            ));
        }

        if info.api_version != EXPECTED_API_VERSION {
            return Err(CliError::incompatible(
                "INCOMPATIBLE_API_VERSION",
                i18n::format_incompatible_api_version(
                    EXPECTED_API_VERSION,
                    &info.version,
                    info.api_version,
                    self.locale,
                ),
            ));
        }

        if !self.quiet
            && let Ok(mut flags) = self.warnings_emitted.write()
        {
            if !flags.version_mismatch && minor_mismatch(CLI_VERSION, &info.version) {
                flags.version_mismatch = true;
                eprintln!(
                    "{}",
                    i18n::format_warn_version_mismatch(CLI_VERSION, &info.version, self.locale)
                );
            }
            if !flags.auth_disabled && info.auth_mode == "DISABLED" && info.mode != "desktop" {
                flags.auth_disabled = true;
                eprintln!("{}", CliMsg::WarnServerAuthDisabled.get(self.locale));
            }
        }

        if let Ok(mut guard) = self.system_info.write() {
            *guard = Some(info.clone());
        }

        Ok(info)
    }

    /// Execute an authenticated JSON request, probing `/api/system/info` upfront when required
    /// (e.g. remote/profile/PAT targets) or lazily on unexpected errors for local Desktop targets.
    pub async fn request_json<T: DeserializeOwned>(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<T> {
        let probed_upfront = self.should_probe_before_request();
        if probed_upfront {
            self.probe_system_info(false).await?;
        }
        let resp = self.send_raw(api_path, options).await?;
        if !resp.status.is_success() {
            if !probed_upfront && !self.has_probed_system_info() {
                self.probe_system_info(true).await?;
            }
            return Err(map_error_response_for(resp.status, &resp.body, self.locale));
        }
        match serde_json::from_slice(&resp.body) {
            Ok(parsed) => Ok(parsed),
            Err(err) => {
                if !probed_upfront && !self.has_probed_system_info() {
                    self.probe_system_info(true).await?;
                }
                Err(CliError::execution(
                    "INVALID_JSON",
                    i18n::format_invalid_server_json(resp.status.as_u16(), err, self.locale),
                ))
            }
        }
    }

    /// Execute an authenticated request and return raw response bytes + headers.
    pub async fn request_raw(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<RawHttpResponse> {
        let probed_upfront = self.should_probe_before_request();
        if probed_upfront {
            self.probe_system_info(false).await?;
        }
        let resp = self.send_raw(api_path, options).await?;
        if !resp.status.is_success() {
            if !probed_upfront && !self.has_probed_system_info() {
                self.probe_system_info(true).await?;
            }
            return Err(map_error_response_for(resp.status, &resp.body, self.locale));
        }
        Ok(resp)
    }

    /// Execute an authenticated streaming request (used by `zql export`).
    pub async fn request_stream(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<Response> {
        let probed_upfront = self.should_probe_before_request();
        if probed_upfront {
            self.probe_system_info(false).await?;
        }
        let resp = self.dispatch(api_path, options).await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.bytes().await.unwrap_or_default();
            if !probed_upfront && !self.has_probed_system_info() {
                self.probe_system_info(true).await?;
            }
            return Err(map_error_response_for(status, &body, self.locale));
        }
        Ok(resp)
    }

    /// Return a security warning message if this request would transmit PAT or Basic Auth
    /// credentials over unencrypted `http://` to a non-loopback host.
    pub fn insecure_http_credential_warning(&self, options: &RequestOptions) -> Option<String> {
        if !is_insecure_remote_http_url(&self.instance.url) {
            return None;
        }
        let auth_disabled = self
            .system_info
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|i| i.auth_mode == "DISABLED"))
            .unwrap_or(false);
        let will_send_pat = !auth_disabled && options.include_auth && self.instance.token.is_some();
        let will_send_basic = self.instance.basic_auth.is_some();
        if will_send_pat || will_send_basic {
            Some(i18n::format_warn_insecure_http_credentials(
                &self.instance.url,
                self.locale,
            ))
        } else {
            None
        }
    }

    /// Mark the insecure-HTTP credential warning as already emitted (e.g., pre-prompt during login).
    pub(crate) fn mark_insecure_http_warned(&self) {
        if let Ok(mut flags) = self.warnings_emitted.write() {
            flags.insecure_http_creds = true;
        }
    }

    fn emit_insecure_http_warning_once(&self, options: &RequestOptions) {
        let Some(msg) = self.insecure_http_credential_warning(options) else {
            return;
        };
        if let Ok(mut flags) = self.warnings_emitted.write()
            && !flags.insecure_http_creds
        {
            flags.insecure_http_creds = true;
            eprintln!("{msg}");
        }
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
        map.insert(
            HeaderName::from_static("x-zql-lang"),
            HeaderValue::from_static(self.locale.code()),
        );
        map.insert(
            ACCEPT_LANGUAGE,
            HeaderValue::from_static(self.locale.code()),
        );
        if let Ok(val) = HeaderValue::from_str(&safe_client_host(&self.env)) {
            map.insert(HeaderName::from_static("x-zql-client-host"), val);
        }

        // Custom gateway headers from profile with env:VAR expansion
        for (k, raw_v) in &self.instance.headers {
            let expanded = expand_header_value_for(raw_v, &self.env, self.locale)?;
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_name(k, self.locale),
                )
            })?;
            let value = HeaderValue::from_str(&expanded).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_value(k, self.locale),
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
            .unwrap_or(
                self.instance.source == InstanceSource::Desktop && self.instance.token.is_none(),
            );

        let will_send_pat = !auth_disabled && options.include_auth && self.instance.token.is_some();
        if self.instance.basic_auth.is_some() && will_send_pat {
            return Err(CliError::usage(
                "CONFLICTING_AUTH_HEADERS",
                CliMsg::ConflictingAuthHeaders.get(self.locale),
            ));
        }

        // Gateway Basic Auth (require non-empty password env var and valid username)
        if let Some(basic) = &self.instance.basic_auth {
            if basic.username.contains(':') || basic.username.chars().any(|c| c.is_control()) {
                return Err(CliError::usage(
                    "INVALID_BASIC_AUTH",
                    CliMsg::InvalidBasicAuthUsername.get(self.locale),
                ));
            }
            let password = self
                .env
                .get(&basic.password_env)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    CliError::usage(
                        "MISSING_ENV_VAR",
                        i18n::format_missing_basic_auth_env(&basic.password_env, self.locale),
                    )
                })?;
            let encoded = BASE64.encode(format!("{}:{password}", basic.username));
            let val = HeaderValue::from_str(&format!("Basic {encoded}")).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_value("Authorization", self.locale),
                )
            })?;
            map.insert(AUTHORIZATION, val);
        }

        if auth_disabled {
            map.insert(
                HeaderName::from_static("x-user"),
                HeaderValue::from_static("admin"),
            );
        } else if will_send_pat && let Some(token) = &self.instance.token {
            let val = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                CliError::usage(
                    "INVALID_TOKEN_FORMAT",
                    CliMsg::InvalidTokenHeaderChars.get(self.locale),
                )
            })?;
            map.insert(AUTHORIZATION, val);
        }

        if let Some(confirm) = &options.production_confirmation {
            let encoded = percent_encode_header(confirm);
            let val = HeaderValue::from_str(&encoded).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_value("x-production-confirmation", self.locale),
                )
            })?;
            map.insert(HeaderName::from_static("x-production-confirmation"), val);
        }

        // Warn once when sending PAT/Basic Auth over plain http:// to a non-loopback host
        self.emit_insecure_http_warning_once(options);

        // Per-request custom headers (with env:VAR expansion)
        for (k, raw_v) in &options.headers {
            let expanded = expand_header_value_for(raw_v, &self.env, self.locale)?;
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_name(k, self.locale),
                )
            })?;
            let value = HeaderValue::from_str(&expanded).map_err(|_| {
                CliError::usage(
                    "INVALID_HEADER",
                    i18n::format_invalid_header_value(k, self.locale),
                )
            })?;
            map.insert(name, value);
        }

        if options.json_body.is_some() && !map.contains_key(CONTENT_TYPE) {
            map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }

        Ok(map)
    }

    async fn send_raw(
        &self,
        api_path: &str,
        options: &RequestOptions,
    ) -> CliResult<RawHttpResponse> {
        let max_attempts = if options.method == Method::GET { 2 } else { 1 };
        let mut last_err: Option<CliError> = None;

        for attempt in 1..=max_attempts {
            match self.dispatch(api_path, options).await {
                Ok(resp) => {
                    let status = resp.status();
                    let headers = resp.headers().clone();
                    let body = resp
                        .bytes()
                        .await
                        .map_err(|err| self.map_network_error(err))?;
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
                i18n::format_failed_to_reach(&self.instance.url, self.locale),
            )
        }))
    }

    async fn dispatch(&self, api_path: &str, options: &RequestOptions) -> CliResult<Response> {
        if !api_path.starts_with('/') {
            return Err(CliError::usage(
                "INVALID_API_PATH",
                i18n::format_api_path_leading_slash(api_path, self.locale),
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
                    i18n::format_json_encode_failed(err, self.locale),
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
                i18n::format_request_timeout(self.timeout.as_secs(), self.locale),
            );
        }
        if err.is_redirect() {
            return CliError::execution(
                "CROSS_ORIGIN_REDIRECT",
                i18n::format_redirect_rejected(&self.instance.url, err, self.locale),
            );
        }
        let hint = if self.instance.source == InstanceSource::Desktop {
            CliMsg::CannotReachLocalDesktop.get(self.locale).to_string()
        } else {
            i18n::format_cannot_reach_remote(&self.instance.url, err, self.locale)
        };
        CliError::unreachable("NETWORK_ERROR", hint)
    }
}

/// Map non-2xx HTTP responses into structured `[CODE] message` CLI errors with actionable hints
/// using the current thread/default locale.
pub fn map_error_response(status: StatusCode, body: &[u8]) -> CliError {
    map_error_response_for(status, body, current_locale())
}

/// Map non-2xx HTTP responses into structured `[CODE] message` CLI errors using an explicit
/// [`Locale`] so CLI hints strictly match the server's negotiated language.
pub fn map_error_response_for(status: StatusCode, body: &[u8], locale: Locale) -> CliError {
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
        .unwrap_or_else(|| i18n::format_http_request_failed(status.as_u16(), locale));

    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return CliError::auth(code, message).with_details(payload);
    }

    match code.as_str() {
        "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED" => CliError::usage(
            code,
            i18n::append_hint(&message, CliMsg::HintConfirmUnscoped.get(locale), locale),
        )
        .with_details(payload),
        "SCRIPT_DELIMITER_DETECTED" => CliError::usage(
            code,
            i18n::append_hint(&message, CliMsg::HintScriptDelimiter.get(locale), locale),
        )
        .with_details(payload),
        "LARGE_SCRIPT_CONFIRMATION_REQUIRED" => CliError::usage(
            code,
            i18n::append_hint(&message, CliMsg::HintLargeScript.get(locale), locale),
        )
        .with_details(payload),
        "SQL_EXPORT_TARGET_REQUIRED" => CliError::usage(
            code,
            i18n::append_hint(&message, CliMsg::HintSqlExportTarget.get(locale), locale),
        )
        .with_details(payload),
        "PRODUCTION_CONFIRMATION_REQUIRED" => {
            let expected = payload
                .get("confirmationText")
                .and_then(Value::as_str)
                .unwrap_or("<connection-name>");
            let hint = i18n::format_hint_confirm_prod(expected, locale);
            CliError::execution(code, i18n::append_hint(&message, &hint, locale))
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
