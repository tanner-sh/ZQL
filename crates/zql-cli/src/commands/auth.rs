use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cli::{LoginArgs, ProfileSetArgs};
use crate::client::{ApiClient, RequestOptions};
use crate::config::instance::{normalize_server_url, same_server_url};
use crate::config::profiles::{
    derive_profile_name, load_profiles, parse_header_spec, update_profiles, validate_profile_name,
};
use crate::errors::{CliError, CliResult};
use crate::format::format_tabular;
use crate::types::{
    InstanceSource, OutputFormat, ProfileBasicAuth, ProfileConfig, ResolvedInstance, WhoAmIDto,
};

pub async fn handle_login(
    server_opt: Option<&str>,
    profile_opt: Option<&str>,
    args: &LoginArgs,
    profiles_path: &Path,
    timeout: Duration,
    quiet: bool,
    env: &HashMap<String, String>,
) -> CliResult<()> {
    let server_raw = server_opt.ok_or_else(|| {
        CliError::usage(
            "MISSING_SERVER",
            "Specify --server <url> when logging in.",
        )
    })?;
    let url = normalize_server_url(server_raw)?;
    let profile_name = match profile_opt {
        Some(p) => validate_profile_name(p)?,
        None => derive_profile_name(&url),
    };

    let cfg = load_profiles(profiles_path)?;
    let existing = cfg
        .profiles
        .get(&profile_name)
        .filter(|p| same_server_url(&p.url, &url))
        .cloned();

    let probe_instance = ResolvedInstance {
        label: profile_name.clone(),
        url: url.clone(),
        token: None,
        headers: existing
            .as_ref()
            .and_then(|p| p.headers.clone())
            .unwrap_or_default(),
        basic_auth: existing.as_ref().and_then(|p| p.basic_auth.clone()),
        ca_file: existing.as_ref().and_then(|p| p.ca_file.clone()),
        cert_file: existing.as_ref().and_then(|p| p.cert_file.clone()),
        key_file: existing.as_ref().and_then(|p| p.key_file.clone()),
        source: InstanceSource::Profile,
    };

    let probe_client = ApiClient::new(probe_instance.clone(), timeout, quiet, env.clone())?;
    let info = probe_client.probe_system_info(true).await?;

    if info.auth_mode == "DISABLED" {
        save_logged_in_profile(profiles_path, &profile_name, &url, None, &info.auth_mode)?;
        if !quiet {
            println!(
                "Saved profile \"{profile_name}\" ({url}, auth disabled) and set as active."
            );
        }
        return Ok(());
    }

    let token = if let Some(tok) = args.token.as_deref() {
        tok.trim().to_string()
    } else if args.token_stdin || !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf).map_err(|err| {
            CliError::usage(
                "STDIN_READ_FAILED",
                format!("Failed to read token from stdin: {err}"),
            )
        })?;
        buf.trim().to_string()
    } else {
        prompt_token()?
    };

    if token.is_empty() {
        return Err(CliError::usage(
            "EMPTY_TOKEN",
            "Personal Access Token cannot be empty.",
        ));
    }
    if !token.starts_with("zql_pat_") {
        return Err(CliError::usage(
            "INVALID_TOKEN_FORMAT",
            "Personal Access Token must start with 'zql_pat_'.",
        ));
    }

    let authed_instance = ResolvedInstance {
        token: Some(token.clone()),
        ..probe_instance
    };
    let authed_client = ApiClient::new(authed_instance, timeout, quiet, env.clone())?;
    let whoami: WhoAmIDto = authed_client
        .request_json("/api/auth/whoami", &RequestOptions::get())
        .await?;
    if !whoami.authenticated {
        return Err(CliError::auth(
            "INVALID_ACCESS_TOKEN",
            "Personal Access Token is invalid, expired, or revoked.",
        ));
    }

    save_logged_in_profile(
        profiles_path,
        &profile_name,
        &url,
        Some(token),
        &info.auth_mode,
    )?;

    if !quiet {
        let user = whoami.username.as_deref().unwrap_or("unknown");
        let role = whoami
            .role
            .as_deref()
            .map(|r| format!(", {r}"))
            .unwrap_or_default();
        println!("Logged into \"{profile_name}\" as {user}{role} and set as active profile.");
    }
    Ok(())
}

fn save_logged_in_profile(
    profiles_path: &Path,
    name: &str,
    url: &str,
    token: Option<String>,
    auth_mode: &str,
) -> CliResult<()> {
    update_profiles(profiles_path, |cfg| {
        let existing = cfg
            .profiles
            .get(name)
            .filter(|p| same_server_url(&p.url, url))
            .cloned();
        let entry = ProfileConfig {
            url: url.to_string(),
            token,
            headers: existing.as_ref().and_then(|p| p.headers.clone()),
            basic_auth: existing.as_ref().and_then(|p| p.basic_auth.clone()),
            ca_file: existing.as_ref().and_then(|p| p.ca_file.clone()),
            cert_file: existing.as_ref().and_then(|p| p.cert_file.clone()),
            key_file: existing.as_ref().and_then(|p| p.key_file.clone()),
            auth_mode: Some(auth_mode.to_string()),
        };
        cfg.profiles.insert(name.to_string(), entry);
        cfg.default_profile = Some(name.to_string());
        Ok(())
    })
}

