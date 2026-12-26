use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use zql_core::i18n::Locale;

use crate::cli::{LoginArgs, ProfileSetArgs};
use crate::client::{ApiClient, RequestOptions};
use crate::config::instance::{is_insecure_remote_http_url, normalize_server_url, same_server_url};
use crate::config::profiles::{
    derive_profile_name, load_profiles, parse_header_spec, update_profiles, validate_profile_name,
};
use crate::errors::{CliError, CliResult};
use crate::format::format_tabular;
use crate::i18n::{self, CliMsg};
use crate::types::{
    InstanceSource, OutputFormat, ProfileBasicAuth, ProfileConfig, ResolvedInstance, WhoAmIDto,
};

#[allow(clippy::too_many_arguments)]
pub async fn handle_login(
    server_opt: Option<&str>,
    profile_opt: Option<&str>,
    args: &LoginArgs,
    profiles_path: &Path,
    timeout: Duration,
    quiet: bool,
    env: &HashMap<String, String>,
    locale: Locale,
) -> CliResult<()> {
    if args.token.is_some() && args.token_stdin {
        return Err(CliError::usage(
            "CONFLICTING_TOKEN_INPUT",
            CliMsg::ConflictingTokenInput.get(locale),
        ));
    }

    let server_raw = server_opt.ok_or_else(|| {
        CliError::usage("MISSING_SERVER", CliMsg::MissingServerOnLogin.get(locale))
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

    let probe_client =
        ApiClient::new_with_locale(probe_instance.clone(), timeout, quiet, env.clone(), locale)?;
    let info = probe_client.probe_system_info(true).await?;

    if info.auth_mode == "DISABLED" {
        save_logged_in_profile(profiles_path, &profile_name, &url, None, &info.auth_mode)?;
        if !quiet {
            println!(
                "{}",
                i18n::format_saved_profile_auth_disabled(&profile_name, &url, locale)
            );
        }
        return Ok(());
    }

    let mut warned_insecure_http = false;
    if is_insecure_remote_http_url(&url)
        && args.token.is_none()
        && !args.token_stdin
        && io::stdin().is_terminal()
    {
        eprintln!(
            "{}",
            i18n::format_warn_insecure_http_credentials(&url, locale)
        );
        warned_insecure_http = true;
    }

    let token = if let Some(tok) = args.token.as_deref() {
        tok.trim().to_string()
    } else if args.token_stdin || !io::stdin().is_terminal() {
        read_token_from_reader(io::stdin(), locale)?
    } else {
        prompt_token(locale)?
    };

    if token.is_empty() {
        return Err(CliError::usage(
            "EMPTY_TOKEN",
            CliMsg::EmptyToken.get(locale),
        ));
    }
    if !token.starts_with("zql_pat_") {
        return Err(CliError::usage(
            "INVALID_TOKEN_FORMAT",
            CliMsg::InvalidTokenFormat.get(locale),
        ));
    }
    if token.chars().any(|c| c.is_control()) {
        return Err(CliError::usage(
            "INVALID_TOKEN_FORMAT",
            CliMsg::InvalidTokenHeaderChars.get(locale),
        ));
    }

    let authed_instance = ResolvedInstance {
        token: Some(token.clone()),
        ..probe_instance
    };
    let authed_client =
        ApiClient::new_with_locale(authed_instance, timeout, quiet, env.clone(), locale)?;
    authed_client.seed_system_info(info.clone());
    if warned_insecure_http {
        authed_client.mark_insecure_http_warned();
    }
    let whoami: WhoAmIDto = authed_client
        .request_json("/api/auth/whoami", &RequestOptions::get())
        .await?;
    if !whoami.authenticated {
        return Err(CliError::auth(
            "INVALID_ACCESS_TOKEN",
            CliMsg::InvalidAccessToken.get(locale),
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
        println!(
            "{}",
            i18n::format_logged_in_profile(&profile_name, user, whoami.role.as_deref(), locale)
        );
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

#[cfg(windows)]
struct TerminalEchoGuard {
    handle: *mut std::ffi::c_void,
    original_mode: u32,
    disabled: bool,
}

#[cfg(windows)]
impl TerminalEchoGuard {
    fn disable_echo() -> Self {
        const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // (DWORD)-10
        const ENABLE_ECHO_INPUT: u32 = 0x0004;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(nStdHandle: u32) -> *mut std::ffi::c_void;
            fn GetConsoleMode(hConsoleHandle: *mut std::ffi::c_void, lpMode: *mut u32) -> i32;
            fn SetConsoleMode(hConsoleHandle: *mut std::ffi::c_void, dwMode: u32) -> i32;
        }

        if !io::stdin().is_terminal() {
            return Self {
                handle: std::ptr::null_mut(),
                original_mode: 0,
                disabled: false,
            };
        }
        // SAFETY: Standard Win32 Console API calls on the process stdin handle.
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let invalid_handle = std::ptr::without_provenance_mut::<std::ffi::c_void>(usize::MAX);
        if handle.is_null() || handle == invalid_handle {
            return Self {
                handle: std::ptr::null_mut(),
                original_mode: 0,
                disabled: false,
            };
        }
        let mut original_mode: u32 = 0;
        let got_mode = unsafe { GetConsoleMode(handle, &mut original_mode) };
        if got_mode == 0 {
            return Self {
                handle,
                original_mode: 0,
                disabled: false,
            };
        }
        let new_mode = original_mode & !ENABLE_ECHO_INPUT;
        let set_ok = unsafe { SetConsoleMode(handle, new_mode) };
        Self {
            handle,
            original_mode,
            disabled: set_ok != 0,
        }
    }
}

#[cfg(windows)]
impl Drop for TerminalEchoGuard {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetConsoleMode(hConsoleHandle: *mut std::ffi::c_void, dwMode: u32) -> i32;
        }
        if self.disabled && !self.handle.is_null() {
            // SAFETY: Restores the console mode captured in `disable_echo`.
            let _ = unsafe { SetConsoleMode(self.handle, self.original_mode) };
        }
    }
}

fn read_token_from_reader<R: Read>(mut reader: R, locale: Locale) -> CliResult<String> {
    let mut buf = String::new();
    reader.read_to_string(&mut buf).map_err(|err| {
        CliError::usage(
            "STDIN_READ_FAILED",
            i18n::format_stdin_token_read_failed(err, locale),
        )
    })?;
    Ok(buf.trim().to_string())
}

fn prompt_token(locale: Locale) -> CliResult<String> {
    eprint!("{}", CliMsg::PromptPasteToken.get(locale));
    let _ = io::stderr().flush();
    #[cfg(any(unix, windows))]
    let echo_guard = TerminalEchoGuard::disable_echo();
    let mut line = String::new();
    let read_res = io::stdin().read_line(&mut line);
    #[cfg(any(unix, windows))]
    let was_disabled = echo_guard.disabled;
    #[cfg(any(unix, windows))]
    drop(echo_guard);
    #[cfg(any(unix, windows))]
    if was_disabled {
        eprintln!();
    }
    read_res.map_err(|err| {
        CliError::usage(
            "STDIN_READ_FAILED",
            i18n::format_prompt_token_read_failed(err, locale),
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
                CliError::usage("PROFILE_NOT_FOUND", CliMsg::NoActiveProfileToLogout.text())
            })?;
        let profile = cfg.profiles.get_mut(&target).ok_or_else(|| {
            CliError::usage("PROFILE_NOT_FOUND", i18n::format_profile_not_found(&target))
        })?;
        profile.token = None;
        Ok(target)
    })?;

    if !quiet {
        println!("{}", i18n::format_logged_out_profile(&removed_from));
    }
    Ok(())
}

pub fn handle_profile_ls(format: OutputFormat, profiles_path: &Path) -> CliResult<()> {
    let cfg = load_profiles(profiles_path)?;
    if cfg.profiles.is_empty() && format == OutputFormat::Table {
        println!("{}", CliMsg::NoSavedProfiles.text());
        return Ok(());
    }

    let headers = if format == OutputFormat::Table {
        vec![
            CliMsg::ColActive.text().to_string(),
            CliMsg::ColName.text().to_string(),
            CliMsg::ColUrl.text().to_string(),
            CliMsg::ColAuth.text().to_string(),
        ]
    } else {
        vec![
            "Active".to_string(),
            "Name".to_string(),
            "URL".to_string(),
            "Auth".to_string(),
        ]
    };

    let rows: Vec<Vec<Value>> = cfg
        .profiles
        .iter()
        .map(|(name, p)| {
            let active = if cfg.default_profile.as_deref() == Some(name.as_str()) {
                "*"
            } else {
                ""
            };
            let auth = if format == OutputFormat::Table {
                if p.auth_mode.as_deref() == Some("DISABLED") {
                    CliMsg::AuthDisabledLabel.text()
                } else if p.token.is_some() {
                    CliMsg::AuthPatSavedLabel.text()
                } else {
                    CliMsg::AuthNoTokenLabel.text()
                }
            } else if p.auth_mode.as_deref() == Some("DISABLED") {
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
                i18n::format_profile_not_found(name),
            ));
        }
        cfg.default_profile = Some(name.to_string());
        Ok(false)
    })?;

    if !quiet {
        if switched_to_local {
            println!("{}", CliMsg::SwitchedToLocalDesktop.text());
        } else {
            println!("{}", i18n::format_active_profile_set(name));
        }
    }
    Ok(())
}

