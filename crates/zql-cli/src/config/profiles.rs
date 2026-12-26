use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zql_core::i18n::{Locale, current_locale};

use crate::config::desktop::resolve_user_home;
use crate::errors::{CliError, CliResult};
use crate::i18n;
use crate::types::ProfilesFile;

/// Resolve the profiles JSON path (`ZQL_CONFIG`, or `$XDG_CONFIG_HOME/zql/profiles.json`, or `~/.config/zql/profiles.json`).
pub fn resolve_profiles_path_with(
    env: &HashMap<String, String>,
    user_home: Option<&Path>,
) -> PathBuf {
    if let Some(custom) = env
        .get("ZQL_CONFIG")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(custom);
    }

    if let Some(xdg) = env
        .get("XDG_CONFIG_HOME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(xdg).join("zql").join("profiles.json");
    }

    let home = user_home
        .map(Path::to_path_buf)
        .or_else(|| resolve_user_home(env))
        .unwrap_or_else(|| PathBuf::from("."));

    home.join(".config").join("zql").join("profiles.json")
}

/// Resolve the REPL history file path (`~/.config/zql/history.txt`).
pub fn resolve_history_path_with(
    env: &HashMap<String, String>,
    user_home: Option<&Path>,
) -> PathBuf {
    resolve_profiles_path_with(env, user_home)
        .parent()
        .map(|p| p.join("history.txt"))
        .unwrap_or_else(|| PathBuf::from(".zql_history"))
}

fn profiles_lock_path(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("profiles.json");
    parent.join(format!(".{file_name}.lock"))
}

fn acquire_profiles_exclusive_lock(path: &Path) -> CliResult<File> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        CliError::execution(
            "PROFILE_CONFIG_WRITE_FAILED",
            i18n::format_profile_create_dir_failed(parent.display(), err),
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let lock_path = profiles_lock_path(path);
    let mut open_opts = OpenOptions::new();
    open_opts
        .read(true)
        .write(true)
        .create(true)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let lock_file = open_opts.open(&lock_path).map_err(|err| {
        CliError::execution(
            "PROFILE_CONFIG_LOCK_FAILED",
            i18n::format_profile_lock_failed(lock_path.display(), err),
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));
    }

    lock_file.lock().map_err(|err| {
        CliError::execution(
            "PROFILE_CONFIG_LOCK_FAILED",
            i18n::format_profile_lock_failed(lock_path.display(), err),
        )
    })?;
    Ok(lock_file)
}

fn try_acquire_profiles_shared_lock(path: &Path) -> Option<File> {
    let lock_path = profiles_lock_path(path);
    let file = OpenOptions::new().read(true).open(&lock_path).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

fn load_profiles_unlocked(path: &Path) -> CliResult<ProfilesFile> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            if raw.trim().is_empty() {
                return Ok(ProfilesFile::default());
            }
            serde_json::from_str::<ProfilesFile>(&raw).map_err(|err| {
                CliError::execution(
                    "PROFILE_CONFIG_INVALID",
                    i18n::format_profile_parse_failed(path.display(), err),
                )
            })
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(ProfilesFile::default()),
        Err(err) => Err(CliError::execution(
            "PROFILE_CONFIG_READ_FAILED",
            i18n::format_profile_read_failed(path.display(), err),
        )),
    }
}

