//! Built-in software updater for ZQL:
//! - Queries GitHub Releases API (`https://api.github.com/repos/tanner-sh/ZQL/releases/latest`)
//!   by default, with optional `ZQL_UPDATE_URL` override (custom HTTPS feed or `off`/`0` to disable).
//! - Parses semantic version tags, release notes, platform installer assets, and `SHA256SUMS.txt`.
//! - Streams downloads with cancellation & progress reporting, enforces HTTPS-only redirects,
//!   and verifies SHA-256 digests before marking a package ready to install.
//! - On macOS when running inside a writable `.app` bundle with a verified `.zip` release asset,
//!   extracts and `codesign --verify --strict`-validates the new `ZQL.app` before spawning a
//!   detached atomic swap & relaunch helper (always gated by `WorkbenchRootView`'s quit guard).
//! - On non-bundle runs, `.dmg` downloads, or Windows/Linux, opens the downloaded verified package
//!   in the OS handler or opens the GitHub Release page in the browser.

use crate::i18n::{self, AppMsg};
use gpui_kit::{App, Entity, Window};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use zql_core::i18n::{Locale, current_locale};
use zql_ui_shell::{AppState, AppUpdateState, UpdateAssetInfo, UpdateReleaseInfo};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_UPDATE_URL: &str = "https://api.github.com/repos/tanner-sh/ZQL/releases/latest";

const MAX_RELEASE_JSON_BYTES: usize = 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;
const MAX_UPDATE_ASSET_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RELEASE_NOTES_CHARS: usize = 1200;

