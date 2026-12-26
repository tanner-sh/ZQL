use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::path::Path;
use zql_core::i18n::current_locale;

use crate::config::desktop::{DiscoveredDesktop, discover_desktop_instance};
use crate::config::profiles::{load_profiles, resolve_profiles_path_with};
use crate::errors::{CliError, CliResult};
use crate::i18n::{self, CliMsg};
use crate::types::{InstanceSource, ProfilesFile, ResolvedInstance};

/// Normalize and validate an `http://` or `https://` server base URL.
pub fn normalize_server_url(raw: &str) -> CliResult<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        CliError::usage(
            "INVALID_SERVER_URL",
            i18n::format_invalid_server_url(raw, current_locale()),
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(CliError::usage(
            "INVALID_SERVER_URL",
            i18n::format_server_url_scheme_required(raw),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CliError::usage(
            "INVALID_SERVER_URL",
            CliMsg::ServerUrlEmbeddedCredentials.text(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Returns `true` when `raw` uses plain `http://` targeting a non-loopback host
/// (i.e. anything other than `localhost`, `127.0.0.0/8`, `::1`, or IPv4-mapped loopback).
pub fn is_insecure_remote_http_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "http" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    !is_loopback_host(host)
}

/// Returns `true` when a URL host string refers to a local loopback address.
pub fn is_loopback_host(host: &str) -> bool {
    let unbracketed = host
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or_else(|| host.trim());
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    unbracketed
        .trim_end_matches('.')
        .eq_ignore_ascii_case("localhost")
}

/// Compare two server URLs for canonical equality.
pub fn same_server_url(left: &str, right: &str) -> bool {
    let Ok(a) = reqwest::Url::parse(left.trim().trim_end_matches('/')) else {
        return false;
    };
    let Ok(b) = reqwest::Url::parse(right.trim().trim_end_matches('/')) else {
        return false;
    };
    a == b
}

#[derive(Clone, Debug, Default)]
pub struct TargetOptions {
    pub profile: Option<String>,
    pub server: Option<String>,
}

/// Resolve the unique target instance with strict credential isolation:
/// 1. `--profile <name>` (strictly uses that profile's credentials; conflicts with `--server`)
/// 2. `--server <url>` (only pairs with `ZQL_TOKEN`, rejects if `ZQL_SERVER` differs)
/// 3. `ZQL_SERVER` env (pairs with `ZQL_TOKEN`; `ZQL_TOKEN` alone without server is an error)
/// 4. Active `defaultProfile` in `profiles.json`
/// 5. Auto-discovered running Desktop instance via `<desktopHome>/runtime/cli-endpoint.json`
pub fn resolve_instance_with<F>(
    opts: &TargetOptions,
    env: &HashMap<String, String>,
    profiles_path: Option<&Path>,
    loaded_profiles: Option<&ProfilesFile>,
    discover_desktop: F,
) -> CliResult<ResolvedInstance>
where
    F: FnOnce() -> Option<DiscoveredDesktop>,
{
    let env_server = env
        .get("ZQL_SERVER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let env_token = env
        .get("ZQL_TOKEN")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if opts.profile.is_some() && opts.server.is_some() {
        return Err(CliError::usage(
            "CONFLICTING_TARGET",
            CliMsg::ConflictingTarget.text(),
        ));
    }

    let load_cfg = || -> CliResult<ProfilesFile> {
        if let Some(cfg) = loaded_profiles {
            return Ok(cfg.clone());
        }
        let path = profiles_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolve_profiles_path_with(env, None));
        load_profiles(&path)
    };

    // 1. Explicit --profile
    if let Some(profile_name) = opts.profile.as_deref() {
        let cfg = load_cfg()?;
        let profile = cfg.profiles.get(profile_name).ok_or_else(|| {
            CliError::usage(
                "PROFILE_NOT_FOUND",
                i18n::format_profile_not_found(profile_name),
            )
        })?;
        return Ok(ResolvedInstance {
            label: profile_name.to_string(),
            url: normalize_server_url(&profile.url)?,
            token: profile.token.clone(),
            headers: profile.headers.clone().unwrap_or_default(),
            basic_auth: profile.basic_auth.clone(),
            ca_file: profile.ca_file.clone(),
            cert_file: profile.cert_file.clone(),
            key_file: profile.key_file.clone(),
            source: InstanceSource::Profile,
        });
    }

    // 2. Explicit --server
    if let Some(server_raw) = opts.server.as_deref() {
        let url = normalize_server_url(server_raw)?;
        if env_token.is_some()
            && let Some(env_srv) = env_server
            && !same_server_url(env_srv, &url)
        {
            return Err(CliError::usage(
                "TOKEN_SERVER_MISMATCH",
                CliMsg::TokenServerMismatch.text(),
            ));
        }
        return Ok(ResolvedInstance {
            label: url.clone(),
            url,
            token: env_token,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Flag,
        });
    }

    // 3. Environment variables ZQL_SERVER / ZQL_TOKEN
    if env_token.is_some() && env_server.is_none() {
        return Err(CliError::usage(
            "TOKEN_WITHOUT_SERVER",
            CliMsg::TokenWithoutServer.text(),
        ));
    }
    if let Some(env_srv) = env_server {
        let url = normalize_server_url(env_srv)?;
        return Ok(ResolvedInstance {
            label: url.clone(),
            url,
            token: env_token,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Env,
        });
    }

    // 4. Default profile from profiles.json
    let cfg = load_cfg()?;
    if let Some(default_name) = cfg.default_profile.as_deref()
        && let Some(profile) = cfg.profiles.get(default_name)
    {
        return Ok(ResolvedInstance {
            label: default_name.to_string(),
            url: normalize_server_url(&profile.url)?,
            token: profile.token.clone(),
            headers: profile.headers.clone().unwrap_or_default(),
            basic_auth: profile.basic_auth.clone(),
            ca_file: profile.ca_file.clone(),
            cert_file: profile.cert_file.clone(),
            key_file: profile.key_file.clone(),
            source: InstanceSource::Profile,
        });
    }

    // 5. Auto-discover running Desktop instance
    if let Some(desktop) = discover_desktop() {
        return Ok(ResolvedInstance {
            label: "local".to_string(),
            url: desktop.url,
            token: None,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Desktop,
        });
    }

    Err(CliError::unreachable(
        "DESKTOP_NOT_RUNNING",
        CliMsg::DesktopNotRunning.text(),
    ))
}

/// Convenience wrapper using real filesystem discovery.
pub fn resolve_instance(
    opts: &TargetOptions,
    env: &HashMap<String, String>,
    profiles_path: Option<&Path>,
) -> CliResult<ResolvedInstance> {
    resolve_instance_with(opts, env, profiles_path, None, || {
        discover_desktop_instance(env)
    })
}
