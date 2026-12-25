use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopRuntimeEndpoint {
    pub pid: u32,
    pub port: u16,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredDesktop {
    pub url: String,
    pub pid: u32,
    pub port: u16,
    pub version: Option<String>,
    pub endpoint_file: PathBuf,
}

/// Resolve the OS user home directory from an explicit env map.
pub fn resolve_user_home(env: &HashMap<String, String>) -> Option<PathBuf> {
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Resolve ZQL Desktop home directory (`ZQL_HOME` override or OS default).
pub fn resolve_desktop_home_with(
    os: &str,
    env: &HashMap<String, String>,
    user_home: Option<&Path>,
) -> PathBuf {
    if let Some(override_home) = env
        .get("ZQL_HOME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(override_home);
    }

    let home = user_home
        .map(Path::to_path_buf)
        .or_else(|| resolve_user_home(env))
        .unwrap_or_else(|| PathBuf::from("."));

    match os {
        "macos" => home
            .join("Library")
            .join("Application Support")
            .join("ZQL"),
        "windows" => {
            if let Some(local_app_data) = env
                .get("LOCALAPPDATA")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                PathBuf::from(local_app_data).join("ZQL")
            } else if let Some(user_profile) = env
                .get("USERPROFILE")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                PathBuf::from(user_profile).join("ZQL")
            } else {
                home.join("ZQL")
            }
        }
        _ => {
            if let Some(xdg_data) = env
                .get("XDG_DATA_HOME")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                PathBuf::from(xdg_data).join("zql")
            } else {
                home.join(".local").join("share").join("zql")
            }
        }
    }
}

/// Resolve `<desktopHome>/runtime/cli-endpoint.json`.
pub fn resolve_desktop_runtime_file_with(
    os: &str,
    env: &HashMap<String, String>,
    user_home: Option<&Path>,
) -> PathBuf {
    resolve_desktop_home_with(os, env, user_home)
        .join("runtime")
        .join("cli-endpoint.json")
}

/// Resolve `<desktopHome>/runtime/cli-endpoint.json` for the current host OS and env.
pub fn resolve_desktop_runtime_file(env: &HashMap<String, String>) -> PathBuf {
    resolve_desktop_runtime_file_with(std::env::consts::OS, env, None)
}

/// Check whether a process with `pid` is currently alive.
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let Ok(pid_i32) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: `kill(pid, 0)` does not send a signal; it only checks process existence.
        let rc = unsafe { kill(pid_i32, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM (1 on macOS/Linux) means the process exists, owned by another user.
        std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        const ERROR_ACCESS_DENIED: i32 = 5;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(
                dwDesiredAccess: u32,
                bInheritHandle: i32,
                dwProcessId: u32,
            ) -> *mut std::ffi::c_void;
            fn GetExitCodeProcess(
                hProcess: *mut std::ffi::c_void,
                lpExitCode: *mut u32,
            ) -> i32;
            fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
        }

        // SAFETY: Standard Win32 process-existence query; the opened handle is always closed.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // ERROR_ACCESS_DENIED means the process exists, owned by another/elevated account.
            return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED);
        }
        let mut exit_code: u32 = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        let _ = unsafe { CloseHandle(handle) };
        ok != 0 && exit_code == STILL_ACTIVE
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Discover a running Desktop instance from a specific `cli-endpoint.json` file path.
pub fn discover_desktop_from_file<F>(
    endpoint_file: &Path,
    is_alive: F,
) -> Option<DiscoveredDesktop>
where
    F: Fn(u32) -> bool,
{
    let raw = fs::read_to_string(endpoint_file).ok()?;
    let parsed: DesktopRuntimeEndpoint = serde_json::from_str(&raw).ok()?;
    if parsed.pid == 0 || parsed.port == 0 {
        return None;
    }
    if !is_alive(parsed.pid) {
        return None;
    }
    Some(DiscoveredDesktop {
        url: format!("http://127.0.0.1:{}", parsed.port),
        pid: parsed.pid,
        port: parsed.port,
        version: parsed.version,
        endpoint_file: endpoint_file.to_path_buf(),
    })
}

/// Discover a running local ZQL Desktop instance using the provided env map.
pub fn discover_desktop_instance(env: &HashMap<String, String>) -> Option<DiscoveredDesktop> {
    let endpoint_file = resolve_desktop_runtime_file(env);
    discover_desktop_from_file(&endpoint_file, is_process_alive)
}