#[derive(Debug, Deserialize)]
struct ReleasePayload {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAssetPayload>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ReleaseAssetPayload {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Resolve the active update check URL from `ZQL_UPDATE_URL`:
/// - unset / blank → official GitHub Releases API (`DEFAULT_UPDATE_URL`);
/// - `"off"` / `"disabled"` / `"none"` / `"0"` / `"false"` → `None` (network checks disabled);
/// - any other non-empty value → custom HTTPS feed URL.
pub fn resolve_update_endpoint(raw_env: Option<&str>) -> Option<String> {
    let Some(raw) = raw_env else {
        return Some(DEFAULT_UPDATE_URL.to_string());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(DEFAULT_UPDATE_URL.to_string());
    }
    if matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "off" | "none" | "disabled" | "false"
    ) {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn parse_semver(s: &str) -> Option<[u64; 3]> {
    let clean = s
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let output = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(output)
}

pub fn is_valid_https_url(raw: &str) -> bool {
    reqwest::Url::parse(raw).is_ok_and(|u| {
        u.scheme() == "https" && u.has_host() && u.username().is_empty() && u.password().is_none()
    })
}

fn safe_https_redirect_policy(max_hops: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= max_hops {
            return attempt.stop();
        }
        let target = attempt.url();
        if target.scheme() == "https"
            && target.has_host()
            && target.username().is_empty()
            && target.password().is_none()
        {
            attempt.follow()
        } else {
            attempt.error("blocked non-HTTPS or credentialed redirect")
        }
    })
}

fn sanitize_release_notes(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut collapsed = String::with_capacity(trimmed.len().min(MAX_RELEASE_NOTES_CHARS + 16));
    let mut blank_streak = 0usize;
    for line in trimmed.lines() {
        let l = line.trim_end();
        if l.is_empty() {
            blank_streak += 1;
            if blank_streak <= 1 && !collapsed.is_empty() {
                collapsed.push('\n');
            }
        } else {
            blank_streak = 0;
            if !collapsed.is_empty() {
                collapsed.push('\n');
            }
            collapsed.push_str(l);
        }
        if collapsed.chars().count() >= MAX_RELEASE_NOTES_CHARS {
            break;
        }
    }
    if collapsed.chars().count() > MAX_RELEASE_NOTES_CHARS {
        let truncated: String = collapsed.chars().take(MAX_RELEASE_NOTES_CHARS).collect();
        format!("{}…", truncated.trim_end())
    } else {
        collapsed
    }
}

fn is_checksums_filename(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "sha256sums.txt" || lower == "sha256sums"
}

fn find_checksums_url(assets: &[ReleaseAssetPayload]) -> Option<String> {
    assets
        .iter()
        .find(|a| is_checksums_filename(&a.name) && is_valid_https_url(&a.browser_download_url))
        .map(|a| a.browser_download_url.clone())
}

fn matches_any_token(haystack_lower: &str, tokens: &[&str]) -> bool {
    tokens.iter().any(|t| haystack_lower.contains(t))
}

pub(crate) fn select_platform_asset(
    assets: &[ReleaseAssetPayload],
    os: &str,
    arch: &str,
    can_auto_replace_macos_app: bool,
) -> Option<UpdateAssetInfo> {
    let os_tokens: &[&str] = match os {
        "macos" => &["macos", "darwin", "osx"],
        "windows" => &["windows", "win64", "win32", "-win-"],
        "linux" => &["linux"],
        _ => return None,
    };
    let arch_tokens: &[&str] = match arch {
        "aarch64" => &["arm64", "aarch64"],
        "x86_64" => &["x64", "x86_64", "amd64"],
        _ => return None,
    };

    let candidates: Vec<&ReleaseAssetPayload> = assets
        .iter()
        .filter(|a| {
            let lower = a.name.to_ascii_lowercase();
            !is_checksums_filename(&lower)
                && !lower.ends_with(".sha256")
                && !lower.ends_with(".sig")
                && !lower.ends_with(".asc")
                && is_valid_https_url(&a.browser_download_url)
                && matches_any_token(&lower, os_tokens)
                && matches_any_token(&lower, arch_tokens)
        })
        .collect();

    let pick_by_exts = |exts: &[&str]| -> Option<&ReleaseAssetPayload> {
        for ext in exts {
            if let Some(found) = candidates
                .iter()
                .copied()
                .find(|a| a.name.to_ascii_lowercase().ends_with(ext))
            {
                return Some(found);
            }
        }
        None
    };

    let (chosen, can_auto_replace) = match os {
        "macos" => {
            if can_auto_replace_macos_app {
                if let Some(zip_asset) = pick_by_exts(&[".zip"]) {
                    (zip_asset, true)
                } else {
                    (pick_by_exts(&[".dmg"])?, false)
                }
            } else {
                (pick_by_exts(&[".dmg", ".zip"])?, false)
            }
        }
        "windows" => (pick_by_exts(&[".msi", ".exe", ".zip"])?, false),
        "linux" => (
            pick_by_exts(&[".appimage", ".deb", ".rpm", ".tar.gz", ".tgz"])?,
            false,
        ),
        _ => return None,
    };

    Some(UpdateAssetInfo {
        name: chosen.name.clone(),
        download_url: chosen.browser_download_url.clone(),
        size_bytes: chosen.size,
        can_auto_replace,
    })
}

/// Detect whether the currently running binary resides inside a writable macOS `.app` bundle
/// (e.g., `/Applications/ZQL.app/Contents/MacOS/zql-app`) and not on a read-only DMG or
/// App Translocation mount.
#[cfg(target_os = "macos")]
pub fn detect_writable_macos_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle_dir = contents_dir.parent()?;
    let bundle_name = bundle_dir.file_name().and_then(|n| n.to_str())?;
    if !bundle_name.ends_with(".app") {
        return None;
    }
    let bundle_str = bundle_dir.to_string_lossy();
    if bundle_str.contains("/AppTranslocation/") || bundle_str.starts_with("/Volumes/") {
        return None;
    }
    let parent_dir = bundle_dir.parent()?;
    let probe = parent_dir.join(format!(".zql-update-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Some(bundle_dir.to_path_buf())
        }
        Err(_) => None,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn detect_writable_macos_app_bundle() -> Option<PathBuf> {
    None
}

fn parse_release_for(
    response: &[u8],
    current: &str,
    os: &str,
    arch: &str,
    can_auto_replace_macos_app: bool,
    locale: Locale,
) -> Result<Option<UpdateReleaseInfo>, String> {
    let release: ReleasePayload =
        serde_json::from_slice(response).map_err(|_| AppMsg::UpdateParseFailed.get(locale))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let latest =
        parse_semver(&release.tag_name).ok_or(AppMsg::UpdateInvalidReleaseVersion.get(locale))?;
    let current_ver =
        parse_semver(current).ok_or(AppMsg::UpdateInvalidCurrentVersion.get(locale))?;
    if latest <= current_ver {
        return Ok(None);
    }
    if !is_valid_https_url(&release.html_url) {
        return Err(AppMsg::UpdateInvalidDownloadUrl.get(locale).into());
    }
    let checksums_url = find_checksums_url(&release.assets);
    let mut asset = select_platform_asset(&release.assets, os, arch, can_auto_replace_macos_app);
    // Security invariant: in-place macOS `.app` replacement requires a verified `SHA256SUMS.txt`.
    if checksums_url.is_none()
        && let Some(ref mut a) = asset
    {
        a.can_auto_replace = false;
    }
    let version = format!("{}.{}.{}", latest[0], latest[1], latest[2]);
    Ok(Some(UpdateReleaseInfo {
        tag_name: release.tag_name,
        version,
        html_url: release.html_url,
        published_at: release.published_at,
        release_notes: sanitize_release_notes(release.body.as_deref()),
        asset,
        checksums_url,
    }))
}

pub fn parse_sha256sums_for_file(content: &str, filename: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let entry_name = rest
            .trim_start_matches('*')
            .trim_start_matches("./")
            .trim_start_matches(".\\");
        let base = Path::new(entry_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(entry_name);
        if base == filename {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[allow(dead_code)]
pub fn compute_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn sanitize_path_segment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

async fn fetch_latest_release(
    endpoint: &str,
    can_auto_replace_macos_app: bool,
    locale: Locale,
) -> Result<Option<UpdateReleaseInfo>, String> {
    if !is_valid_https_url(endpoint) {
        return Err(AppMsg::UpdateInvalidEndpoint.get(locale).into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(safe_https_redirect_policy(3))
        .user_agent(concat!("ZQL/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| AppMsg::UpdateInitRequestFailed.get(locale))?;
    let mut response = client
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|_| AppMsg::UpdateConnectFailed.get(locale))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(AppMsg::UpdateNoReleasePublished.get(locale).into());
    }
    if response.status() == reqwest::StatusCode::FORBIDDEN
        || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err(AppMsg::UpdateRateLimited.get(locale).into());
    }
    if !response.status().is_success() {
        return Err(i18n::format_update_http_status(response.status(), locale));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| AppMsg::UpdateIncompleteResponse.get(locale))?
    {
        if body.len() + chunk.len() > MAX_RELEASE_JSON_BYTES {
            return Err(AppMsg::UpdatePayloadTooLarge.get(locale).into());
        }
        body.extend_from_slice(&chunk);
    }
    parse_release_for(
        &body,
        CURRENT_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        can_auto_replace_macos_app,
        locale,
    )
}

async fn fetch_text_bounded(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    locale: Locale,
) -> Result<String, String> {
    if !is_valid_https_url(url) {
        return Err(AppMsg::UpdateChecksumFetchFailed.get(locale).into());
    }
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|_| AppMsg::UpdateChecksumFetchFailed.get(locale))?;
    if !resp.status().is_success() {
        return Err(AppMsg::UpdateChecksumFetchFailed.get(locale).into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| AppMsg::UpdateChecksumFetchFailed.get(locale))?
    {
        if bytes.len() + chunk.len() > max_bytes {
            return Err(AppMsg::UpdateChecksumFetchFailed.get(locale).into());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| AppMsg::UpdateChecksumFetchFailed.get(locale).into())
}

/// Returns `true` when an update check should proceed: manual requests always run,
/// while automatic startup checks honor the user's `auto_check_updates` preference (P2-9).
pub fn should_run_update_check(manual: bool, auto_check_updates: bool) -> bool {
    manual || auto_check_updates
}

/// Spawn a non-blocking update check and reflect progress & result into [`AppState::app_update`].
pub fn check_updates_into_state(
    app_state: Entity<AppState>,
    tokio_rt: Arc<Runtime>,
    manual: bool,
    auto_check_updates: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if !should_run_update_check(manual, auto_check_updates) {
        return;
    }
    // Avoid overlapping an active download / verification / installation.
    let busy = matches!(
        app_state.read(cx).app_update,
        AppUpdateState::Checking
            | AppUpdateState::Downloading { .. }
            | AppUpdateState::Verifying { .. }
            | AppUpdateState::Installing { .. }
    );
    if busy {
        return;
    }

    let locale = app_state.read(cx).locale();
    let raw_env = std::env::var("ZQL_UPDATE_URL").ok();
    let Some(endpoint) = resolve_update_endpoint(raw_env.as_deref()) else {
        if manual {
            app_state.update(cx, |s, cx| {
                s.set_app_update(
                    AppUpdateState::Error {
                        message: AppMsg::UpdateSourceUnconfigured.get(locale).to_string(),
                        release: None,
                    },
                    cx,
                );
            });
        }
        return;
    };

    if manual {
        app_state.update(cx, |s, cx| {
            s.set_app_update(AppUpdateState::Checking, cx);
        });
    }

    let worker = tokio_rt.spawn(async move {
        if !manual {
            // Delay silent startup checks slightly so cold-boot rendering stays unobstructed.
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let can_auto_replace = detect_writable_macos_app_bundle().is_some();
        fetch_latest_release(&endpoint, can_auto_replace, locale).await
    });

    let state_weak = app_state.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = worker
                .await
                .unwrap_or_else(|_| Err(AppMsg::UpdateCheckFailed.get(current_locale()).into()));
            let _ = state_weak.update(cx, |s, cx| {
                match result {
                    Ok(Some(release)) => {
                        s.set_app_update(AppUpdateState::Available(release), cx);
                    }
                    Ok(None) => {
                        if manual {
                            s.set_app_update(
                                AppUpdateState::UpToDate {
                                    checked_version: CURRENT_VERSION.to_string(),
                                },
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        if manual {
                            s.set_app_update(
                                AppUpdateState::Error {
                                    message: err,
                                    release: None,
                                },
                                cx,
                            );
                        }
                    }
                }
            });
        })
        .detach();
}

/// Download the matched release asset into `<updates_dir>/<version>/<asset>`, stream progress to
/// [`AppState::app_update`], and verify SHA-256 against `SHA256SUMS.txt` when present.
pub fn start_download_update(
    app_state: Entity<AppState>,
    updates_dir: PathBuf,
    tokio_rt: Arc<Runtime>,
    cancel_token: CancellationToken,
    window: &mut Window,
    cx: &mut App,
) {
    let locale = app_state.read(cx).locale();
    let Some(release) = app_state.read(cx).app_update.release().cloned() else {
        return;
    };
    let Some(asset) = release.asset.clone() else {
        app_state.update(cx, |s, cx| {
            s.set_app_update(
                AppUpdateState::Error {
                    message: AppMsg::UpdateNoMatchingAsset.get(locale).to_string(),
                    release: Some(release),
                },
                cx,
            );
        });
        return;
    };
    if !is_valid_https_url(&asset.download_url) {
        app_state.update(cx, |s, cx| {
            s.set_app_update(
                AppUpdateState::Error {
                    message: AppMsg::UpdateInvalidDownloadUrl.get(locale).to_string(),
                    release: Some(release),
                },
                cx,
            );
        });
        return;
    }

    let initial_total = asset.size_bytes;
    app_state.update(cx, |s, cx| {
        s.set_app_update(
            AppUpdateState::Downloading {
                release: release.clone(),
                downloaded_bytes: 0,
                total_bytes: initial_total,
            },
            cx,
        );
    });

    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel::<AppUpdateState>();
    let release_for_task = release.clone();
    let cancel_for_task = cancel_token.clone();

    let worker = tokio_rt.spawn(async move {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .redirect(safe_https_redirect_policy(5))
            .user_agent(concat!("ZQL/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| AppMsg::UpdateInitRequestFailed.get(locale).to_string())?;

        // Prepare isolated version directory
        let ver_dir = updates_dir.join(sanitize_path_segment(&release_for_task.version));
        fs::create_dir_all(&ver_dir).map_err(|e| i18n::format_update_io_error(e, locale))?;
        let safe_name = Path::new(&asset.name)
            .file_name()
            .and_then(|n| n.to_str())
            .map(sanitize_path_segment)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "zql-update.pkg".to_string());
        let final_path = ver_dir.join(&safe_name);
        let part_path = ver_dir.join(format!("{safe_name}.part"));
        let _ = fs::remove_file(&part_path);

        let mut response = tokio::select! {
            _ = cancel_for_task.cancelled() => {
                return Err(AppMsg::UpdateDownloadCancelled.get(locale).to_string());
            }
            res = client.get(&asset.download_url).send() => {
                res.map_err(|_| AppMsg::UpdateConnectFailed.get(locale).to_string())?
            }
        };
        if !response.status().is_success() {
            return Err(i18n::format_update_http_status(response.status(), locale));
        }

        let total_bytes = response.content_length().or(asset.size_bytes);
        if total_bytes.is_some_and(|n| n > MAX_UPDATE_ASSET_BYTES) {
            return Err(AppMsg::UpdateDownloadTooLarge.get(locale).to_string());
        }

        let mut file =
            File::create(&part_path).map_err(|e| i18n::format_update_io_error(e, locale))?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_emit = Instant::now();

        loop {
            let chunk_opt = tokio::select! {
                _ = cancel_for_task.cancelled() => {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    return Err(AppMsg::UpdateDownloadCancelled.get(locale).to_string());
                }
                res = response.chunk() => {
                    res.map_err(|_| {
                        let _ = fs::remove_file(&part_path);
                        AppMsg::UpdateIncompleteResponse.get(locale).to_string()
                    })?
                }
            };
            let Some(chunk) = chunk_opt else {
                break;
            };
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_UPDATE_ASSET_BYTES {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(AppMsg::UpdateDownloadTooLarge.get(locale).to_string());
            }
            file.write_all(&chunk).map_err(|e| {
                let _ = fs::remove_file(&part_path);
                i18n::format_update_io_error(e, locale)
            })?;
            hasher.update(&chunk);

            if last_emit.elapsed() >= Duration::from_millis(120) {
                last_emit = Instant::now();
                let _ = progress_tx.send(AppUpdateState::Downloading {
                    release: release_for_task.clone(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                });
            }
        }
        file.flush().map_err(|e| {
            let _ = fs::remove_file(&part_path);
            i18n::format_update_io_error(e, locale)
        })?;
        drop(file);

        let _ = progress_tx.send(AppUpdateState::Verifying {
            release: release_for_task.clone(),
        });

        let actual_sha256 = hex_lower(&hasher.finalize());
        let verified_sha256 = if let Some(ref sums_url) = release_for_task.checksums_url {
            let sums_text = tokio::select! {
                _ = cancel_for_task.cancelled() => {
                    let _ = fs::remove_file(&part_path);
                    return Err(AppMsg::UpdateDownloadCancelled.get(locale).to_string());
                }
                res = fetch_text_bounded(&client, sums_url, MAX_CHECKSUMS_BYTES, locale) => {
                    match res {
                        Ok(txt) => txt,
                        Err(e) => {
                            let _ = fs::remove_file(&part_path);
                            return Err(e);
                        }
                    }
                }
            };
            let Some(expected) = parse_sha256sums_for_file(&sums_text, &asset.name) else {
                let _ = fs::remove_file(&part_path);
                return Err(AppMsg::UpdateChecksumMissing.get(locale).to_string());
            };
            if expected != actual_sha256 {
                let _ = fs::remove_file(&part_path);
                return Err(AppMsg::UpdateChecksumMismatch.get(locale).to_string());
            }
            Some(actual_sha256)
        } else {
            None
        };

        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        fs::rename(&part_path, &final_path).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            i18n::format_update_io_error(e, locale)
        })?;

        let can_auto_replace = asset.can_auto_replace
            && verified_sha256.is_some()
            && detect_writable_macos_app_bundle().is_some();

        Ok::<AppUpdateState, String>(AppUpdateState::ReadyToInstall {
            release: release_for_task,
            installer_path: final_path,
            verified_sha256,
            can_auto_replace,
        })
    });

    let state_weak = app_state.downgrade();
    window
        .spawn(cx, async move |cx| {
            while let Some(next_state) = progress_rx.recv().await {
                if state_weak
                    .update(cx, |s, cx| s.set_app_update(next_state, cx))
                    .is_err()
                {
                    break;
                }
            }
            let final_res = worker
                .await
                .unwrap_or_else(|_| Err(AppMsg::UpdateCheckFailed.get(current_locale()).into()));
            let _ = state_weak.update(cx, |s, cx| match final_res {
                Ok(ready_state) => s.set_app_update(ready_state, cx),
                Err(err) => {
                    if cancel_token.is_cancelled() {
                        s.set_app_update(AppUpdateState::Available(release), cx);
                    } else {
                        s.set_app_update(
                            AppUpdateState::Error {
                                message: err,
                                release: Some(release),
                            },
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
}

/// Open a downloaded non-auto-replace installer (e.g., `.dmg` on macOS, `.msi`/`.exe` on Windows,
/// or reveal its containing folder on Linux) without blocking the UI thread.
pub fn open_downloaded_installer(path: &Path, locale: Locale) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("explorer");
        c.arg(format!("/select,{}", path.display()));
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = {
        let target = path.parent().unwrap_or(path);
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| i18n::format_update_launch_installer_failed(e, locale))
}

/// Stage and validate a downloaded macOS `.zip` update bundle, then spawn a detached swap helper
/// that waits for the current process to exit, atomically replaces the running `ZQL.app`, and
/// relaunches the new version.
#[cfg(target_os = "macos")]
pub fn stage_and_spawn_macos_app_replace(
    zip_path: &Path,
    expected_sha256: &str,
    locale: Locale,
) -> Result<(), String> {
    let target_bundle = detect_writable_macos_app_bundle()
        .ok_or_else(|| AppMsg::UpdateExtractFailed.get(locale).to_string())?;
    let actual_sha256 =
        compute_file_sha256(zip_path).map_err(|e| i18n::format_update_io_error(e, locale))?;
    if actual_sha256 != expected_sha256.to_ascii_lowercase() {
        return Err(AppMsg::UpdateChecksumMismatch.get(locale).to_string());
    }

    let parent_dir = zip_path
        .parent()
        .ok_or_else(|| AppMsg::UpdateExtractFailed.get(locale).to_string())?;
    let stage_dir = parent_dir.join(format!("stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| i18n::format_update_io_error(e, locale))?;

    let extract_status = Command::new("ditto")
        .arg("-x")
        .arg("-k")
        .arg(zip_path)
        .arg(&stage_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| AppMsg::UpdateExtractFailed.get(locale).to_string())?;
    if !extract_status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(AppMsg::UpdateExtractFailed.get(locale).to_string());
    }

    let staged_app = stage_dir.join("ZQL.app");
    let staged_exe = staged_app.join("Contents/MacOS/zql-app");
    if !staged_app.is_dir() || !staged_exe.is_file() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(AppMsg::UpdateBundleInvalid.get(locale).to_string());
    }

    let verify_status = Command::new("codesign")
        .arg("--verify")
        .arg("--strict")
        .arg(&staged_app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| AppMsg::UpdateCodesignInvalid.get(locale).to_string())?;
    if !verify_status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(AppMsg::UpdateCodesignInvalid.get(locale).to_string());
    }

    // All paths are passed strictly as positional shell arguments ($1..$4), never interpolated.
    const SWAP_SCRIPT: &str = r#"
PID="$1"
TARGET="$2"
STAGED="$3"
STAGE_DIR="$4"
BACKUP="${TARGET}.zql-backup.$$"
i=0
while kill -0 "$PID" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -ge 150 ]; then
    exit 1
  fi
  sleep 0.2
done
rm -rf "$BACKUP"
if mv "$TARGET" "$BACKUP"; then
  if mv "$STAGED" "$TARGET"; then
    rm -rf "$BACKUP" "$STAGE_DIR"
    open -n "$TARGET"
    exit 0
  else
    mv "$BACKUP" "$TARGET" || true
    rm -rf "$STAGE_DIR"
    exit 1
  fi
fi
rm -rf "$STAGE_DIR"
exit 1
"#;

    Command::new("/bin/sh")
        .arg("-c")
        .arg(SWAP_SCRIPT)
        .arg("zql-updater")
        .arg(std::process::id().to_string())
        .arg(&target_bundle)
        .arg(&staged_app)
        .arg(&stage_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| i18n::format_update_launch_installer_failed(e, locale))?;

    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn stage_and_spawn_macos_app_replace(
    _zip_path: &Path,
    _expected_sha256: &str,
    locale: Locale,
) -> Result<(), String> {
    Err(AppMsg::UpdateExtractFailed.get(locale).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn resolves_default_override_and_disabled_update_endpoints() {
        assert_eq!(
            resolve_update_endpoint(None).as_deref(),
            Some(DEFAULT_UPDATE_URL)
        );
        assert_eq!(
            resolve_update_endpoint(Some("   ")).as_deref(),
            Some(DEFAULT_UPDATE_URL)
        );
        for off in ["0", "off", "OFF", "none", "disabled", "false"] {
            assert_eq!(resolve_update_endpoint(Some(off)), None, "off={off}");
        }
        assert_eq!(
            resolve_update_endpoint(Some(" https://mirror.example.org/latest.json ")).as_deref(),
            Some("https://mirror.example.org/latest.json")
        );
    }

    #[test]
    fn checks_numeric_releases_assets_and_limits_browser_links() {
        let payload = |tag: &str, url: &str, draft: bool, pre: bool, with_sums: bool| {
            let mut assets = vec![
                serde_json::json!({
                    "name": format!("ZQL-{}-macos-arm64.dmg", tag.trim_start_matches('v')),
                    "browser_download_url": "https://github.com/tanner-sh/ZQL/releases/download/v0.2.0/ZQL-0.2.0-macos-arm64.dmg",
                    "size": 28_000_000u64
                }),
                serde_json::json!({
                    "name": format!("ZQL-{}-macos-arm64.zip", tag.trim_start_matches('v')),
                    "browser_download_url": "https://github.com/tanner-sh/ZQL/releases/download/v0.2.0/ZQL-0.2.0-macos-arm64.zip",
                    "size": 27_500_000u64
                }),
            ];
            if with_sums {
                assets.push(serde_json::json!({
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/tanner-sh/ZQL/releases/download/v0.2.0/SHA256SUMS.txt",
                    "size": 192u64
                }));
            }
            serde_json::to_vec(&serde_json::json!({
                "tag_name": tag,
                "html_url": url,
                "draft": draft,
                "prerelease": pre,
                "published_at": "2026-12-29T10:00:00Z",
                "body": "## What's New\r\n\r\n\r\n- Built-in updater",
                "assets": assets
            }))
            .unwrap()
        };

        let good = "https://github.com/tanner-sh/ZQL/releases/tag/v0.2.0";

        // macOS writable .app prefers .zip with auto-replace enabled when SHA256SUMS.txt is present
        let info = parse_release_for(
            &payload("v0.2.0", good, false, false, true),
            "0.1.0",
            "macos",
            "aarch64",
            true,
            Locale::ZhCn,
        )
        .unwrap()
        .expect("newer release");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.release_notes, "## What's New\n\n- Built-in updater");
        assert!(info.checksums_url.is_some());
        let asset = info.asset.expect("matched asset");
        assert!(asset.name.ends_with(".zip"));
        assert!(asset.can_auto_replace);

        // Without SHA256SUMS.txt, auto-replace must be disabled
        let info_no_sums = parse_release_for(
            &payload("v0.2.0", good, false, false, false),
            "0.1.0",
            "macos",
            "aarch64",
            true,
            Locale::ZhCn,
        )
        .unwrap()
        .expect("newer release");
        assert!(!info_no_sums.asset.unwrap().can_auto_replace);

        // Non-bundle macOS prefers .dmg
        let info_dmg = parse_release_for(
            &payload("v0.2.0", good, false, false, true),
            "0.1.0",
            "macos",
            "aarch64",
            false,
            Locale::En,
        )
        .unwrap()
        .expect("newer release");
        assert!(info_dmg.asset.as_ref().unwrap().name.ends_with(".dmg"));
        assert!(!info_dmg.asset.unwrap().can_auto_replace);

        // Equal / draft / prerelease return None
        for (tag, draft, pre) in [
            ("v0.1.0", false, false),
            ("0.2.0", true, false),
            ("0.2.0-rc.1", false, true),
        ] {
            assert!(
                parse_release_for(
                    &payload(tag, good, draft, pre, true),
                    "0.1.0",
                    "macos",
                    "aarch64",
                    false,
                    Locale::ZhCn,
                )
                .unwrap()
                .is_none()
            );
        }

        // Invalid download page URLs rejected
        for url in [
            "file:///tmp/foo",
            "http://example.org",
            "https://user@example.org/",
        ] {
            assert!(
                parse_release_for(
                    &payload("v2.0.0", url, false, false, true),
                    "0.1.0",
                    "macos",
                    "aarch64",
                    false,
                    Locale::En,
                )
                .is_err()
            );
        }
        assert!(parse_release_for(b"{}", "0.1.0", "macos", "aarch64", false, Locale::En).is_err());

        // Verify trilingual error formatting & English zero-CJK invariant
        for &loc in Locale::ALL {
            let err_parse =
                parse_release_for(b"{}", "0.1.0", "macos", "aarch64", false, loc).unwrap_err();
            let err_url = parse_release_for(
                &payload("v2.0.0", "http://example.org", false, false, true),
                "0.1.0",
                "macos",
                "aarch64",
                false,
                loc,
            )
            .unwrap_err();
            assert!(!err_parse.is_empty());
            assert!(!err_url.is_empty());
            if loc == Locale::En {
                assert!(!contains_cjk(&err_parse), "{err_parse}");
                assert!(!contains_cjk(&err_url), "{err_url}");
            }
        }
    }

    #[test]
    fn parses_sha256sums_lines_and_computes_file_digest() {
        let digest_dmg = "a".repeat(64);
        let digest_zip = "B".repeat(64);
        let manifest = format!(
            "# generated\n{digest_dmg}  ZQL-0.1.0-macos-arm64.dmg\n{digest_zip} *./ZQL-0.1.0-macos-arm64.zip\nbadhash  other.zip\n"
        );
        assert_eq!(
            parse_sha256sums_for_file(&manifest, "ZQL-0.1.0-macos-arm64.dmg").as_deref(),
            Some(digest_dmg.as_str())
        );
        assert_eq!(
            parse_sha256sums_for_file(&manifest, "ZQL-0.1.0-macos-arm64.zip").as_deref(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(parse_sha256sums_for_file(&manifest, "other.zip"), None);
        assert_eq!(parse_sha256sums_for_file(&manifest, "missing.zip"), None);

        let tmp = std::env::temp_dir().join(format!("zql-upd-sha-{}.bin", std::process::id()));
        fs::write(&tmp, b"zql-update-payload").unwrap();
        let got = compute_file_sha256(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(got.len(), 64);
        assert_eq!(
            got,
            hex_lower(&Sha256::digest(b"zql-update-payload"))
        );
    }

    #[test]
    fn sanitizes_long_multibyte_release_notes_without_panicking() {
        let long_cn = "新增功能说明。".repeat(300);
        let clean = sanitize_release_notes(Some(&long_cn));
        assert!(clean.ends_with('…'));
        assert!(clean.chars().count() <= MAX_RELEASE_NOTES_CHARS + 1);
    }

    #[test]
    fn update_check_gate_respects_auto_check_preference_for_startup_only() {
        assert!(!should_run_update_check(false, false));
        assert!(should_run_update_check(false, true));
        assert!(should_run_update_check(true, false));
        assert!(should_run_update_check(true, true));
    }
}