#[cfg(unix)]
struct TerminalEchoGuard {
    disabled: bool,
}

#[cfg(unix)]
impl TerminalEchoGuard {
    fn disable_echo() -> Self {
        if !io::stdin().is_terminal() {
            return Self { disabled: false };
        }
        let ok = run_stty("-echo");
        Self { disabled: ok }
    }
}

#[cfg(unix)]
impl Drop for TerminalEchoGuard {
    fn drop(&mut self) {
        if self.disabled {
            let _ = run_stty("echo");
        }
    }
}

#[cfg(unix)]
fn run_stty(arg: &str) -> bool {
    use std::process::{Command, Stdio};
    let try_bin = |bin: &str| {
        Command::new(bin)
            .arg(arg)
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    try_bin("/bin/stty") || try_bin("stty")
}

fn prompt_token() -> CliResult<String> {
    eprint!("Paste Personal Access Token (zql_pat_*): ");
    let _ = io::stderr().flush();
    #[cfg(unix)]
    let echo_guard = TerminalEchoGuard::disable_echo();
    let mut line = String::new();
    let read_res = io::stdin().read_line(&mut line);
    #[cfg(unix)]
    let was_disabled = echo_guard.disabled;
    #[cfg(unix)]
    drop(echo_guard);
    #[cfg(unix)]
    if was_disabled {
        eprintln!();
    }
    read_res.map_err(|err| {
        CliError::usage(
            "STDIN_READ_FAILED",
            format!("Failed to read token input: {err}"),
        )
    })?;
    Ok(line.trim().to_string())
}

pub fn handle_logout(
    profile_opt: Option<&str>,
    profiles_path: &Path,
    quiet: bool,
) -> CliResult<()> {
    let removed_from = update_profiles(profiles_path, |cfg| {
        let target = profile_opt
            .map(ToOwned::to_owned)
            .or_else(|| cfg.default_profile.clone())
            .ok_or_else(|| {
                CliError::usage("PROFILE_NOT_FOUND", "No active profile to log out from.")
            })?;
        let profile = cfg.profiles.get_mut(&target).ok_or_else(|| {
            CliError::usage("PROFILE_NOT_FOUND", format!("Profile '{target}' not found."))
        })?;
        profile.token = None;
        Ok(target)
    })?;

    if !quiet {
        println!("Cleared stored access token from profile \"{removed_from}\".");
    }
    Ok(())
}

pub fn handle_profile_ls(format: OutputFormat, profiles_path: &Path) -> CliResult<()> {
    let cfg = load_profiles(profiles_path)?;
    if cfg.profiles.is_empty() && format == OutputFormat::Table {
        println!("No saved profiles (defaulting to local ZQL Desktop auto-discovery).");
        return Ok(());
    }

    let headers = vec![
        "Active".to_string(),
        "Name".to_string(),
        "URL".to_string(),
        "Auth".to_string(),
    ];

    let rows: Vec<Vec<Value>> = cfg
        .profiles
        .iter()
        .map(|(name, p)| {
            let active = if cfg.default_profile.as_deref() == Some(name.as_str()) {
                "*"
            } else {
                ""
            };
            let auth = if p.auth_mode.as_deref() == Some("DISABLED") {
                "disabled"
            } else if p.token.is_some() {
                "PAT saved"
            } else {
                "no token"
            };
            vec![
                Value::String(active.into()),
                Value::String(name.clone()),
                Value::String(p.url.clone()),
                Value::String(auth.into()),
            ]
        })
        .collect();

    let json_payload = Value::Array(
        cfg.profiles
            .iter()
            .map(|(name, p)| {
                json!({
                    "name": name,
                    "default": cfg.default_profile.as_deref() == Some(name.as_str()),
                    "url": p.url,
                    "authMode": p.auth_mode,
                    "hasToken": p.token.is_some(),
                    "hasCustomHeaders": p.headers.as_ref().is_some_and(|h| !h.is_empty()),
                    "hasBasicAuth": p.basic_auth.is_some(),
                    "hasTls": p.ca_file.is_some() || p.cert_file.is_some() || p.key_file.is_some(),
                })
            })
            .collect(),
    );

    println!(
        "{}",
        format_tabular(format, &headers, &rows, Some(&json_payload))
    );
    Ok(())
}

pub fn handle_profile_use(name: &str, profiles_path: &Path, quiet: bool) -> CliResult<()> {
    let switched_to_local = update_profiles(profiles_path, |cfg| {
        if name == "local" && !cfg.profiles.contains_key("local") {
            cfg.default_profile = None;
            return Ok(true);
        }
        if !cfg.profiles.contains_key(name) {
            return Err(CliError::usage(
                "PROFILE_NOT_FOUND",
                format!("Profile '{name}' not found."),
            ));
        }
        cfg.default_profile = Some(name.to_string());
        Ok(false)
    })?;

    if !quiet {
        if switched_to_local {
            println!("Switched active target back to local ZQL Desktop discovery.");
        } else {
            println!("Active profile set to \"{name}\".");
        }
    }
    Ok(())
}

pub fn handle_profile_rm(name: &str, profiles_path: &Path, quiet: bool) -> CliResult<()> {
    update_profiles(profiles_path, |cfg| {
        if cfg.profiles.remove(name).is_none() {
            return Err(CliError::usage(
                "PROFILE_NOT_FOUND",
                format!("Profile '{name}' not found."),
            ));
        }
        if cfg.default_profile.as_deref() == Some(name) {
            cfg.default_profile = None;
        }
        Ok(())
    })?;

    if !quiet {
        println!("Removed profile \"{name}\".");
    }
    Ok(())
}

pub fn handle_profile_set(args: &ProfileSetArgs, profiles_path: &Path, quiet: bool) -> CliResult<()> {
    let name = validate_profile_name(&args.name)?;
    update_profiles(profiles_path, |cfg| {
        if !cfg.profiles.contains_key(&name) {
            if let Some(raw_url) = args.url.as_deref() {
                let normalized = normalize_server_url(raw_url)?;
                cfg.profiles.insert(
                    name.clone(),
                    ProfileConfig {
                        url: normalized,
                        token: None,
                        headers: None,
                        basic_auth: None,
                        ca_file: None,
                        cert_file: None,
                        key_file: None,
                        auth_mode: None,
                    },
                );
            } else {
                return Err(CliError::usage(
                    "PROFILE_NOT_FOUND",
                    format!(
                        "Profile '{name}' not found. Provide --url <URL> to create it or run `zql login`."
                    ),
                ));
            }
        }

        let profile = cfg.profiles.get_mut(&name).unwrap();

        if let Some(raw_url) = args.url.as_deref() {
            profile.url = normalize_server_url(raw_url)?;
        }

        if let Some(tok) = args.token.as_deref() {
            let trimmed = tok.trim();
            if trimmed.is_empty() {
                profile.token = None;
            } else {
                if !trimmed.starts_with("zql_pat_") {
                    return Err(CliError::usage(
                        "INVALID_TOKEN_FORMAT",
                        "Personal Access Token must start with 'zql_pat_'.",
                    ));
                }
                profile.token = Some(trimmed.to_string());
            }
        }

        if args.clear_headers {
            profile.headers = None;
        }
        if !args.headers.is_empty() {
            let mut map = profile.headers.take().unwrap_or_else(BTreeMap::new);
            for raw in &args.headers {
                let (k, v) = parse_header_spec(raw)?;
                map.insert(k, v);
            }
            profile.headers = Some(map);
        }

        if let Some(ca) = args.ca.as_deref() {
            profile.ca_file = if ca.is_empty() {
                None
            } else {
                Some(resolve_abs_path(ca))
            };
        }
        if let Some(cert) = args.cert.as_deref() {
            profile.cert_file = if cert.is_empty() {
                None
            } else {
                Some(resolve_abs_path(cert))
            };
        }
        if let Some(key) = args.key.as_deref() {
            profile.key_file = if key.is_empty() {
                None
            } else {
                Some(resolve_abs_path(key))
            };
        }

        if args.clear_basic_auth {
            profile.basic_auth = None;
        } else if args.basic_user.is_some() || args.basic_pass_env.is_some() {
            match (args.basic_user.as_deref(), args.basic_pass_env.as_deref()) {
                (Some(user), Some(pass_env)) if !user.is_empty() && !pass_env.is_empty() => {
                    profile.basic_auth = Some(ProfileBasicAuth {
                        username: user.to_string(),
                        password_env: pass_env.to_string(),
                    });
                }
                _ => {
                    return Err(CliError::usage(
                        "INVALID_BASIC_AUTH",
                        "Both --basic-user and --basic-pass-env must be provided together.",
                    ));
                }
            }
        }

        Ok(())
    })?;

    if !quiet {
        println!("Updated profile \"{name}\".");
    }
    Ok(())
}

fn resolve_abs_path(raw: &str) -> String {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p.to_string_lossy().into_owned()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p).to_string_lossy().into_owned()
    } else {
        raw.to_string()
    }
}