pub fn handle_profile_rm(name: &str, profiles_path: &Path, quiet: bool) -> CliResult<()> {
    update_profiles(profiles_path, |cfg| {
        if cfg.profiles.remove(name).is_none() {
            return Err(CliError::usage(
                "PROFILE_NOT_FOUND",
                i18n::format_profile_not_found(name),
            ));
        }
        if cfg.default_profile.as_deref() == Some(name) {
            cfg.default_profile = None;
        }
        Ok(())
    })?;

    if !quiet {
        println!("{}", i18n::format_removed_profile(name));
    }
    Ok(())
}

pub fn handle_profile_set(
    args: &ProfileSetArgs,
    profiles_path: &Path,
    quiet: bool,
) -> CliResult<()> {
    handle_profile_set_with_reader(args, profiles_path, quiet, io::stdin())
}

/// Testable core of `handle_profile_set` accepting an injectable reader for `--token-stdin`.
pub fn handle_profile_set_with_reader<R: Read>(
    args: &ProfileSetArgs,
    profiles_path: &Path,
    quiet: bool,
    token_reader: R,
) -> CliResult<()> {
    let locale = zql_core::i18n::current_locale();
    if args.token.is_some() && args.token_stdin {
        return Err(CliError::usage(
            "CONFLICTING_TOKEN_INPUT",
            CliMsg::ConflictingTokenInput.get(locale),
        ));
    }

    let stdin_token = if args.token_stdin {
        let tok = read_token_from_reader(token_reader, locale)?;
        if tok.is_empty() {
            return Err(CliError::usage(
                "EMPTY_TOKEN",
                CliMsg::EmptyToken.get(locale),
            ));
        }
        Some(tok)
    } else {
        None
    };

    let name = validate_profile_name(&args.name)?;
    let (cleared_old_creds, warn_insecure_url) = update_profiles(profiles_path, |cfg| {
        let existed = cfg.profiles.contains_key(&name);
        if !existed {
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
                    i18n::format_profile_not_found_create_hint(&name),
                ));
            }
        }

        let profile = cfg.profiles.get_mut(&name).ok_or_else(|| {
            CliError::usage("PROFILE_NOT_FOUND", i18n::format_profile_not_found(&name))
        })?;

        let mut cleared_old_creds = false;
        if let Some(raw_url) = args.url.as_deref() {
            let normalized = normalize_server_url(raw_url)?;
            if existed && !same_server_url(&profile.url, &normalized) {
                let had_creds = profile.token.is_some()
                    || profile.headers.as_ref().is_some_and(|h| !h.is_empty())
                    || profile.basic_auth.is_some();
                profile.token = None;
                profile.headers = None;
                profile.basic_auth = None;
                profile.auth_mode = None;
                cleared_old_creds = had_creds;
            }
            profile.url = normalized;
        }

        let explicit_token = stdin_token.as_deref().or(args.token.as_deref());
        if let Some(tok) = explicit_token {
            let trimmed = tok.trim();
            if trimmed.is_empty() {
                profile.token = None;
            } else {
                if !trimmed.starts_with("zql_pat_") {
                    return Err(CliError::usage(
                        "INVALID_TOKEN_FORMAT",
                        CliMsg::InvalidTokenFormat.get(locale),
                    ));
                }
                if trimmed.chars().any(|c| c.is_control()) {
                    return Err(CliError::usage(
                        "INVALID_TOKEN_FORMAT",
                        CliMsg::InvalidTokenHeaderChars.get(locale),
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
                    if user.contains(':') || user.chars().any(|c| c.is_control()) {
                        return Err(CliError::usage(
                            "INVALID_BASIC_AUTH",
                            CliMsg::InvalidBasicAuthUsername.get(locale),
                        ));
                    }
                    profile.basic_auth = Some(ProfileBasicAuth {
                        username: user.to_string(),
                        password_env: pass_env.to_string(),
                    });
                }
                _ => {
                    return Err(CliError::usage(
                        "INVALID_BASIC_AUTH",
                        CliMsg::InvalidBasicAuthPair.get(locale),
                    ));
                }
            }
        }

        let warn_url = if is_insecure_remote_http_url(&profile.url)
            && (profile.token.is_some() || profile.basic_auth.is_some())
        {
            Some(profile.url.clone())
        } else {
            None
        };

        Ok((cleared_old_creds, warn_url))
    })?;

    if let Some(url) = warn_insecure_url {
        eprintln!(
            "{}",
            i18n::format_warn_insecure_http_credentials(&url, locale)
        );
    }
    if cleared_old_creds && !quiet {
        eprintln!(
            "{}",
            CliMsg::ProfileUrlChangedCredentialsCleared.get(locale)
        );
    }
    if !quiet {
        println!("{}", i18n::format_updated_profile(&name));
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