fn save_profiles_unlocked(path: &Path, profiles: &ProfilesFile) -> CliResult<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        CliError::execution(
            "PROFILE_CONFIG_WRITE_FAILED",
            i18n::format_profile_create_dir_failed(parent.display(), err),
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let serialized = serde_json::to_string_pretty(profiles).map_err(|err| {
        CliError::execution(
            "PROFILE_CONFIG_SERIALIZE_FAILED",
            i18n::format_profile_serialize_failed(err),
        )
    })? + "\n";

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("profiles.json");
    let temp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_res = (|| -> std::io::Result<()> {
        let mut open_opts = OpenOptions::new();
        open_opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open_opts.mode(0o600);
        }
        let mut f = open_opts.open(&temp_path)?;
        f.write_all(serialized.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(CliError::execution(
            "PROFILE_CONFIG_WRITE_FAILED",
            i18n::format_profile_write_failed(path.display(), err),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

/// Load `profiles.json` under a shared cross-process lock (when a lock file exists).
/// Returns an empty `ProfilesFile` if the file does not yet exist.
pub fn load_profiles(path: &Path) -> CliResult<ProfilesFile> {
    let _shared_lock = try_acquire_profiles_shared_lock(path);
    load_profiles_unlocked(path)
}

/// Atomically persist `profiles.json` under an exclusive cross-process file lock
/// with restrictive Unix permissions (`0700` dir, `0600` file).
pub fn save_profiles(path: &Path, profiles: &ProfilesFile) -> CliResult<()> {
    let _lock = acquire_profiles_exclusive_lock(path)?;
    save_profiles_unlocked(path, profiles)
}

/// Load, mutate, and atomically save `profiles.json` under a single exclusive cross-process lock,
/// preventing lost updates across concurrent CLI invocations or threads.
pub fn update_profiles<T, F>(path: &Path, mutate: F) -> CliResult<T>
where
    F: FnOnce(&mut ProfilesFile) -> CliResult<T>,
{
    let _lock = acquire_profiles_exclusive_lock(path)?;
    let mut data = load_profiles_unlocked(path)?;
    let out = mutate(&mut data)?;
    save_profiles_unlocked(path, &data)?;
    Ok(out)
}

/// Expand `env:VAR_NAME` header values using the supplied environment map.
/// Returns an explicit error if the referenced environment variable is missing or empty.
pub fn expand_header_value(raw: &str, env: &HashMap<String, String>) -> CliResult<String> {
    expand_header_value_for(raw, env, current_locale())
}

/// Locale-explicit variant of [`expand_header_value`] for async callers.
pub fn expand_header_value_for(
    raw: &str,
    env: &HashMap<String, String>,
    locale: Locale,
) -> CliResult<String> {
    if let Some(rest) = raw.strip_prefix("env:") {
        let var_name = rest.trim();
        if var_name.is_empty() {
            return Err(CliError::usage(
                "INVALID_ENV_VAR",
                i18n::format_empty_env_var_header(raw, locale),
            ));
        }
        return env
            .get(var_name)
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or_else(|| {
                CliError::usage(
                    "MISSING_ENV_VAR",
                    i18n::format_missing_env_var_header(var_name, raw, locale),
                )
            });
    }
    Ok(raw.to_string())
}

/// Validate a profile name (`[A-Za-z0-9._-]{1,64}`).
pub fn validate_profile_name(raw: &str) -> CliResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(CliError::usage(
            "INVALID_PROFILE_NAME",
            i18n::format_invalid_profile_name(raw),
        ));
    }
    Ok(trimmed.to_string())
}

/// Derive a default profile name from a server URL's hostname.
pub fn derive_profile_name(url: &str) -> String {
    if let Ok(parsed) = reqwest::Url::parse(url)
        && let Some(host) = parsed.host_str()
    {
        let sanitized: String = host
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .take(48)
            .collect();
        if !sanitized.is_empty() {
            return sanitized;
        }
    }
    "default".to_string()
}

/// Parse a `Key=Value` or `Key: Value` header specification.
pub fn parse_header_spec(raw: &str) -> CliResult<(String, String)> {
    let split = if let Some(idx) = raw.find('=') {
        // If a colon appears before '=' and looks like `Header-Name: value`, prefer ':'
        if let Some(colon) = raw.find(':')
            && colon < idx
            && !raw[..colon].contains(' ')
        {
            Some(colon)
        } else {
            Some(idx)
        }
    } else {
        raw.find(':')
    };

    let Some(idx) = split else {
        return Err(CliError::usage(
            "INVALID_HEADER",
            i18n::format_invalid_header_spec(raw),
        ));
    };

    let key = raw[..idx].trim();
    let val = raw[idx + 1..].trim();
    if key.is_empty() {
        return Err(CliError::usage(
            "INVALID_HEADER",
            i18n::format_empty_header_name(raw),
        ));
    }
    Ok((key.to_string(), val.to_string()))
}
