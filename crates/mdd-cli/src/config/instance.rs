use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::config::desktop::{DiscoveredDesktop, discover_desktop_instance};
use crate::config::profiles::{load_profiles, resolve_profiles_path_with};
use crate::errors::{CliError, CliResult};
use crate::types::{InstanceSource, ProfilesFile, ResolvedInstance};

/// Normalize and validate an `http://` or `https://` server base URL.
pub fn normalize_server_url(raw: &str) -> CliResult<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        CliError::usage(
            "INVALID_SERVER_URL",
            format!("Invalid server URL: '{raw}'."),
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(CliError::usage(
            "INVALID_SERVER_URL",
            format!("Server URL must use http:// or https:// with a valid host: '{raw}'."),
        ));
    }
    Ok(trimmed.to_string())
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
/// 2. `--server <url>` (only pairs with `MDD_TOKEN`, rejects if `MDD_SERVER` differs)
/// 3. `MDD_SERVER` env (pairs with `MDD_TOKEN`; `MDD_TOKEN` alone without server is an error)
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
        .get("MDD_SERVER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let env_token = env
        .get("MDD_TOKEN")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if opts.profile.is_some() && opts.server.is_some() {
        return Err(CliError::usage(
            "CONFLICTING_TARGET",
            "Cannot specify both --profile and --server.",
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
                format!("Profile '{profile_name}' not found."),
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
                "--server does not match MDD_SERVER; configure a dedicated profile or align MDD_SERVER before using MDD_TOKEN.",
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

    // 3. Environment variables MDD_SERVER / MDD_TOKEN
    if env_token.is_some() && env_server.is_none() {
        return Err(CliError::usage(
            "TOKEN_WITHOUT_SERVER",
            "MDD_TOKEN is set without MDD_SERVER or --server. Specify the target server explicitly to prevent leaking tokens.",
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
        "No running MyDataDev Desktop instance found. Start MyDataDev Desktop or run `mdd login --server <url>`.",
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
