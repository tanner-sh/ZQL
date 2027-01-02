use crate::i18n::backup::{self, BackupMsg};
use crate::runtime::{ensure_production_confirmation, request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::collections::HashMap;
use std::ops::Range;
#[cfg(all(test, not(target_family = "wasm")))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use zql_client::{
    FilePickOptions, FileSource, RestorePreflightRequest, SaveOutcome, WorkbenchClient,
};
use zql_core::dto::{
    BackupHistoryRecord, BackupTaskRequest, BackupVerificationResponse, NativeToolsResponse,
    RestoreJobRecord, RestoreNativeOptions, RestorePreflightResponse, RestoreStartRequest,
    StorageProfileRecord, StorageProfileRequest, detect_restore_file_format,
};
#[cfg(test)]
use zql_core::dto::StorageProfileSecrets;
use zql_core::i18n::Locale;
use zql_core::{BackupTask, DbType, ErrorCode, RestoreConflictMode};
#[cfg(test)]
use zql_core::{ZqlError, ZqlResult};
use zql_ui_shell::{
    AppState, CONTROL_MD, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_SM,
    MGMT_CONTENT_MAX_W, PanelEmpty, PanelLoading, ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, SegmentedControl, SegmentedOption, SelectTone, ThemeTokens,
    ToneSelectItem, WorkbenchEvent, active_mono_font, callout_box, callout_row, centered_content,
    control_well_bg, flat_row, form_row, format_byte_size, group_header, inline_feedback_banner,
    labeled_field, labeled_field_with_action, mono_code_badge, neutral_badge, progress_bar,
    section_card, section_group, settings_card, status_beacon, styled_form_select, tinted_badge,
    zql_icon_button,
};

const STORAGE_PROTOCOL_OPTIONS: &[&str] = &["SFTP", "FTP", "SMB", "NFS"];

const COMMON_IANA_TIMEZONES: &[&str] = &[
    "UTC",
    "Asia/Shanghai",
    "Asia/Hong_Kong",
    "Asia/Taipei",
    "Asia/Tokyo",
    "Asia/Seoul",
    "Asia/Singapore",
    "Asia/Kolkata",
    "Europe/London",
    "Europe/Berlin",
    "Europe/Paris",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Los_Angeles",
    "America/Sao_Paulo",
    "Australia/Sydney",
];

/// Best-effort detection of the host OS IANA timezone name (falls back to `"UTC"`).
pub fn detect_local_iana_timezone() -> String {
    #[cfg(not(target_family = "wasm"))]
    {
        if let Ok(tz) = std::env::var("TZ") {
            let trimmed = tz.trim().trim_start_matches(':');
            if !trimmed.is_empty() && (trimmed == "UTC" || trimmed.contains('/')) {
                return trimmed.to_string();
            }
        }
        #[cfg(unix)]
        {
            if let Ok(link) = std::fs::read_link("/etc/localtime") {
                let link_str = link.to_string_lossy();
                if let Some((_, zone)) = link_str.split_once("zoneinfo/") {
                    let z = zone.trim_matches('/');
                    if !z.is_empty() {
                        return z.to_string();
                    }
                }
            }
            if let Ok(content) = std::fs::read_to_string("/etc/timezone") {
                let z = content.trim();
                if !z.is_empty() {
                    return z.to_string();
                }
            }
        }
    }
    "UTC".to_string()
}

/// Build searchable IANA timezone dropdown options, prioritizing OS local timezone and preserving
/// any custom IANA value from an edited task.
pub(crate) fn build_schedule_timezone_items(
    local_tz: &str,
    extra_tz: Option<&str>,
    locale: Locale,
) -> Vec<PlainSelectItem<String>> {
    let mut seen = Vec::new();
    let mut items = Vec::new();
    let local_trimmed = local_tz.trim();
    if !local_trimmed.is_empty() {
        seen.push(local_trimmed.to_string());
        items.push(PlainSelectItem::new(
            local_trimmed.to_string(),
            backup::format_tz_local_label(local_trimmed, locale),
        ));
    }
    if let Some(custom) = extra_tz.map(str::trim).filter(|s| !s.is_empty())
        && !seen.iter().any(|s| s == custom)
    {
        seen.push(custom.to_string());
        items.push(PlainSelectItem::new(custom.to_string(), custom.to_string()));
    }
    for &tz in COMMON_IANA_TIMEZONES {
        if !seen.iter().any(|s| s == tz) {
            seen.push(tz.to_string());
            items.push(PlainSelectItem::new(tz.to_string(), tz));
        }
    }
    items
}

/// Parse optional positive integer `retention_count` (`> 0`) from form text with localized error.
pub fn parse_retention_count_for(raw: &str, locale: Locale) -> Result<Option<i32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse::<i32>()
        .ok()
        .filter(|&c| c > 0)
        .map(Some)
        .ok_or_else(|| BackupMsg::ErrRetentionCountPositive.get(locale).into())
}

#[cfg(all(test, not(target_family = "wasm")))]
/// Pure helper resolving per-task retention days strictly from persisted task map (with optional
/// global env fallback) — NEVER reading an unrelated form input box (`P1-07`).
pub(crate) fn resolve_task_retention_days(
    task_map: &HashMap<i64, u32>,
    task_id: i64,
    env_fallback: Option<u32>,
) -> Option<u32> {
    task_map
        .get(&task_id)
        .copied()
        .filter(|&d| d > 0)
        .or_else(|| env_fallback.filter(|&d| d > 0))
}

#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) fn load_retention_days_store(path: &Path) -> HashMap<i64, u32> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str::<HashMap<String, u32>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let id = k.parse::<i64>().ok()?;
            (v > 0).then_some((id, v))
        })
        .collect()
}

#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) fn save_retention_days_store(path: &Path, map: &HashMap<i64, u32>) -> ZqlResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ZqlError::internal(e.to_string()))?;
    }
    let serializable: std::collections::BTreeMap<String, u32> = map
        .iter()
        .filter(|&(_, &v)| v > 0)
        .map(|(&k, &v)| (k.to_string(), v))
        .collect();
    let payload =
        serde_json::to_vec_pretty(&serializable).map_err(|e| ZqlError::internal(e.to_string()))?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        f.write_all(&payload)
            .map_err(|e| ZqlError::internal(e.to_string()))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, &payload).map_err(|e| ZqlError::internal(e.to_string()))?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ZqlError::internal(e.to_string()));
    }
    Ok(())
}

/// Returns `true` if a storage profile draft modified target protocol, host, port, username,
/// SMB share, NFS export, TLS mode, or host verification policy relative to the saved record (`P1-06`).
pub fn storage_target_changed(saved: &StorageProfileRecord, draft: &StorageProfileRequest) -> bool {
    fn norm(o: Option<&str>) -> &str {
        o.map(str::trim).unwrap_or("")
    }
    fn norm_ftp_tls(o: Option<&str>) -> &str {
        let v = norm(o);
        if v.is_empty() { "NONE" } else { v }
    }
    !saved
        .storage_type
        .trim()
        .eq_ignore_ascii_case(draft.storage_type.trim())
        || saved.host.trim() != draft.host.trim()
        || saved.port != draft.port
        || norm(saved.username.as_deref()) != norm(draft.username.as_deref())
        || norm(saved.smb_share.as_deref()) != norm(draft.smb_share.as_deref())
        || norm(saved.nfs_export_path.as_deref()) != norm(draft.nfs_export_path.as_deref())
        || saved.skip_server_verification != draft.skip_server_verification
        || norm(saved.server_fingerprint.as_deref()) != norm(draft.server_fingerprint.as_deref())
        || !norm_ftp_tls(saved.ftp_tls_mode.as_deref())
            .eq_ignore_ascii_case(norm_ftp_tls(draft.ftp_tls_mode.as_deref()))
}

/// Safely resolve credentials for testing an edited storage profile draft.
/// Never backfills stored decrypted secrets when target host/endpoint/username/TLS/verification
/// policy changed (`P1-06`), while permitting fresh key or auth-mode swaps without false positives.
#[cfg(test)]
pub(crate) fn resolve_storage_draft_secrets(
    saved: &StorageProfileRecord,
    existing_secrets: &StorageProfileSecrets,
    draft: &StorageProfileRequest,
    locale: Locale,
) -> ZqlResult<StorageProfileSecrets> {
    fn is_non_empty(o: Option<&str>) -> bool {
        o.map(str::trim).is_some_and(|s| !s.is_empty())
    }
    if storage_target_changed(saved, draft) {
        let proto = draft.storage_type.trim().to_ascii_uppercase();
        let sftp_mode = draft
            .sftp_auth_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("PASSWORD")
            .to_ascii_uppercase();

        if proto == "SFTP" && sftp_mode == "PRIVATE_KEY" {
            // Active credential is the private key; passphrase is optional so a newly pasted
            // passphrase-less private key succeeds without leaking any previously saved secrets.
            if !is_non_empty(draft.private_key.as_deref())
                && is_non_empty(existing_secrets.private_key.as_deref())
            {
                return Err(ZqlError::bad_request(
                    BackupMsg::ErrStorageReenterCredentials.get(locale),
                ));
            }
            return Ok(StorageProfileSecrets {
                password: None,
                private_key: draft.private_key.clone(),
                private_key_passphrase: draft.private_key_passphrase.clone(),
            });
        }
        if matches!(proto.as_str(), "SFTP" | "FTP" | "SMB") {
            if !is_non_empty(draft.password.as_deref())
                && is_non_empty(existing_secrets.password.as_deref())
            {
                return Err(ZqlError::bad_request(
                    BackupMsg::ErrStorageReenterCredentials.get(locale),
                ));
            }
            return Ok(StorageProfileSecrets {
                password: draft.password.clone(),
                private_key: None,
                private_key_passphrase: None,
            });
        }
        return Ok(StorageProfileSecrets {
            password: None,
            private_key: None,
            private_key_passphrase: None,
        });
    }
    Ok(StorageProfileSecrets {
        password: draft
            .password
            .clone()
            .or_else(|| existing_secrets.password.clone()),
        private_key: draft
            .private_key
            .clone()
            .or_else(|| existing_secrets.private_key.clone()),
        private_key_passphrase: draft
            .private_key_passphrase
            .clone()
            .or_else(|| existing_secrets.private_key_passphrase.clone()),
    })
}

/// Returns `true` if a restore job terminated in the high-risk `UNKNOWN` commit outcome (`UI-20`).
pub fn is_restore_job_unknown(job: &RestoreJobRecord) -> bool {
    job.status.trim().eq_ignore_ascii_case("UNKNOWN")
        || job
            .phase
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("UNKNOWN"))
}

fn build_backup_scope_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new("FULL".to_string(), BackupMsg::ScopeFull.get(locale)),
        PlainSelectItem::new("SCHEMA".to_string(), BackupMsg::ScopeSchema.get(locale)),
        PlainSelectItem::new("TABLES".to_string(), BackupMsg::ScopeTables.get(locale)),
    ]
}

fn build_backup_method_items(
    active_db_type: Option<DbType>,
    current_method: &str,
    locale: Locale,
) -> Vec<PlainSelectItem<String>> {
    let mut items = vec![PlainSelectItem::new(
        "SQL".to_string(),
        BackupMsg::MethodLogicalSql.get(locale),
    )];
    if let Some(m) = active_db_type.and_then(native_backup_method_for_db) {
        items.push(PlainSelectItem::new(m.to_string(), m));
    } else if current_method != "SQL"
        && matches!(current_method, "MYSQLDUMP" | "PG_DUMP" | "ORACLE_EXP")
    {
        items.push(PlainSelectItem::new(
            current_method.to_string(),
            current_method.to_string(),
        ));
    }
    items
}

fn build_restore_format_items(locale: Locale) -> Vec<PlainSelectItem<Option<String>>> {
    vec![
        PlainSelectItem::new(None, BackupMsg::FormatAutoDetect.get(locale)),
        PlainSelectItem::new(Some("SQL".to_string()), "SQL"),
        PlainSelectItem::new(Some("PG_DUMP".to_string()), "PG_DUMP"),
        PlainSelectItem::new(Some("ORACLE_DMP".to_string()), "ORACLE_DMP"),
    ]
}

fn build_restore_conflict_items(locale: Locale) -> Vec<ToneSelectItem<RestoreConflictMode>> {
    vec![
        ToneSelectItem::new(
            RestoreConflictMode::Safe,
            RestoreConflictMode::Safe.label_for(locale),
        ),
        ToneSelectItem::new(
            RestoreConflictMode::Append,
            RestoreConflictMode::Append.label_for(locale),
        ),
        ToneSelectItem::new(
            RestoreConflictMode::Overwrite,
            RestoreConflictMode::Overwrite.label_for(locale),
        )
        .tone(SelectTone::Danger),
    ]
}

fn build_storage_protocol_items() -> Vec<PlainSelectItem<String>> {
    STORAGE_PROTOCOL_OPTIONS
        .iter()
        .map(|&st| PlainSelectItem::new(st.to_string(), st))
        .collect()
}

fn build_sftp_auth_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new(
            "PASSWORD".to_string(),
            BackupMsg::SftpAuthPassword.get(locale),
        ),
        PlainSelectItem::new(
            "PRIVATE_KEY".to_string(),
            BackupMsg::SftpAuthPrivateKey.get(locale),
        ),
    ]
}

fn build_ftp_tls_items(locale: Locale) -> Vec<PlainSelectItem<String>> {
    vec![
        PlainSelectItem::new("NONE".to_string(), BackupMsg::FtpTlsNone.get(locale)),
        PlainSelectItem::new(
            "EXPLICIT".to_string(),
            BackupMsg::FtpTlsExplicit.get(locale),
        ),
        PlainSelectItem::new(
            "IMPLICIT".to_string(),
            BackupMsg::FtpTlsImplicit.get(locale),
        ),
    ]
}

/// Apply a storage protocol transition; returns `true` and clears volatile port/password fields
/// only when switching to a genuinely different protocol.
pub(crate) fn apply_storage_protocol_transition(
    current_protocol: &mut String,
    next_protocol: &str,
    port_text: &mut String,
    password_text: &mut String,
) -> bool {
    if current_protocol == next_protocol {
        return false;
    }
    *current_protocol = next_protocol.to_string();
    port_text.clear();
    password_text.clear();
    true
}

/// Map a remote storage protocol (+ FTP TLS mode) to a localized semantic label and accent color.
pub fn storage_protocol_badge_spec_for(
    storage_type: &str,
    ftp_tls_mode: Option<&str>,
    locale: Locale,
    tokens: &ThemeTokens,
) -> (String, u32) {
    let up = storage_type.trim().to_ascii_uppercase();
    match up.as_str() {
        "LOCAL" => ("LOCAL".into(), tokens.success),
        "SFTP" => ("SFTP".into(), tokens.primary),
        "FTP" => {
            let tls = ftp_tls_mode.unwrap_or("NONE").trim().to_ascii_uppercase();
            if matches!(tls.as_str(), "EXPLICIT" | "IMPLICIT") {
                ("FTPS · TLS".into(), tokens.object_matview)
            } else {
                (BackupMsg::BadgeFtpPlain.get(locale).into(), tokens.warning)
            }
        }
        "SMB" => ("SMB".into(), tokens.object_routine),
        "NFS" => ("NFS".into(), tokens.object_trigger),
        "S3" | "OSS" => (up, tokens.env_test),
        _ => (up, tokens.primary),
    }
}

/// Detect whether an SMB/NFS storage profile is operating in mount-point mode (unconfigured direct share/export -> `501`).
pub fn is_mount_only_storage_501(
    storage_type: &str,
    smb_share: Option<&str>,
    nfs_export_path: Option<&str>,
) -> bool {
    let up = storage_type.trim().to_ascii_uppercase();
    (up == "SMB" && smb_share.unwrap_or("").trim().is_empty())
        || (up == "NFS" && nfs_export_path.unwrap_or("").trim().is_empty())
}

/// Evaluate localized readiness or HTTP `501` mount-point boundary status for a `StorageProfileRecord`.
pub fn storage_readiness_badge_spec_for(
    sp: &StorageProfileRecord,
    locale: Locale,
    tokens: &ThemeTokens,
) -> (&'static str, Option<u32>) {
    if is_mount_only_storage_501(
        &sp.storage_type,
        sp.smb_share.as_deref(),
        sp.nfs_export_path.as_deref(),
    ) {
        return (
            BackupMsg::BadgeMountMode501.get(locale),
            Some(tokens.warning),
        );
    }
    match sp
        .last_test_status
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .as_deref()
    {
        Some("SUCCESS" | "OK" | "PASSED") => {
            (BackupMsg::BadgeReady.get(locale), Some(tokens.success))
        }
        Some("FAILED" | "ERROR") => (BackupMsg::BadgeConnError.get(locale), Some(tokens.danger)),
        _ => (BackupMsg::BadgeUntested.get(locale), None),
    }
}

/// Map a database dialect to the exact native CLI backup method accepted by `BackupService`.
pub fn native_backup_method_for_db(db_type: DbType) -> Option<&'static str> {
    match db_type {
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => Some("MYSQLDUMP"),
        DbType::PostgreSql => Some("PG_DUMP"),
        DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => Some("ORACLE_EXP"),
        _ => None,
    }
}

/// Parse optional positive integer `retention_days` from form text with a localized error message.
pub fn parse_retention_days_for(raw: &str, locale: Locale) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse::<u32>()
        .ok()
        .filter(|&d| d > 0)
        .map(Some)
        .ok_or_else(|| BackupMsg::ErrRetentionDaysPositive.get(locale).into())
}

/// Detect effective restore file format (`.sql` -> `SQL`, `.dump` -> `PG_DUMP`, `.dmp` -> `ORACLE_DMP`).
pub fn resolve_restore_file_format(path: &str, explicit_override: Option<&str>) -> String {
    let explicit = explicit_override
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO"));
    detect_restore_file_format(&PathBuf::from(path.trim()), explicit)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupSubTab {
    Tasks,
    History,
    Restore,
    Storage,
    NativeTools,
}

impl BackupSubTab {
    const ALL: [Self; 5] = [
        Self::Tasks,
        Self::History,
        Self::Restore,
        Self::Storage,
        Self::NativeTools,
    ];

    pub fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::Tasks => BackupMsg::TabTasks.get(locale),
            Self::History => BackupMsg::TabHistory.get(locale),
            Self::Restore => BackupMsg::TabRestore.get(locale),
            Self::Storage => BackupMsg::TabStorage.get(locale),
            Self::NativeTools => BackupMsg::TabNativeTools.get(locale),
        }
    }
}

/// 5-tab Backup & Restore management panel: Tasks, History (+SHA-256 Verify),
/// Restore Center (+Preflight + implicit-DDL warning), File Services (SMB/NFS/FTP/SFTP),
/// and Native CLI Tools auto-detection.
pub struct BackupPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    sub_tab: BackupSubTab,
    reload_revision: u64,

    // Data
    tasks: Vec<BackupTask>,
    history: Vec<BackupHistoryRecord>,
    history_scroll_handle: UniformListScrollHandle,
    restore_jobs: Vec<RestoreJobRecord>,
    storage_profiles: Vec<StorageProfileRecord>,
    native_tools: Option<NativeToolsResponse>,

    // Create / Edit Backup Task form
    editing_task_id: Option<i64>,
    task_enabled: bool,
    task_name_input: Entity<InputState>,
    task_scope: String, // FULL | SCHEMA | TABLES
    task_scope_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    task_method: String, // SQL | MYSQLDUMP | PG_DUMP | ORACLE_EXP
    task_method_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    last_method_db_type: Option<DbType>,
    task_schema_input: Entity<InputState>,
    task_tables_input: Entity<InputState>,
    task_cron_input: Entity<InputState>,
    local_iana_tz: String,
    task_tz: String,
    task_tz_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    task_legacy_missing_tz: bool,
    task_retention_input: Entity<InputState>,
    task_retention_days_input: Entity<InputState>,
    task_retention_days_map: HashMap<i64, u32>,
    task_storage_id: Option<i64>,
    task_storage_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<i64>>>>>,
    task_remote_path_input: Entity<InputState>,
    cron_preview: Vec<String>,

    // Verification result
    last_verify: Option<BackupVerificationResponse>,

    // Restore Center
    restore_file_input: Entity<InputState>,
    restore_source_kind: String,
    restore_source_id: i64,
    restore_uploaded_display: Option<String>,
    restore_uploaded_path: Option<String>,
    restore_conflict_mode: RestoreConflictMode,
    restore_conflict_select:
        Entity<SelectState<SearchableVec<ToneSelectItem<RestoreConflictMode>>>>,
    restore_format_override: Option<String>, // None = 自动检测; Some("SQL" | "PG_DUMP" | "ORACLE_DMP")
    restore_format_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    restore_use_native_tool: bool,
    restore_ns_map_input: Entity<InputState>,
    restore_preflight: Option<RestorePreflightResponse>,

    // Storage Profile form (create + edit + SFTP/FTPS full fields + pre-save test)
    editing_sp_id: Option<i64>,
    sp_type: String, // SFTP | FTP | SMB | NFS
    sp_type_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    sp_name_input: Entity<InputState>,
    sp_host_input: Entity<InputState>,
    sp_port_input: Entity<InputState>,
    sp_base_path_input: Entity<InputState>,
    sp_user_input: Entity<InputState>,
    sp_pass_input: Entity<InputState>,
    sp_sftp_auth_mode: String, // PASSWORD | PRIVATE_KEY
    sp_sftp_auth_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    sp_private_key_input: Entity<TextareaState>,
    sp_passphrase_input: Entity<InputState>,
    sp_fingerprint_input: Entity<InputState>,
    sp_skip_verify: bool,
    sp_ftp_tls_mode: String, // NONE | EXPLICIT | IMPLICIT
    sp_ftp_tls_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    sp_share: Entity<InputState>,
    sp_domain: Entity<InputState>,
    sp_export: Entity<InputState>,
    sp_uid: Entity<InputState>,
    sp_gid: Entity<InputState>,
    sp_groups: Entity<InputState>,

    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl BackupPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (locale, initial_db_type) = {
            let st = app_state.read(cx);
            (st.locale(), st.active_connection().map(|c| c.db_type))
        };
        let app_state_sub = cx.observe_in(&app_state, window, |this, app_state, window, cx| {
            let (cur_db, cur_locale) = {
                let st = app_state.read(cx);
                (st.active_connection().map(|c| c.db_type), st.locale())
            };
            if this.last_method_db_type != cur_db {
                this.sync_task_method_select(cur_locale, window, cx);
            }
            cx.notify();
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(next_locale) = ev {
                    let loc = *next_locale;
                    this.update_placeholders(loc, window, cx);
                    this.sync_storage_select(loc, window, cx);
                    this.sync_localized_selects(loc, window, cx);
                    cx.notify();
                }
            },
        );
        let restore_file_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(BackupMsg::PlaceholderRestoreFile.get(locale))
        });
        let restore_input_sub = cx.subscribe_in(
            &restore_file_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let task_storage_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(vec![PlainSelectItem::new(
                    None,
                    BackupMsg::StorageLocalOnly.get(locale),
                )]),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let storage_select_sub = cx.subscribe_in(
            &task_storage_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<i64>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(spid)) = ev {
                    this.task_storage_id = *spid;
                    cx.notify();
                }
            },
        );
        let task_scope_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_backup_scope_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let task_scope_sub = cx.subscribe_in(
            &task_scope_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(sc)) = ev
                    && this.task_scope != *sc
                {
                    this.task_scope = sc.clone();
                    cx.notify();
                }
            },
        );
        let task_method_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_backup_method_items(initial_db_type, "SQL", locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let task_method_sub = cx.subscribe_in(
            &task_method_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(m)) = ev
                    && this.task_method != *m
                {
                    this.task_method = m.clone();
                    cx.notify();
                }
            },
        );
        let restore_format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_restore_format_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let restore_format_sub = cx.subscribe_in(
            &restore_format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev
                    && this.restore_format_override != *fmt
                {
                    this.restore_format_override = fmt.clone();
                    cx.notify();
                }
            },
        );
        let restore_conflict_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_restore_conflict_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let restore_conflict_sub = cx.subscribe_in(
            &restore_conflict_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<ToneSelectItem<RestoreConflictMode>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(cm)) = ev
                    && this.restore_conflict_mode != *cm
                {
                    this.restore_conflict_mode = *cm;
                    cx.notify();
                }
            },
        );
        let sp_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_storage_protocol_items()),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let sp_type_sub = cx.subscribe_in(
            &sp_type_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, window, cx| {
                if let SelectEvent::Confirm(Some(st)) = ev {
                    this.apply_storage_protocol_change(st, window, cx);
                }
            },
        );
        let sp_sftp_auth_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_sftp_auth_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let sp_sftp_auth_sub = cx.subscribe_in(
            &sp_sftp_auth_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(mode)) = ev
                    && this.sp_sftp_auth_mode != *mode
                {
                    this.sp_sftp_auth_mode = mode.clone();
                    cx.notify();
                }
            },
        );
        let sp_ftp_tls_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_ftp_tls_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let sp_ftp_tls_sub = cx.subscribe_in(
            &sp_ftp_tls_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(mode)) = ev
                    && this.sp_ftp_tls_mode != *mode
                {
                    this.sp_ftp_tls_mode = mode.clone();
                    cx.notify();
                }
            },
        );
        let local_iana_tz = detect_local_iana_timezone();
        let task_tz_items = build_schedule_timezone_items(&local_iana_tz, None, locale);
        let task_tz_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(task_tz_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let task_tz_sub = cx.subscribe_in(
            &task_tz_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, _, cx| {
                if let SelectEvent::Confirm(Some(tz)) = ev
                    && this.task_tz != *tz
                {
                    this.task_tz = tz.clone();
                    this.task_legacy_missing_tz = false;
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            client,
            app_state,
            sub_tab: BackupSubTab::Tasks,
            reload_revision: 0,
            tasks: Vec::new(),
            history: Vec::new(),
            history_scroll_handle: UniformListScrollHandle::new(),
            restore_jobs: Vec::new(),
            storage_profiles: Vec::new(),
            native_tools: None,
            editing_task_id: None,
            task_enabled: true,
            task_name_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderTaskName.get(locale))
            }),
            task_scope: "FULL".into(),
            task_scope_select,
            task_method: "SQL".into(),
            task_method_select,
            last_method_db_type: initial_db_type,
            task_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskSchema.get(locale))
            }),
            task_tables_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskTables.get(locale))
            }),
            task_cron_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskCron.get(locale))
                    .default_value("0 2 * * *")
            }),
            task_tz: local_iana_tz.clone(),
            local_iana_tz,
            task_tz_select,
            task_legacy_missing_tz: false,
            task_retention_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskRetentionCount.get(locale))
                    .default_value("10")
            }),
            task_retention_days_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskRetentionDays.get(locale))
            }),
            task_retention_days_map: HashMap::new(),
            task_storage_id: None,
            task_storage_select,
            task_remote_path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskRemotePath.get(locale))
            }),
            cron_preview: Vec::new(),
            last_verify: None,
            restore_file_input,
            restore_source_kind: "UPLOAD".into(),
            restore_source_id: 0,
            restore_uploaded_display: None,
            restore_uploaded_path: None,
            restore_conflict_mode: RestoreConflictMode::Safe,
            restore_conflict_select,
            restore_format_override: None,
            restore_format_select,
            restore_use_native_tool: false,
            restore_ns_map_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderRestoreNsMap.get(locale))
            }),
            restore_preflight: None,
            editing_sp_id: None,
            sp_type: "SFTP".into(),
            sp_type_select,
            sp_name_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpName.get(locale))
            }),
            sp_host_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpHost.get(locale))
            }),
            sp_port_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpPort.get(locale))
            }),
            sp_base_path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderSpBasePath.get(locale))
            }),
            sp_user_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpUser.get(locale))
            }),
            sp_pass_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderSpPass.get(locale))
                    .masked(true)
            }),
            sp_sftp_auth_mode: "PASSWORD".into(),
            sp_sftp_auth_select,
            sp_private_key_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderSpPrivateKey.get(locale))
                    .rows(3)
            }),
            sp_passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderSpPassphrase.get(locale))
                    .masked(true)
            }),
            sp_fingerprint_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderSpFingerprint.get(locale))
            }),
            sp_skip_verify: false,
            sp_ftp_tls_mode: "NONE".into(),
            sp_ftp_tls_select,
            sp_share: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpShare.get(locale))
            }),
            sp_domain: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpDomain.get(locale))
            }),
            sp_export: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpExport.get(locale))
            }),
            sp_uid: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpUid.get(locale))
            }),
            sp_gid: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpGid.get(locale))
            }),
            sp_groups: cx.new(|cx| {
                InputState::new(window, cx).placeholder(BackupMsg::PlaceholderSpGroups.get(locale))
            }),
            busy: false,
            status_msg: None,
            _subs: vec![
                app_state_sub,
                lang_sub,
                restore_input_sub,
                storage_select_sub,
                task_scope_sub,
                task_method_sub,
                task_tz_sub,
                restore_format_sub,
                restore_conflict_sub,
                sp_type_sub,
                sp_sftp_auth_sub,
                sp_ftp_tls_sub,
            ],
        };
        view.reload_all(window, cx);
        view
    }

    fn sync_storage_select(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = vec![PlainSelectItem::new(
            None,
            BackupMsg::StorageLocalOnly.get(locale),
        )];
        for sp in &self.storage_profiles {
            items.push(PlainSelectItem::new(
                Some(sp.id),
                format!("{} ({})", sp.name, sp.storage_type),
            ));
        }
        let selected = self.task_storage_id;
        self.task_storage_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&selected, window, cx);
        });
    }

    fn sync_task_method_select(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_db_type = self
            .app_state
            .read(cx)
            .active_connection()
            .map(|c| c.db_type);
        self.last_method_db_type = active_db_type;
        let items = build_backup_method_items(active_db_type, &self.task_method, locale);
        if !items.iter().any(|it| it.value == self.task_method) {
            self.task_method = "SQL".to_string();
        }
        let selected = self.task_method.clone();
        self.task_method_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&selected, window, cx);
        });
    }

    fn sync_localized_selects(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur_scope = self.task_scope.clone();
        self.task_scope_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_backup_scope_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_scope, window, cx);
        });

        self.sync_task_method_select(locale, window, cx);

        let cur_restore_fmt = self.restore_format_override.clone();
        self.restore_format_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_restore_format_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_restore_fmt, window, cx);
        });

        let cur_restore_cm = self.restore_conflict_mode;
        self.restore_conflict_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_restore_conflict_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_restore_cm, window, cx);
        });

        let cur_sftp_auth = self.sp_sftp_auth_mode.clone();
        self.sp_sftp_auth_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_sftp_auth_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_sftp_auth, window, cx);
        });

        let cur_ftp_tls = self.sp_ftp_tls_mode.clone();
        self.sp_ftp_tls_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(build_ftp_tls_items(locale)), window, cx);
            s.set_selected_value(&cur_ftp_tls, window, cx);
        });

        self.sync_task_tz_select(locale, window, cx);
    }

    fn sync_task_tz_select(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        let items = build_schedule_timezone_items(&self.local_iana_tz, Some(&self.task_tz), locale);
        let cur = self.task_tz.clone();
        self.task_tz_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&cur, window, cx);
        });
    }

    fn apply_storage_protocol_change(
        &mut self,
        next_type: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut port_val = self.sp_port_input.read(cx).value().to_string();
        let mut pass_val = self.sp_pass_input.read(cx).value().to_string();
        if !apply_storage_protocol_transition(
            &mut self.sp_type,
            next_type,
            &mut port_val,
            &mut pass_val,
        ) {
            return;
        }
        self.sp_port_input
            .update(cx, |i, cx| i.set_value(port_val, window, cx));
        self.sp_pass_input
            .update(cx, |i, cx| i.set_value(pass_val, window, cx));
        cx.notify();
    }

    fn update_placeholders(&self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        let inputs: [(&Entity<InputState>, BackupMsg); 23] = [
            (&self.task_name_input, BackupMsg::PlaceholderTaskName),
            (&self.task_schema_input, BackupMsg::PlaceholderTaskSchema),
            (&self.task_tables_input, BackupMsg::PlaceholderTaskTables),
            (&self.task_cron_input, BackupMsg::PlaceholderTaskCron),
            (
                &self.task_retention_input,
                BackupMsg::PlaceholderTaskRetentionCount,
            ),
            (
                &self.task_retention_days_input,
                BackupMsg::PlaceholderTaskRetentionDays,
            ),
            (
                &self.task_remote_path_input,
                BackupMsg::PlaceholderTaskRemotePath,
            ),
            (&self.restore_file_input, BackupMsg::PlaceholderRestoreFile),
            (
                &self.restore_ns_map_input,
                BackupMsg::PlaceholderRestoreNsMap,
            ),
            (&self.sp_name_input, BackupMsg::PlaceholderSpName),
            (&self.sp_host_input, BackupMsg::PlaceholderSpHost),
            (&self.sp_port_input, BackupMsg::PlaceholderSpPort),
            (&self.sp_base_path_input, BackupMsg::PlaceholderSpBasePath),
            (&self.sp_user_input, BackupMsg::PlaceholderSpUser),
            (&self.sp_pass_input, BackupMsg::PlaceholderSpPass),
            (
                &self.sp_passphrase_input,
                BackupMsg::PlaceholderSpPassphrase,
            ),
            (
                &self.sp_fingerprint_input,
                BackupMsg::PlaceholderSpFingerprint,
            ),
            (&self.sp_share, BackupMsg::PlaceholderSpShare),
            (&self.sp_domain, BackupMsg::PlaceholderSpDomain),
            (&self.sp_export, BackupMsg::PlaceholderSpExport),
            (&self.sp_uid, BackupMsg::PlaceholderSpUid),
            (&self.sp_gid, BackupMsg::PlaceholderSpGid),
            (&self.sp_groups, BackupMsg::PlaceholderSpGroups),
        ];
        for (input, msg) in inputs {
            input.update(cx, |st, cx| {
                st.set_placeholder(msg.get(locale), window, cx);
            });
        }
        self.sp_private_key_input.update(cx, |st, cx| {
            st.set_placeholder(BackupMsg::PlaceholderSpPrivateKey.get(locale), window, cx);
        });
    }

    pub fn reload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (conn_id, locale) = {
            let state = self.app_state.read(cx);
            (state.active_connection_id, state.locale())
        };
        self.reload_revision = self.reload_revision.wrapping_add(1);
        let rev = self.reload_revision;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let tasks = client
                .ops()
                .list_backup_tasks(conn_id)
                .await
                .unwrap_or_default();
            let history = client
                .ops()
                .list_backup_history(None, 200)
                .await
                .unwrap_or_default();
            let restore_jobs = client.ops().list_restore_jobs(50).await.unwrap_or_default();
            let storage_profiles = client
                .ops()
                .list_storage_profiles()
                .await
                .unwrap_or_default();
            update_weak(&weak, cx, |this, window, cx| {
                if this.reload_revision != rev {
                    return;
                }
                let cur_locale = this.app_state.read(cx).locale();
                this.task_retention_days_map = tasks
                    .iter()
                    .filter_map(|t| t.retention_days.filter(|&d| d > 0).map(|d| (t.id, d as u32)))
                    .collect();
                this.tasks = tasks;
                this.history = history;
                this.restore_jobs = restore_jobs;
                this.storage_profiles = storage_profiles;
                this.sync_storage_select(cur_locale, window, cx);
                this.sync_task_method_select(cur_locale, window, cx);
                cx.notify();
            });
        })
        .detach();
        self.sync_task_method_select(locale, window, cx);
        self.detect_native_tools(window, cx);
        cx.notify();
    }

    fn detect_native_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().native_tools().await;
            update_weak(&weak, cx, |this, _, cx| {
                match res {
                    Ok(resp) => this.native_tools = Some(resp),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_cron(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expr = self.task_cron_input.read(cx).value().trim().to_string();
        let tz = self.task_tz.trim().to_string();
        let zone = (!tz.is_empty()).then_some(tz);
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().preview_cron(expr, zone, 5).await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        this.cron_preview = resp.next_runs;
                        this.status_msg =
                            Some((true, BackupMsg::StatusCronValidPreview.get(locale).into()));
                    }
                    Err(err) => {
                        this.cron_preview.clear();
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_edit_task(&mut self, task: &BackupTask, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.task_scope = task.scope.clone();
        self.task_scope_select.update(cx, |s, cx| {
            s.set_selected_value(&self.task_scope, window, cx)
        });
        self.task_method = task.backup_method.clone();
        self.sync_task_method_select(locale, window, cx);
        self.task_storage_id = task.storage_profile_id;
        self.task_storage_select.update(cx, |s, cx| {
            s.set_selected_value(&task.storage_profile_id, window, cx);
        });
        self.task_name_input
            .update(cx, |i, cx| i.set_value(task.name.clone(), window, cx));
        self.task_schema_input.update(cx, |i, cx| {
            i.set_value(task.schema_name.clone().unwrap_or_default(), window, cx);
        });
        let tables_str = if !task.table_names.is_empty() {
            task.table_names.join(", ")
        } else {
            task.table_name.clone().unwrap_or_default()
        };
        self.task_tables_input
            .update(cx, |i, cx| i.set_value(tables_str, window, cx));
        self.task_cron_input.update(cx, |i, cx| {
            i.set_value(task.cron.clone().unwrap_or_default(), window, cx);
        });
        let raw_tz = task
            .schedule_zone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.task_legacy_missing_tz = raw_tz.is_none();
        self.task_tz = raw_tz
            .map(ToString::to_string)
            .unwrap_or_else(|| "UTC".to_string());
        self.sync_task_tz_select(locale, window, cx);
        self.task_retention_input.update(cx, |i, cx| {
            i.set_value(task.retention_count.unwrap_or(10).to_string(), window, cx);
        });
        let saved_days = self
            .task_retention_days_map
            .get(&task.id)
            .map(|d| d.to_string())
            .unwrap_or_default();
        self.task_retention_days_input
            .update(cx, |i, cx| i.set_value(saved_days, window, cx));
        self.task_remote_path_input.update(cx, |i, cx| {
            i.set_value(task.remote_path.clone().unwrap_or_default(), window, cx);
        });
        self.status_msg = Some((true, backup::format_editing_backup_task(&task.name, locale)));
        cx.notify();
    }

    fn reset_task_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.editing_task_id = None;
        self.task_enabled = true;
        self.task_scope = "FULL".into();
        self.task_scope_select.update(cx, |s, cx| {
            s.set_selected_value(&self.task_scope, window, cx)
        });
        self.task_method = "SQL".into();
        self.sync_task_method_select(locale, window, cx);
        self.task_storage_id = None;
        self.task_storage_select
            .update(cx, |s, cx| s.set_selected_value(&None, window, cx));
        self.task_legacy_missing_tz = false;
        self.task_tz = self.local_iana_tz.clone();
        self.sync_task_tz_select(locale, window, cx);
        self.cron_preview.clear();
        self.task_name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.task_schema_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.task_tables_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.task_retention_days_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.task_remote_path_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn toggle_task_enabled(
        &mut self,
        task: &BackupTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task_id = task.id;
        let next_enabled = !task.enabled;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().toggle_backup_task(task_id, next_enabled).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(updated) => {
                        this.status_msg = Some((
                            true,
                            backup::format_task_toggled(updated.enabled, &updated.name, locale),
                        ));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn cancel_backup_run(
        &mut self,
        rec: BackupHistoryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let task_id = rec.task_id;
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().cancel_backup_task(task_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(cancelled) => {
                        this.status_msg = Some((
                            cancelled,
                            if cancelled {
                                BackupMsg::StatusCancelRequested.get(locale).into()
                            } else {
                                BackupMsg::StatusCancelUnavailable.get(locale).into()
                            },
                        ));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn delete_backup_task_confirmed(
        &mut self,
        task_id: i64,
        task_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: BackupMsg::ConfirmDeleteTaskTitle.get(locale).into(),
                    description: backup::format_confirm_delete_task_desc(&task_name, locale),
                    confirm_label: BackupMsg::BtnConfirmDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_backup_task(task_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(()) => {
                        this.task_retention_days_map.remove(&task_id);
                        if this.editing_task_id == Some(task_id) {
                            this.reset_task_form(window, cx);
                        }
                        this.status_msg =
                            Some((true, backup::format_task_deleted(&task_name, cur_locale)));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn delete_backup_history_confirmed(
        &mut self,
        history_id: i64,
        file_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: BackupMsg::ConfirmDeleteHistoryTitle.get(locale).into(),
                    description: backup::format_confirm_delete_history_desc(
                        history_id, &file_path, locale,
                    ),
                    confirm_label: BackupMsg::BtnConfirmDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_backup_history(history_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(()) => {
                        this.status_msg =
                            Some((true, backup::format_history_deleted(history_id, cur_locale)));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn download_backup_history(
        &mut self,
        history_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match client.ops().download_backup(history_id).await {
                Ok(file) => {
                    platform
                        .save_bytes(&file.file_name, &file.content_type, file.bytes)
                        .await
                }
                Err(err) => Err(err),
            };
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(SaveOutcome::SavedToPath(p)) => {
                        this.app_state
                            .update(cx, |s, cx| s.remember_export_dir(&p, cx));
                        this.status_msg = Some((
                            true,
                            format!(
                                "{}: {}",
                                BackupMsg::StatusBackupDownloaded.get(locale),
                                p.display()
                            ),
                        ));
                    }
                    Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                        this.status_msg = Some((
                            true,
                            format!(
                                "{}: {}",
                                BackupMsg::StatusBackupDownloaded.get(locale),
                                file_name
                            ),
                        ));
                    }
                    Ok(SaveOutcome::Cancelled) => {}
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_backup_upload(
        &mut self,
        history_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().retry_backup_upload(history_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(_) => {
                        this.status_msg =
                            Some((true, BackupMsg::StatusUploadRetried.get(locale).into()));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn delete_storage_profile_confirmed(
        &mut self,
        sp_id: i64,
        sp_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: BackupMsg::ConfirmDeleteStorageTitle.get(locale).into(),
                    description: backup::format_confirm_delete_storage_desc(&sp_name, locale),
                    confirm_label: BackupMsg::BtnConfirmDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_storage_profile(sp_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(()) => {
                        if this.editing_sp_id == Some(sp_id) {
                            this.reset_storage_form(window, cx);
                        }
                        this.status_msg =
                            Some((true, backup::format_storage_deleted(&sp_name, cur_locale)));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn cancel_restore_job(&mut self, job_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().cancel_restore_job(job_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(_) => {
                        this.status_msg = Some((
                            true,
                            BackupMsg::StatusRestoreCancelRequested.get(locale).into(),
                        ));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn save_backup_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.status_msg = Some((false, BackupMsg::ErrSelectActiveConn.get(locale).into()));
            cx.notify();
            return;
        };
        let name = self.task_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.status_msg = Some((false, BackupMsg::ErrTaskNameEmpty.get(locale).into()));
            cx.notify();
            return;
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let table_names: Vec<String> = self
            .task_tables_input
            .read(cx)
            .value()
            .split([',', '\u{FF0C}'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let retention_raw = self.task_retention_input.read(cx).value().to_string();
        let retention = match parse_retention_count_for(&retention_raw, locale) {
            Ok(c) => c,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let retention_days_raw = self.task_retention_days_input.read(cx).value().to_string();
        let retention_days = match parse_retention_days_for(&retention_days_raw, locale) {
            Ok(d) => d,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };

        let effective_method = if self.task_method == "NATIVE" {
            let db_type = self
                .app_state
                .read(cx)
                .connection_by_id(conn_id)
                .map(|c| c.db_type)
                .unwrap_or(DbType::Sqlite);
            match native_backup_method_for_db(db_type) {
                Some(m) => m.to_string(),
                None => {
                    self.status_msg = Some((
                        false,
                        backup::format_native_backup_unsupported(db_type.label_for(locale), locale),
                    ));
                    cx.notify();
                    return;
                }
            }
        } else {
            self.task_method.clone()
        };

        let tz_opt = {
            let v = self.task_tz.trim();
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        };
        let req = BackupTaskRequest {
            name,
            connection_id: conn_id,
            scope: self.task_scope.clone(),
            schema_name: opt(&self.task_schema_input),
            table_name: table_names.first().cloned(),
            table_names,
            backup_method: effective_method,
            cron: opt(&self.task_cron_input),
            schedule_zone: tz_opt,
            retention_count: retention,
            retention_days: retention_days.map(|d| d as i32),
            storage_profile_id: self.task_storage_id,
            remote_path: opt(&self.task_remote_path_input),
            enabled: self.task_enabled,
            ..Default::default()
        };

        let editing = self.editing_task_id;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match editing {
                Some(id) => client.ops().update_backup_task(id, req).await,
                None => client.ops().create_backup_task(req).await,
            };
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(task) => {
                        if let Some(days) = retention_days {
                            this.task_retention_days_map.insert(task.id, days);
                        } else {
                            this.task_retention_days_map.remove(&task.id);
                        }
                        this.status_msg = Some((
                            true,
                            backup::format_task_saved(editing.is_some(), &task.name, cur_locale),
                        ));
                        this.reset_task_form(window, cx);
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn effective_retention_days_for_task(&self, task: &BackupTask) -> Option<u32> {
        task.retention_days
            .filter(|&d| d > 0)
            .map(|d| d as u32)
            .or_else(|| self.task_retention_days_map.get(&task.id).copied())
    }

    fn prune_task_retention(
        &mut self,
        task: &BackupTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let keep_count = task.retention_count.filter(|&k| k > 0).map(|k| k as usize);
        let retention_days = self.effective_retention_days_for_task(task);
        if keep_count.is_none() && retention_days.is_none() {
            self.status_msg = Some((
                false,
                BackupMsg::ErrRetentionPolicyRequired.get(locale).into(),
            ));
            cx.notify();
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let tid = task.id;
        let tname = task.name.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().prune_backup_task(tid).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(pruned) => {
                        this.status_msg = Some((
                            true,
                            backup::format_retention_pruned(&tname, pruned, retention_days, locale),
                        ));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn run_backup_now(&mut self, task_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().run_backup_task(task_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(rec) => {
                        let ok = matches!(
                            rec.status.trim().to_ascii_uppercase().as_str(),
                            "SUCCESS" | "RUNNING" | "QUEUED"
                        );
                        this.status_msg = Some((
                            ok,
                            backup::format_backup_run_done(
                                &rec.status,
                                rec.file_path.as_deref().unwrap_or("-"),
                                0,
                                locale,
                            ),
                        ));
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_history(
        &mut self,
        rec: BackupHistoryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.last_verify = None;
        cx.notify();
        let client = self.client.clone();
        let history_id = rec.id;
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().verify_backup(history_id).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(v) => {
                        this.status_msg = Some((v.valid, v.message.clone()));
                        this.last_verify = Some(v);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_preflight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.status_msg = Some((
                false,
                BackupMsg::ErrSelectRestoreTargetConn.get(locale).into(),
            ));
            cx.notify();
            return;
        };
        let path = self.restore_file_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.status_msg = Some((false, BackupMsg::ErrSelectRestoreFile.get(locale).into()));
            cx.notify();
            return;
        }
        let ns_map = {
            let v = self
                .restore_ns_map_input
                .read(cx)
                .value()
                .trim()
                .to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let explicit_format = self.restore_format_override.clone();
        let detected_format = resolve_restore_file_format(&path, explicit_format.as_deref());
        let is_binary_native = matches!(detected_format.as_str(), "PG_DUMP" | "ORACLE_DMP");
        let native_opts = RestoreNativeOptions {
            file_format: Some(detected_format),
            use_native_tool: self.restore_use_native_tool || is_binary_native,
            ..Default::default()
        };
        let conflict_mode = self.restore_conflict_mode;
        let source_kind = self.restore_source_kind.clone();
        let needs_local_upload = source_kind == "UPLOAD"
            && (self.restore_source_id <= 0
                || self.restore_uploaded_display.as_deref() != Some(path.as_str()));
        let mut source_id = self.restore_source_id;

        self.busy = true;
        self.restore_preflight = None;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let mut uploaded_meta: Option<(i64, String, String)> = None;
            if needs_local_upload {
                match client
                    .ops()
                    .upload_restore_file(FileSource::LocalPath(PathBuf::from(&path)), None)
                    .await
                {
                    Ok(up) => {
                        source_id = up.id;
                        uploaded_meta = Some((up.id, path.clone(), up.file_path));
                    }
                    Err(err) => {
                        update_weak(&weak, cx, |this, _, cx| {
                            this.busy = false;
                            this.status_msg = Some((false, err.message));
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            let res = client
                .ops()
                .preflight_restore_with_options(
                    RestorePreflightRequest {
                        source_kind,
                        source_id,
                        target_connection_id: conn_id,
                        source_db_type: None,
                        file_format: explicit_format,
                        namespace_mapping: ns_map,
                        conflict_mode: Some(conflict_mode),
                    },
                    Some(native_opts),
                )
                .await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                if let Some((uid, disp, server_path)) = uploaded_meta {
                    this.restore_source_kind = "UPLOAD".into();
                    this.restore_source_id = uid;
                    this.restore_uploaded_display = Some(disp);
                    this.restore_uploaded_path = Some(server_path);
                }
                match res {
                    Ok(pf) => {
                        let summary = if pf.requires_native_tool {
                            backup::format_preflight_native_summary(
                                &pf.file_format,
                                pf.native_tool.as_deref(),
                                locale,
                            )
                        } else {
                            backup::format_preflight_sql_summary(
                                &pf.file_format,
                                pf.statement_count,
                                pf.target_tables.len(),
                                pf.conflicting_tables.len(),
                                locale,
                            )
                        };
                        this.status_msg = Some((pf.valid, summary));
                        this.restore_preflight = Some(pf);
                    }
                    Err(err) => {
                        this.restore_preflight = None;
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_restore(
        &mut self,
        submit_background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let path = self.restore_file_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.status_msg = Some((false, BackupMsg::ErrRestoreFileEmpty.get(locale).into()));
            cx.notify();
            return;
        }
        let source_name = PathBuf::from(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("backup.sql")
            .to_string();
        let ns_map = {
            let v = self
                .restore_ns_map_input
                .read(cx)
                .value()
                .trim()
                .to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let profile = self.app_state.read(cx).connection_by_id(conn_id).cloned();
        let conn_name = profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let source_kind = self.restore_source_kind.clone();
        let needs_local_upload = source_kind == "UPLOAD"
            && (self.restore_source_id <= 0
                || self.restore_uploaded_display.as_deref() != Some(path.as_str()));
        let mut source_id = self.restore_source_id;
        let mut effective_source_path = if source_kind == "UPLOAD" && !needs_local_upload {
            self.restore_uploaded_path
                .clone()
                .unwrap_or_else(|| path.clone())
        } else {
            path.clone()
        };
        let conflict_mode = self.restore_conflict_mode;
        let detected_format =
            resolve_restore_file_format(&path, self.restore_format_override.as_deref());
        let is_binary_native = matches!(detected_format.as_str(), "PG_DUMP" | "ORACLE_DMP");
        let native_opts = RestoreNativeOptions {
            file_format: Some(detected_format.clone()),
            use_native_tool: self.restore_use_native_tool || is_binary_native,
            ..Default::default()
        };

        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                profile,
                backup::format_prod_restore_action(&source_name, locale),
                Some(backup::format_prod_restore_detail(
                    &detected_format,
                    conflict_mode.label_for(locale),
                    locale,
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };

            let mut uploaded_meta: Option<(i64, String, String)> = None;
            if needs_local_upload {
                match client
                    .ops()
                    .upload_restore_file(FileSource::LocalPath(PathBuf::from(&path)), None)
                    .await
                {
                    Ok(up) => {
                        source_id = up.id;
                        effective_source_path = up.file_path.clone();
                        uploaded_meta = Some((up.id, path.clone(), up.file_path));
                    }
                    Err(err) => {
                        update_weak(&weak, cx, |this, _, cx| {
                            this.busy = false;
                            this.status_msg = Some((false, err.message));
                            cx.notify();
                        });
                        return;
                    }
                }
            }

            let req = RestoreStartRequest {
                source_kind,
                source_id,
                source_name,
                source_file_path: effective_source_path,
                target_connection_id: conn_id,
                conflict_mode: conflict_mode.code().to_string(),
                namespace_mapping: ns_map,
                production_confirmation: prod_confirm,
                actor: None,
            };

            let first_res = client
                .ops()
                .start_restore_with_mode(
                    req.clone(),
                    Some(native_opts.clone()),
                    false,
                    submit_background,
                )
                .await;

            let res = match first_res {
                Err(err) if err.code == ErrorCode::UnscopedMutationConfirmationRequired => {
                    let confirmed = request_confirmation(
                        app_state,
                        ConfirmationPrompt::UnscopedMutation {
                            connection_name: conn_name,
                            statements: if err.statements.is_empty() {
                                vec![err.message.clone()]
                            } else {
                                err.statements.clone()
                            },
                        },
                        cx,
                    )
                    .await;
                    if confirmed.is_some() {
                        client
                            .ops()
                            .start_restore_with_mode(req, Some(native_opts), true, submit_background)
                            .await
                    } else {
                        update_weak(&weak, cx, |this, _, cx| {
                            this.busy = false;
                            cx.notify();
                        });
                        return;
                    }
                }
                other => other,
            };

            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                if let Some((uid, disp, server_path)) = uploaded_meta {
                    this.restore_source_kind = "UPLOAD".into();
                    this.restore_source_id = uid;
                    this.restore_uploaded_display = Some(disp);
                    this.restore_uploaded_path = Some(server_path);
                }
                match res {
                    Ok(job) => {
                        if is_restore_job_unknown(&job) {
                            this.status_msg = Some((
                                false,
                                backup::format_restore_unknown_status(
                                    job.id,
                                    job.message.as_deref(),
                                    locale,
                                ),
                            ));
                        } else {
                            let ok =
                                matches!(job.status.as_str(), "SUCCESS" | "RUNNING" | "QUEUED");
                            let label = backup::format_restore_job_status(
                                submit_background,
                                job.id,
                                &job.status,
                                locale,
                            );
                            this.status_msg = Some((ok, label));
                        }
                        this.reload_all(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_storage_request(
        &self,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Result<StorageProfileRequest, String> {
        let name = self.sp_name_input.read(cx).value().trim().to_string();
        let host = self.sp_host_input.read(cx).value().trim().to_string();
        if name.is_empty() || host.is_empty() {
            return Err(BackupMsg::ErrStorageNameHostEmpty.get(locale).into());
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let number = |field, label: &str| {
            opt(field)
                .map(|v| {
                    v.parse::<i32>()
                        .ok()
                        .filter(|&n| n >= 0)
                        .ok_or_else(|| backup::format_non_negative_int_error(label, locale))
                })
                .transpose()
        };
        let mut req = StorageProfileRequest {
            name,
            storage_type: self.sp_type.clone(),
            host,
            base_path: opt(&self.sp_base_path_input),
            skip_server_verification: self.sp_skip_verify,
            enabled: true,
            ..Default::default()
        };
        req.port = number(&self.sp_port_input, BackupMsg::FieldPort.get(locale))?;
        if req.port.is_some_and(|v| !(1..=65535).contains(&v)) {
            return Err(BackupMsg::ErrPortRange.get(locale).into());
        }
        if self.sp_type == "NFS" {
            req.nfs_export_path = opt(&self.sp_export);
            req.nfs_uid = number(&self.sp_uid, "UID")?;
            req.nfs_gid = number(&self.sp_gid, "GID")?;
            req.nfs_groups = opt(&self.sp_groups);
        } else {
            req.username = opt(&self.sp_user_input);
            let password = self.sp_pass_input.read(cx).value();
            req.password = (!password.is_empty()).then(|| password.to_string());
            if self.sp_type == "SFTP" {
                req.sftp_auth_mode = Some(self.sp_sftp_auth_mode.clone());
                req.server_fingerprint = opt(&self.sp_fingerprint_input);
                if self.sp_sftp_auth_mode == "PRIVATE_KEY" {
                    let key_txt = self.sp_private_key_input.read(cx).value();
                    req.private_key = (!key_txt.trim().is_empty()).then(|| key_txt.to_string());
                    let pass_txt = self.sp_passphrase_input.read(cx).value();
                    req.private_key_passphrase =
                        (!pass_txt.is_empty()).then(|| pass_txt.to_string());
                }
            } else if self.sp_type == "FTP" {
                req.ftp_tls_mode = Some(self.sp_ftp_tls_mode.clone());
            } else if self.sp_type == "SMB" {
                req.smb_share = opt(&self.sp_share);
                req.smb_domain = opt(&self.sp_domain);
            }
        }
        Ok(req)
    }

    fn begin_edit_storage_profile(
        &mut self,
        sp: &StorageProfileRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_sp_id = Some(sp.id);
        self.sp_type = sp.storage_type.clone();
        self.sp_type_select
            .update(cx, |s, cx| s.set_selected_value(&self.sp_type, window, cx));
        self.sp_sftp_auth_mode = sp
            .sftp_auth_mode
            .clone()
            .unwrap_or_else(|| "PASSWORD".into());
        self.sp_sftp_auth_select.update(cx, |s, cx| {
            s.set_selected_value(&self.sp_sftp_auth_mode, window, cx);
        });
        self.sp_ftp_tls_mode = sp.ftp_tls_mode.clone().unwrap_or_else(|| "NONE".into());
        self.sp_ftp_tls_select.update(cx, |s, cx| {
            s.set_selected_value(&self.sp_ftp_tls_mode, window, cx);
        });
        self.sp_skip_verify = sp.skip_server_verification;
        self.sp_name_input
            .update(cx, |i, cx| i.set_value(sp.name.clone(), window, cx));
        self.sp_host_input
            .update(cx, |i, cx| i.set_value(sp.host.clone(), window, cx));
        self.sp_port_input.update(cx, |i, cx| {
            i.set_value(
                sp.port.map(|p| p.to_string()).unwrap_or_default(),
                window,
                cx,
            );
        });
        self.sp_base_path_input.update(cx, |i, cx| {
            i.set_value(sp.base_path.clone().unwrap_or_default(), window, cx);
        });
        self.sp_user_input.update(cx, |i, cx| {
            i.set_value(sp.username.clone().unwrap_or_default(), window, cx);
        });
        self.sp_pass_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
        self.sp_private_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.sp_passphrase_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
        self.sp_fingerprint_input.update(cx, |i, cx| {
            i.set_value(
                sp.server_fingerprint.clone().unwrap_or_default(),
                window,
                cx,
            );
        });
        self.sp_share.update(cx, |i, cx| {
            i.set_value(sp.smb_share.clone().unwrap_or_default(), window, cx);
        });
        self.sp_domain.update(cx, |i, cx| {
            i.set_value(sp.smb_domain.clone().unwrap_or_default(), window, cx);
        });
        self.sp_export.update(cx, |i, cx| {
            i.set_value(sp.nfs_export_path.clone().unwrap_or_default(), window, cx);
        });
        self.sp_uid.update(cx, |i, cx| {
            i.set_value(
                sp.nfs_uid.map(|v| v.to_string()).unwrap_or_default(),
                window,
                cx,
            );
        });
        self.sp_gid.update(cx, |i, cx| {
            i.set_value(
                sp.nfs_gid.map(|v| v.to_string()).unwrap_or_default(),
                window,
                cx,
            );
        });
        self.sp_groups.update(cx, |i, cx| {
            i.set_value(sp.nfs_groups.clone().unwrap_or_default(), window, cx);
        });
        let locale = self.app_state.read(cx).locale();
        self.status_msg = Some((
            true,
            backup::format_editing_storage_profile(&sp.name, locale),
        ));
        cx.notify();
    }

    fn reset_storage_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_sp_id = None;
        self.sp_skip_verify = false;
        self.sp_sftp_auth_mode = "PASSWORD".into();
        self.sp_sftp_auth_select.update(cx, |s, cx| {
            s.set_selected_value(&self.sp_sftp_auth_mode, window, cx);
        });
        self.sp_ftp_tls_mode = "NONE".into();
        self.sp_ftp_tls_select.update(cx, |s, cx| {
            s.set_selected_value(&self.sp_ftp_tls_mode, window, cx);
        });
        for inp in [
            &self.sp_name_input,
            &self.sp_host_input,
            &self.sp_port_input,
            &self.sp_base_path_input,
            &self.sp_user_input,
            &self.sp_pass_input,
            &self.sp_passphrase_input,
            &self.sp_fingerprint_input,
            &self.sp_share,
            &self.sp_domain,
            &self.sp_export,
            &self.sp_uid,
            &self.sp_gid,
            &self.sp_groups,
        ] {
            inp.update(cx, |i, cx| i.set_value("", window, cx));
        }
        for inp in [&self.sp_pass_input, &self.sp_passphrase_input] {
            inp.update(cx, |i, cx| i.set_masked(true, window, cx));
        }
        self.sp_private_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn save_storage_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let req = match self.build_storage_request(locale, cx) {
            Ok(r) => r,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let editing_id = self.editing_sp_id;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match editing_id {
                Some(id) => client.ops().update_storage_profile(id, req).await,
                None => client.ops().create_storage_profile(req).await,
            };
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(sp) => {
                        this.status_msg = Some((
                            true,
                            backup::format_storage_profile_saved(
                                editing_id.is_some(),
                                &sp.name,
                                cur_locale,
                            ),
                        ));
                        this.reset_storage_form(window, cx);
                        this.reload_all(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn test_draft_storage_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let req = match self.build_storage_request(locale, cx) {
            Ok(r) => r,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let editing_id = self.editing_sp_id;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .ops()
                .test_storage_profile_draft(req, editing_id)
                .await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(msg) => {
                        this.status_msg =
                            Some((true, backup::format_draft_test_passed(&msg, locale)));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_storage_profile(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().test_storage_profile(id).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => this.status_msg = Some((true, msg)),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn render_tasks_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tasks = self.tasks.clone();
        let entity = cx.entity().clone();

        let active_db_type = self
            .app_state
            .read(cx)
            .active_connection()
            .map(|c| c.db_type);
        let method_items = build_backup_method_items(active_db_type, &self.task_method, locale);

        let scope_select =
            styled_form_select(&self.task_scope_select, tokens, false).id("bk-sc-select");

        let method_control: gpui_kit::AnyElement = if method_items.len() <= 1 {
            let lbl = method_items
                .first()
                .map(|item| item.label.clone())
                .unwrap_or_else(|| BackupMsg::MethodLogicalSql.get(locale).into());
            div()
                .w_full()
                .h(px(CONTROL_MD))
                .px(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(control_well_bg(tokens))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border_strong))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .text_size(px(FONT_MD))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(lbl),
                )
                .child(neutral_badge(
                    BackupMsg::MethodBuiltinDialectBadge.get(locale),
                    tokens,
                ))
                .into_any_element()
        } else {
            styled_form_select(&self.task_method_select, tokens, false)
                .id("bk-method-select")
                .into_any_element()
        };

        let storage_selector = styled_form_select(&self.task_storage_select, tokens, false)
            .id("bk-storage-select")
            .placeholder(BackupMsg::StorageLocalOnly.get(locale));

        let cron_hint = (!self.cron_preview.is_empty()).then(|| {
            (
                gpui_kit::SharedString::from(backup::format_cron_recent_triggers(
                    &self.cron_preview,
                    locale,
                )),
                tokens.text_secondary,
            )
        });

        let busy = self.busy;

        div()
            .id("bk-tasks-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .child(
                centered_content()
                    .child(section_group(
                        if self.editing_task_id.is_some() {
                            BackupMsg::FormEditTaskTitle.get(locale)
                        } else {
                            BackupMsg::FormNewTaskTitle.get(locale)
                        },
                        None,
                        None,
                        settings_card(tokens)
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldTaskName.get(locale),
                                    Input::new(&self.task_name_input).into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldBackupMethod.get(locale),
                                    method_control,
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldBackupScope.get(locale),
                                    scope_select.into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldTargetStorage.get(locale),
                                    storage_selector.into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .when(self.task_scope != "FULL", |d| {
                            d.child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldTargetSchema.get(locale),
                                        Input::new(&self.task_schema_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldTableList.get(locale),
                                        Input::new(&self.task_tables_input)
                                            .disabled(self.task_scope != "TABLES")
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .child(
                            form_row()
                                .child(labeled_field_with_action(
                                    BackupMsg::FieldCronSchedule.get(locale),
                                    Button::new("bk-cron-preview")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Clock)
                                        .label(BackupMsg::BtnPreviewCron.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.preview_cron(window, cx);
                                        }))
                                        .into_any_element(),
                                    Input::new(&self.task_cron_input).into_any_element(),
                                    cron_hint.filter(|_| self.cron_preview.is_empty()),
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldScheduleZone.get(locale),
                                    styled_form_select(&self.task_tz_select, tokens, false)
                                        .id("bk-tz-select")
                                        .into_any_element(),
                                    if self.task_legacy_missing_tz {
                                        Some(
                                            BackupMsg::HintLegacyTaskMissingTimezone
                                                .get(locale)
                                                .into(),
                                        )
                                    } else {
                                        None
                                    },
                                    tokens,
                                )),
                        )
                        .when(!self.cron_preview.is_empty(), |d| {
                            d.child(callout_row(
                                IconName::Clock,
                                tokens.primary,
                                backup::format_cron_next_triggers(&self.cron_preview, locale),
                            ))
                        })
                        .child(
                            form_row()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(labeled_field(
                                            BackupMsg::FieldRetentionCount.get(locale),
                                            Input::new(&self.task_retention_input)
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            BackupMsg::FieldRetentionDays.get(locale),
                                            Input::new(&self.task_retention_days_input)
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                )
                                .child(labeled_field(
                                    BackupMsg::FieldRemoteSubdir.get(locale),
                                    Input::new(&self.task_remote_path_input).into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .pt(px(SPACE_XS))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(SPACE_SM))
                                .when(self.editing_task_id.is_some(), |d| {
                                    d.child(
                                        Button::new("bk-cancel-edit")
                                            .ghost()
                                            .label(BackupMsg::BtnCancelEdit.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reset_task_form(window, cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("bk-create-btn")
                                        .primary()
                                        .icon(if self.editing_task_id.is_some() {
                                            IconName::Save
                                        } else {
                                            IconName::Plus
                                        })
                                        .label(if self.editing_task_id.is_some() {
                                            BackupMsg::BtnUpdateTask.get(locale)
                                        } else {
                                            BackupMsg::BtnSaveTask.get(locale)
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_backup_task(window, cx);
                                        })),
                                ),
                        ),
                        tokens,
                    ))
                    .child(
                        section_card(tokens)
                            .child(group_header(
                                backup::format_tasks_list_header(tasks.len(), locale),
                                None,
                                None,
                                tokens,
                            ))
                            .child(if tasks.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(BackupMsg::TasksEmptyHint.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(tasks.into_iter().map(|t| {
                                        let tid = t.id;
                                        let t_name_del = t.name.clone();
                                        let t_missing_tz = t.cron.as_deref().is_some_and(|c| !c.trim().is_empty())
                                            && t.schedule_zone.as_deref().map(str::trim).unwrap_or("").is_empty();
                                        let t_edit = t.clone();
                                        let t_toggle = t.clone();
                                        let t_prune = t.clone();
                                        let enabled = t.enabled;
                                        let e_menu = entity.clone();
                                        let retention_days =
                                            self.task_retention_days_map.get(&tid).copied();

                                        let more_btn = zql_icon_button(
                                            ("bk-more", tid as usize),
                                            IconName::Ellipsis,
                                        )
                                        .tooltip(BackupMsg::TooltipMoreActions.get(locale))
                                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                                let e1 = e_menu.clone();
                                                let e2 = e_menu.clone();
                                                let e3 = e_menu.clone();
                                                let tg = t_toggle.clone();
                                                let pr = t_prune.clone();
                                                let del_name = t_name_del.clone();
                                                menu.min_w(px(220.0))
                                                    .item(
                                                        PopupMenuItem::new(if enabled {
                                                            BackupMsg::MenuDisableSchedule
                                                                .get(locale)
                                                        } else {
                                                            BackupMsg::MenuEnableSchedule
                                                                .get(locale)
                                                        })
                                                        .disabled(busy)
                                                        .on_click(move |_, window, cx| {
                                                            let t_ref = tg.clone();
                                                            e1.update(cx, |this, cx| {
                                                                this.toggle_task_enabled(
                                                                    &t_ref, window, cx,
                                                                );
                                                            });
                                                        }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(
                                                            BackupMsg::MenuPruneExpired.get(locale),
                                                        )
                                                        .disabled(busy)
                                                        .on_click(move |_, window, cx| {
                                                            let t_ref = pr.clone();
                                                            e2.update(cx, |this, cx| {
                                                                this.prune_task_retention(
                                                                    &t_ref, window, cx,
                                                                );
                                                            });
                                                        }),
                                                    )
                                                    .separator()
                                                    .item(
                                                        PopupMenuItem::new(
                                                            BackupMsg::MenuDeleteTask.get(locale),
                                                        )
                                                        .icon(IconName::Trash)
                                                        .danger()
                                                        .disabled(busy)
                                                        .on_click(move |_, window, cx| {
                                                            let nm = del_name.clone();
                                                            e3.update(cx, |this, cx| {
                                                                this.delete_backup_task_confirmed(
                                                                    tid, nm, window, cx,
                                                                );
                                                            });
                                                        }),
                                                    )
                                            });

                                        let last_status_pill = match t
                                            .last_status
                                            .as_deref()
                                            .map(|s| s.trim().to_ascii_uppercase())
                                            .as_deref()
                                        {
                                            Some("SUCCESS") => tinted_badge(
                                                BackupMsg::PillLastSuccess.get(locale),
                                                tokens.success,
                                                tokens,
                                            ),
                                            Some("RUNNING" | "PENDING") => tinted_badge(
                                                BackupMsg::PillRunning.get(locale),
                                                tokens.primary,
                                                tokens,
                                            ),
                                            Some("FAILED" | "ERROR") => tinted_badge(
                                                BackupMsg::PillLastFailed.get(locale),
                                                tokens.danger,
                                                tokens,
                                            ),
                                            Some(other) if !other.is_empty() => {
                                                tinted_badge(
                                                    other.to_string(),
                                                    tokens.warning,
                                                    tokens,
                                                )
                                            }
                                            _ => neutral_badge(
                                                BackupMsg::PillNeverRun.get(locale),
                                                tokens,
                                            ),
                                        };

                                        flat_row(tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .flex_wrap()
                                                            .child(
                                                                div()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(t.name),
                                                            )
                                                            .child(if enabled {
                                                                tinted_badge(
                                                                    BackupMsg::PillEnabled
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    tokens,
                                                                )
                                                            } else {
                                                                neutral_badge(
                                                                    BackupMsg::PillDisabled
                                                                        .get(locale),
                                                                    tokens,
                                                                )
                                                            })
                                                            .child(tinted_badge(
                                                                t.scope,
                                                                tokens.primary,
                                                                tokens,
                                                            ))
                                                            .child(mono_code_badge(
                                                                t.backup_method,
                                                                tokens,
                                                            ))
                                                            .child(last_status_pill),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .child(mono_code_badge(
                                                                t.cron.as_deref().unwrap_or_else(
                                                                    || {
                                                                        BackupMsg::ManualTriggerOnly
                                                                            .get(locale)
                                                                    },
                                                                ),
                                                                tokens,
                                                            ))
                                                            .when(t_missing_tz, |d| {
                                                                d.child(tinted_badge(
                                                                    BackupMsg::BadgeMissingTimezone
                                                                        .get(locale),
                                                                    tokens.warning,
                                                                    tokens,
                                                                ))
                                                            })
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .truncate()
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_secondary,
                                                                    ))
                                                                    .child(
                                                                        backup::format_task_retention_summary(
                                                                            t.retention_count
                                                                                .unwrap_or(10),
                                                                            retention_days,
                                                                            locale,
                                                                        ),
                                                                    ),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("bk-run", tid as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::Play)
                                                            .label(
                                                                BackupMsg::BtnRunBackupNow
                                                                    .get(locale),
                                                            )
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.run_backup_now(
                                                                        tid, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("bk-edit", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label(BackupMsg::BtnEdit.get(locale))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.begin_edit_task(
                                                                        &t_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(more_btn),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }

    fn render_history_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let history_count = self.history.len();
        let verify = self.last_verify.clone();

        let history_list = if history_count == 0 {
            div()
                .flex_1()
                .min_h_0()
                .child(PanelEmpty::render(
                    IconName::FileText,
                    BackupMsg::HistoryEmptyTitle.get(locale),
                    Some(BackupMsg::HistoryEmptySubtitle.get(locale).into()),
                    tokens,
                ))
                .into_any_element()
        } else {
            let list = uniform_list(
                "bk-history-virtual-list",
                history_count,
                cx.processor(move |this, visible_range: Range<usize>, _window, cx| {
                    let (tokens, locale) = {
                        let state = this.app_state.read(cx);
                        (state.tokens(), state.locale())
                    };
                    let entity = cx.entity().clone();
                    let mut rows = Vec::with_capacity(visible_range.len());
                    for idx in visible_range {
                        let Some(h) = this.history.get(idx).cloned() else {
                            continue;
                        };
                        let hid = h.id;
                        let h_verify = h.clone();
                        let h_cancel = h.clone();
                        let is_running = matches!(h.status.as_str(), "RUNNING" | "PENDING");
                        let fp = h.file_path.clone().unwrap_or_default();
                        let has_remote_storage = h.storage_profile_id.is_some();
                        let fp_copy = fp.clone();
                        let fp_del = fp.clone();
                        let fp_restore = fp.clone();
                        let e_menu = entity.clone();
                        let row_busy = this.busy;

                        let more_btn =
                            zql_icon_button(("bkh-more", hid as usize), IconName::Ellipsis)
                                .tooltip(BackupMsg::TooltipMoreActions.get(locale))
                                .dropdown_menu(move |menu: PopupMenu, _, _| {
                                    let fp_c = fp_copy.clone();
                                    let fp_d = fp_del.clone();
                                    let e_dl = e_menu.clone();
                                    let e_retry = e_menu.clone();
                                    let e_del = e_menu.clone();
                                    let menu = menu
                                        .min_w(px(200.0))
                                        .item(
                                            PopupMenuItem::new(
                                                BackupMsg::MenuDownloadBackup.get(locale),
                                            )
                                            .icon(IconName::Download)
                                            .disabled(row_busy)
                                            .on_click(
                                                move |_, window, cx| {
                                                    e_dl.update(cx, |this, cx| {
                                                        this.download_backup_history(
                                                            hid, window, cx,
                                                        );
                                                    });
                                                },
                                            ),
                                        )
                                        .item(
                                            PopupMenuItem::new(
                                                BackupMsg::MenuCopyArtifactPath.get(locale),
                                            )
                                            .icon(IconName::Copy)
                                            .on_click(
                                                move |_, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(fp_c.clone()),
                                                    );
                                                },
                                            ),
                                        );
                                    let menu = if has_remote_storage {
                                        menu.item(
                                            PopupMenuItem::new(
                                                BackupMsg::MenuRetryUpload.get(locale),
                                            )
                                            .icon(IconName::Upload)
                                            .disabled(row_busy)
                                            .on_click(move |_, window, cx| {
                                                e_retry.update(cx, |this, cx| {
                                                    this.retry_backup_upload(hid, window, cx);
                                                });
                                            }),
                                        )
                                    } else {
                                        menu
                                    };
                                    menu.separator().item(
                                        PopupMenuItem::new(
                                            BackupMsg::MenuDeleteHistory.get(locale),
                                        )
                                        .icon(IconName::Trash)
                                        .danger()
                                        .disabled(row_busy)
                                        .on_click(
                                            move |_, window, cx| {
                                                let fp_arg = fp_d.clone();
                                                e_del.update(cx, |this, cx| {
                                                    this.delete_backup_history_confirmed(
                                                        hid, fp_arg, window, cx,
                                                    );
                                                });
                                            },
                                        ),
                                    )
                                });

                        let size_txt = format_byte_size(h.file_size.unwrap_or(0).max(0) as u64);
                        let short_sha = h
                            .checksum_sha256
                            .as_deref()
                            .map(|s| format!("SHA256:{}", &s[..s.len().min(12)]))
                            .unwrap_or_else(|| "SHA256:-".into());

                        rows.push(
                            flat_row(&tokens)
                                .h(px(ROW_LIST_TWO_LINE + SPACE_MD))
                                .py(px(SPACE_XS))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .justify_center()
                                        .gap(px(SPACE_XS))
                                        .min_w_0()
                                        .flex_1()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .when(is_running, |d| {
                                                    d.child(status_beacon(
                                                        tokens.primary,
                                                        12.0,
                                                        &tokens,
                                                    ))
                                                })
                                                .child(tinted_badge(
                                                    h.status.clone(),
                                                    if h.status == "SUCCESS" {
                                                        tokens.success
                                                    } else if is_running {
                                                        tokens.primary
                                                    } else {
                                                        tokens.danger
                                                    },
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .overflow_hidden()
                                                        .truncate()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(fp),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .child(neutral_badge(size_txt, &tokens))
                                                .child(mono_code_badge(short_sha, &tokens))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(h.started_at),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .flex_shrink_0()
                                        .when(is_running, |d| {
                                            d.child(
                                                Button::new(("bkh-cancel", hid as usize))
                                                    .danger()
                                                    .small()
                                                    .icon(IconName::Square)
                                                    .label(BackupMsg::BtnCancelTask.get(locale))
                                                    .disabled(row_busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.cancel_backup_run(
                                                                h_cancel.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            Button::new(("bkh-verify", hid as usize))
                                                .secondary()
                                                .small()
                                                .icon(IconName::CircleCheck)
                                                .label(BackupMsg::BtnVerifySha256.get(locale))
                                                .disabled(row_busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.verify_history(
                                                            h_verify.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(("bkh-restore", hid as usize))
                                                .ghost()
                                                .small()
                                                .label(BackupMsg::BtnUseForRestore.get(locale))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.restore_source_kind =
                                                            "BACKUP_HISTORY".into();
                                                        this.restore_source_id = hid;
                                                        this.restore_format_override = None;
                                                        this.restore_format_select.update(
                                                            cx,
                                                            |s, cx| {
                                                                s.set_selected_value(
                                                                    &None, window, cx,
                                                                );
                                                            },
                                                        );
                                                        this.restore_preflight = None;
                                                        this.restore_file_input.update(
                                                            cx,
                                                            |i, cx| {
                                                                i.set_value(
                                                                    fp_restore.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        );
                                                        this.sub_tab = BackupSubTab::Restore;
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .child(more_btn),
                                )
                                .into_any_element(),
                        );
                    }
                    rows
                }),
            )
            .size_full()
            .track_scroll(&self.history_scroll_handle);

            section_card(tokens)
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(group_header(
                    backup::format_history_list_header(history_count, locale),
                    None,
                    None,
                    tokens,
                ))
                .child(
                    div()
                        .id("bk-hist-virtual-wrap")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(list)
                        .vertical_scrollbar(&self.history_scroll_handle),
                )
                .into_any_element()
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    .when_some(verify, |d, v| {
                        let c = if v.valid {
                            tokens.success
                        } else {
                            tokens.danger
                        };
                        d.child(
                            div().flex_shrink_0().child(
                                callout_box(c)
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(c))
                                            .child(backup::format_verify_result_heading(
                                                v.history_id,
                                                v.valid,
                                                &v.message,
                                                locale,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(backup::format_verify_result_meta(
                                                &v.actual_checksum,
                                                v.actual_size,
                                                locale,
                                            )),
                                    ),
                            ),
                        )
                    })
                    .child(history_list),
            )
    }

    fn render_restore_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let jobs = self.restore_jobs.clone();
        let pf = self.restore_preflight.clone();
        let current_path = self.restore_file_input.read(cx).value().to_string();
        let detected_fmt =
            resolve_restore_file_format(&current_path, self.restore_format_override.as_deref());
        let is_binary_native = matches!(detected_fmt.as_str(), "PG_DUMP" | "ORACLE_DMP");

        let file_picker_control = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.restore_file_input)),
            )
            .child(
                Button::new("rst-browse-file")
                    .secondary()
                    .icon(IconName::FolderOpen)
                    .label(BackupMsg::BtnChooseFile.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let click_locale = this.app_state.read(cx).locale();
                        let platform = this.app_state.read(cx).platform().clone();
                        let client = this.client.clone();
                        let inp = this.restore_file_input.clone();
                        let weak = cx.entity().downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            let picked = platform
                                .pick_file(
                                    FilePickOptions::new(
                                        BackupMsg::PromptChooseRestoreFile.get(click_locale),
                                    )
                                    .with_extensions(["sql", "dump", "dmp"]),
                                )
                                .await;
                            let Ok(Some(file)) = picked else {
                                if let Err(err) = picked {
                                    update_weak(&weak, cx, |this, _, cx| {
                                        this.status_msg = Some((false, err.message));
                                        cx.notify();
                                    });
                                }
                                return;
                            };
                            let display_name = match &file {
                                zql_client::PickedFile::LocalPath(p) => {
                                    p.to_string_lossy().to_string()
                                }
                                zql_client::PickedFile::Bytes { file_name, .. } => {
                                    file_name.clone()
                                }
                            };
                            let upload_res = client
                                .ops()
                                .upload_restore_file(FileSource::from(file), None)
                                .await;
                            match upload_res {
                                Ok(up) => {
                                    let _ = inp.update_in(cx, |st, window, cx| {
                                        st.set_value(display_name.clone(), window, cx);
                                    });
                                    update_weak(&weak, cx, |this, window, cx| {
                                        let cur_locale = this.app_state.read(cx).locale();
                                        this.restore_source_kind = "UPLOAD".into();
                                        this.restore_source_id = up.id;
                                        this.restore_uploaded_display = Some(display_name);
                                        this.restore_uploaded_path = Some(up.file_path);
                                        this.restore_format_override = None;
                                        this.restore_format_select.update(cx, |s, cx| {
                                            s.set_selected_value(&None, window, cx);
                                        });
                                        this.restore_preflight = None;
                                        this.status_msg = Some((
                                            true,
                                            BackupMsg::StatusRestoreFileUploaded
                                                .get(cur_locale)
                                                .into(),
                                        ));
                                        cx.notify();
                                    });
                                }
                                Err(err) => {
                                    update_weak(&weak, cx, |this, _, cx| {
                                        this.status_msg = Some((false, err.message));
                                        cx.notify();
                                    });
                                }
                            }
                        })
                        .detach();
                    })),
            );

        let format_select =
            styled_form_select(&self.restore_format_select, tokens, false).id("rst-fmt-select");

        let conflict_select = styled_form_select(
            &self.restore_conflict_select,
            tokens,
            self.restore_conflict_mode == RestoreConflictMode::Overwrite,
        )
        .id("rst-cm-select");

        let native_engine_control = div()
            .h(px(CONTROL_MD))
            .px(px(SPACE_MD))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .child(if is_binary_native {
                div()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(BackupMsg::RestoreBinaryNativeNotice.get(locale))
                    .into_any_element()
            } else {
                Switch::new("rst-use-native-switch")
                    .checked(self.restore_use_native_tool)
                    .label(BackupMsg::SwitchPreferNativeCli.get(locale))
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.restore_use_native_tool = *checked;
                        cx.notify();
                    }))
                    .into_any_element()
            });

        div()
            .id("bk-restore-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .child(
                centered_content()
                    .child(section_group(
                        BackupMsg::FormRestoreConfigTitle.get(locale),
                        Some(BackupMsg::FormRestoreConfigDesc.get(locale).into()),
                        None,
                        settings_card(tokens)
                        .child(labeled_field_with_action(
                            BackupMsg::FieldRestoreFilePath.get(locale),
                            tinted_badge(
                                backup::format_detected_format_pill(&detected_fmt, locale),
                                if is_binary_native {
                                    tokens.warning
                                } else {
                                    tokens.primary
                                },
                                tokens,
                            )
                            .into_any_element(),
                            file_picker_control.into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldFormatOverride.get(locale),
                                    format_select.into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldConflictMode.get(locale),
                                    conflict_select.into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldNamespaceMap.get(locale),
                                    Input::new(&self.restore_ns_map_input).into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldExecutionEngine.get(locale),
                                    native_engine_control.into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .pt(px(SPACE_XS))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_MD))
                                .child(
                                    Button::new("rst-preflight-btn")
                                        .secondary()
                                        .icon(IconName::Eye)
                                        .label(BackupMsg::BtnRestorePreflight.get(locale))
                                        .loading(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.run_preflight(window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            Button::new("rst-submit-bg-btn")
                                                .secondary()
                                                .icon(IconName::Clock)
                                                .label(BackupMsg::BtnRestoreBackground.get(locale))
                                                .loading(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_restore(true, window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("rst-start-btn")
                                                .danger()
                                                .icon(IconName::Play)
                                                .label(BackupMsg::BtnStartRestore.get(locale))
                                                .loading(self.busy)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_restore(false, window, cx);
                                                })),
                                        ),
                                ),
                        ),
                        tokens,
                    ))
                    .when_some(pf, |d, p| {
                        let has_conflicts = !p.conflicting_tables.is_empty();
                        let banner_color = if !p.valid || has_conflicts {
                            tokens.danger
                        } else if p.ddl_commits_implicitly || p.requires_native_tool {
                            tokens.warning
                        } else {
                            tokens.primary
                        };
                        let target_tables_preview =
                            backup::format_table_list_preview(&p.target_tables, 20, locale);
                        let conflict_tables_preview =
                            backup::format_table_list_preview(&p.conflicting_tables, 20, locale);
                        let metric_slot = |lbl: &'static str, val: String, val_color: u32| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(SPACE_MD))
                                .py(px(SPACE_SM))
                                .rounded(ThemeTokens::radius_md())
                                .bg(control_well_bg(tokens))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_2XS))
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(lbl),
                                )
                                .child(
                                    div()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_LG))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(val_color))
                                        .child(val),
                                )
                        };
                        d.child(
                            callout_box(banner_color)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_MD))
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text,
                                                        ))
                                                        .child(
                                                            backup::format_preflight_summary_title(
                                                                &p.target_db_type,
                                                                locale,
                                                            ),
                                                        ),
                                                )
                                                .child(tinted_badge(
                                                    p.file_format.clone(),
                                                    tokens.primary,
                                                    tokens,
                                                ))
                                                .child(mono_code_badge(
                                                    format!(
                                                        "plan:{}",
                                                        &p.plan_token[..p.plan_token.len().min(10)]
                                                    ),
                                                    tokens,
                                                )),
                                        )
                                        .when(p.requires_native_tool, |d2| {
                                            d2.child(tinted_badge(
                                                backup::format_preflight_requires_native_pill(
                                                    p.native_tool.as_deref().unwrap_or("CLI"),
                                                    locale,
                                                ),
                                                tokens.warning,
                                                tokens,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_stretch()
                                        .gap(px(SPACE_SM))
                                        .child(metric_slot(
                                            BackupMsg::MetricStatementCount.get(locale),
                                            p.statement_count.to_string(),
                                            tokens.primary,
                                        ))
                                        .child(metric_slot(
                                            BackupMsg::MetricTargetTables.get(locale),
                                            p.target_tables.len().to_string(),
                                            tokens.text,
                                        ))
                                        .child(metric_slot(
                                            BackupMsg::MetricConflictTables.get(locale),
                                            p.conflicting_tables.len().to_string(),
                                            if has_conflicts {
                                                tokens.danger
                                            } else {
                                                tokens.success
                                            },
                                        )),
                                )
                                .when(!p.target_tables.is_empty(), |d2| {
                                    d2.child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(backup::format_preflight_target_tables_line(
                                                p.target_tables.len(),
                                                &target_tables_preview,
                                                locale,
                                            )),
                                    )
                                })
                                .when(has_conflicts, |d2| {
                                    d2.child(
                                        div()
                                            .px(px(SPACE_MD))
                                            .py(px(SPACE_SM))
                                            .rounded(ThemeTokens::radius_md())
                                            .bg(ThemeTokens::color_alpha(tokens.danger, 0.12))
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(backup::format_preflight_conflict_tables_line(
                                                p.conflicting_tables.len(),
                                                &conflict_tables_preview,
                                                locale,
                                            )),
                                    )
                                })
                                .when(p.ddl_commits_implicitly, |d2| {
                                    d2.child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(BackupMsg::WarningImplicitDdlCommit.get(locale)),
                                    )
                                })
                                .children(p.warnings.into_iter().map(|w| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!("• {w}"))
                                })),
                        )
                    })
                    .child({
                        let has_unknown_job = jobs.iter().any(is_restore_job_unknown);
                        let busy_restore = self.busy;
                        section_card(tokens)
                            .child(group_header(
                                backup::format_restore_jobs_header(jobs.len(), locale),
                                None,
                                None,
                                tokens,
                            ))
                            .when(has_unknown_job, |d| {
                                d.child(
                                    callout_box(tokens.danger)
                                        .relative()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top_0()
                                                .bottom_0()
                                                .w(px(3.0))
                                                .bg(ThemeTokens::color(tokens.danger)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    Icon::new(IconName::TriangleAlert)
                                                        .size(px(ICON_SM))
                                                        .flex_shrink_0()
                                                        .text_color(ThemeTokens::color(
                                                            tokens.danger,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.danger,
                                                        ))
                                                        .child(
                                                            BackupMsg::UnknownRestoreBannerTitle
                                                                .get(locale),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(
                                                    BackupMsg::UnknownRestoreBannerDesc.get(locale),
                                                ),
                                        ),
                                )
                            })
                            .child(if jobs.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(BackupMsg::RestoreJobsEmptyHint.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(jobs.into_iter().map(|j| {
                                        let jid = j.id;
                                        let is_unknown = is_restore_job_unknown(&j);
                                        let is_active_job = matches!(
                                            j.status.as_str(),
                                            "RUNNING" | "QUEUED" | "PENDING"
                                        );
                                        let status_hex = if is_unknown || j.status == "FAILED" {
                                            tokens.danger
                                        } else if j.status == "SUCCESS" {
                                            tokens.success
                                        } else if j.status == "RUNNING" {
                                            tokens.primary
                                        } else {
                                            tokens.warning
                                        };
                                        let pct = if j.progress_total > 0 {
                                            (j.progress_current as f32 / j.progress_total as f32)
                                                * 100.0
                                        } else if j.status == "SUCCESS" {
                                            100.0
                                        } else {
                                            0.0
                                        };
                                        flat_row(tokens)
                                            .when(is_unknown, |r| {
                                                r.bg(ThemeTokens::color_alpha(tokens.danger, 0.08))
                                            })
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(format!(
                                                                "#{} {} → {} ({}/{})",
                                                                j.id,
                                                                j.source_name,
                                                                j.target_db_type,
                                                                j.progress_current,
                                                                j.progress_total
                                                            )),
                                                    )
                                                    .when(is_unknown, |d2| {
                                                        d2.child(
                                                            div()
                                                                .text_size(px(FONT_SM))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.danger,
                                                                ))
                                                                .child(
                                                                    backup::format_restore_unknown_status(
                                                                        j.id,
                                                                        j.message.as_deref(),
                                                                        locale,
                                                                    ),
                                                                ),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_MD))
                                                    .flex_shrink_0()
                                                    .when(is_active_job, |d2| {
                                                        d2.child(
                                                            Button::new((
                                                                "rst-job-cancel",
                                                                jid as usize,
                                                            ))
                                                            .danger()
                                                            .small()
                                                            .icon(IconName::Square)
                                                            .label(
                                                                BackupMsg::BtnCancelRestore
                                                                    .get(locale),
                                                            )
                                                            .disabled(busy_restore)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.cancel_restore_job(
                                                                        jid, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .w(px(84.0))
                                                            .child(progress_bar(
                                                                ("rst-job-prog", j.id as usize),
                                                                Some(pct),
                                                                status_hex,
                                                                5.0,
                                                            )),
                                                    )
                                                    .child(tinted_badge(
                                                        j.status.clone(),
                                                        status_hex,
                                                        tokens,
                                                    )),
                                            )
                                    }))
                                    .into_any_element()
                            })
                    }),
            )
    }

    fn render_storage_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let profiles = self.storage_profiles.clone();
        let entity = cx.entity().clone();

        let protocol_select =
            styled_form_select(&self.sp_type_select, tokens, false).id("sp-type-select");

        let sftp_auth_select =
            styled_form_select(&self.sp_sftp_auth_select, tokens, false).id("sp-sftp-auth-select");

        let ftp_tls_select =
            styled_form_select(&self.sp_ftp_tls_select, tokens, false).id("sp-ftp-tls-select");

        let skip_verify_box = |id: &'static str, label: &'static str| {
            div()
                .h(px(CONTROL_MD))
                .px(px(SPACE_MD))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .child(
                    Switch::new(id)
                        .checked(self.sp_skip_verify)
                        .color(ThemeTokens::color(tokens.warning))
                        .label(label)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.sp_skip_verify = *checked;
                            cx.notify();
                        })),
                )
        };

        let protocol_desc = match self.sp_type.as_str() {
            "SMB" => Some(BackupMsg::ProtocolDescSmb.get(locale).into()),
            "NFS" => Some(BackupMsg::ProtocolDescNfs.get(locale).into()),
            _ => None,
        };

        div()
            .id("bk-sp-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .child(
                centered_content()
                    .child(section_group(
                        if self.editing_sp_id.is_some() {
                            BackupMsg::FormEditStorageTitle.get(locale)
                        } else {
                            BackupMsg::FormAddStorageTitle.get(locale)
                        },
                        protocol_desc,
                        None,
                        settings_card(tokens)
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldStorageProtocol.get(locale),
                                    protocol_select.into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldStorageName.get(locale),
                                    Input::new(&self.sp_name_input).into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    BackupMsg::FieldHost.get(locale),
                                    Input::new(&self.sp_host_input).into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .w(px(108.0))
                                                .flex_shrink_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_XS))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(BackupMsg::FieldPort.get(locale)),
                                                )
                                                .child(Input::new(&self.sp_port_input)),
                                        )
                                        .child(labeled_field(
                                            BackupMsg::FieldBasePath.get(locale),
                                            Input::new(&self.sp_base_path_input).into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                ),
                        )
                        .when(self.sp_type == "SFTP", |form| {
                            form.child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldUsername.get(locale),
                                        Input::new(&self.sp_user_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldSftpAuthMode.get(locale),
                                        sftp_auth_select.into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .when(self.sp_sftp_auth_mode == "PASSWORD", |f2| {
                                f2.child(
                                    form_row()
                                        .child(labeled_field(
                                            BackupMsg::FieldPassword.get(locale),
                                            Input::new(&self.sp_pass_input)
                                                .mask_toggle()
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            BackupMsg::FieldHostFingerprint.get(locale),
                                            Input::new(&self.sp_fingerprint_input)
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                )
                            })
                            .when(self.sp_sftp_auth_mode == "PRIVATE_KEY", |f2| {
                                f2.child(labeled_field(
                                    BackupMsg::FieldSshPrivateKey.get(locale),
                                    Textarea::new(&self.sp_private_key_input)
                                        .h(px(76.0))
                                        .into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            BackupMsg::FieldKeyPassphrase.get(locale),
                                            Input::new(&self.sp_passphrase_input)
                                                .mask_toggle()
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            BackupMsg::FieldHostFingerprint.get(locale),
                                            Input::new(&self.sp_fingerprint_input)
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                )
                            })
                            .child(labeled_field(
                                BackupMsg::FieldHostSecurity.get(locale),
                                skip_verify_box(
                                    "sp-skip-verify-sftp",
                                    BackupMsg::SwitchSkipSshVerify.get(locale),
                                )
                                .into_any_element(),
                                None,
                                tokens,
                            ))
                        })
                        .when(self.sp_type == "FTP", |form| {
                            form.child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldUsername.get(locale),
                                        Input::new(&self.sp_user_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldPassword.get(locale),
                                        Input::new(&self.sp_pass_input)
                                            .mask_toggle()
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldFtpTlsMode.get(locale),
                                        ftp_tls_select.into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldCertVerify.get(locale),
                                        skip_verify_box(
                                            "sp-skip-verify-ftp",
                                            BackupMsg::SwitchSkipTlsVerify.get(locale),
                                        )
                                        .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .when(self.sp_type == "SMB", |form| {
                            form.child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldUsername.get(locale),
                                        Input::new(&self.sp_user_input).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldPassword.get(locale),
                                        Input::new(&self.sp_pass_input)
                                            .mask_toggle()
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldSmbShare.get(locale),
                                        Input::new(&self.sp_share).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldSmbDomain.get(locale),
                                        Input::new(&self.sp_domain).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .when(self.sp_type == "NFS", |form| {
                            form.child(
                                form_row()
                                    .child(labeled_field(
                                        BackupMsg::FieldNfsExport.get(locale),
                                        Input::new(&self.sp_export).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        BackupMsg::FieldNfsGroups.get(locale),
                                        Input::new(&self.sp_groups).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "UID",
                                        Input::new(&self.sp_uid).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        "GID",
                                        Input::new(&self.sp_gid).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .child(
                            div()
                                .w_full()
                                .pt(px(SPACE_XS))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_MD))
                                .child(
                                    Button::new("sp-test-draft-btn")
                                        .secondary()
                                        .icon(IconName::Plug)
                                        .label(BackupMsg::BtnTestConnection.get(locale))
                                        .loading(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.test_draft_storage_profile(window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .when(self.editing_sp_id.is_some(), |d| {
                                            d.child(
                                                Button::new("sp-cancel-edit")
                                                    .ghost()
                                                    .label(BackupMsg::BtnCancelEdit.get(locale))
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.reset_storage_form(window, cx);
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            Button::new("sp-add-btn")
                                                .primary()
                                                .icon(if self.editing_sp_id.is_some() {
                                                    IconName::Save
                                                } else {
                                                    IconName::Plus
                                                })
                                                .label(if self.editing_sp_id.is_some() {
                                                    BackupMsg::BtnUpdateStorage.get(locale)
                                                } else {
                                                    BackupMsg::BtnSaveStorage.get(locale)
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.save_storage_profile(window, cx);
                                                })),
                                        ),
                                ),
                        ),
                        tokens,
                    ))
                    .child(
                        section_card(tokens)
                            .child(group_header(
                                backup::format_storage_list_header(profiles.len(), locale),
                                None,
                                None,
                                tokens,
                            ))
                            .child(if profiles.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(BackupMsg::StorageEmptyHint.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(profiles.into_iter().map(|sp| {
                                        let spid = sp.id;
                                        let sp_name_del = sp.name.clone();
                                        let sp_edit = sp.clone();
                                        let e_del = entity.clone();
                                        let sp_busy = self.busy;

                                        let more_btn = zql_icon_button(
                                            ("sp-more", spid as usize),
                                            IconName::Ellipsis,
                                        )
                                        .tooltip(BackupMsg::TooltipMoreActions.get(locale))
                                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                                            let e_d = e_del.clone();
                                            let nm = sp_name_del.clone();
                                            menu.min_w(px(200.0)).item(
                                                PopupMenuItem::new(
                                                    BackupMsg::MenuDeleteStorage.get(locale),
                                                )
                                                .icon(IconName::Trash)
                                                .danger()
                                                .disabled(sp_busy)
                                                .on_click(move |_, window, cx| {
                                                    let del_name = nm.clone();
                                                    e_d.update(cx, |this, cx| {
                                                        this.delete_storage_profile_confirmed(
                                                            spid, del_name, window, cx,
                                                        );
                                                    });
                                                }),
                                            )
                                        });

                                        let (proto_lbl, proto_hex) =
                                            storage_protocol_badge_spec_for(
                                                &sp.storage_type,
                                                sp.ftp_tls_mode.as_deref(),
                                                locale,
                                                tokens,
                                            );
                                        let (ready_lbl, ready_hex) =
                                            storage_readiness_badge_spec_for(&sp, locale, tokens);
                                        let skip_v = sp.skip_server_verification;

                                        flat_row(tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(tinted_badge(
                                                        proto_lbl, proto_hex, tokens,
                                                    ))
                                                    .child(match ready_hex {
                                                        Some(c) => {
                                                            tinted_badge(ready_lbl, c, tokens)
                                                        }
                                                        None => neutral_badge(ready_lbl, tokens),
                                                    })
                                                    .when(skip_v, |d| {
                                                        d.child(tinted_badge(
                                                            BackupMsg::BadgeSkipVerify.get(locale),
                                                            tokens.warning,
                                                            tokens,
                                                        ))
                                                    })
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(match sp.port {
                                                                Some(p) => format!(
                                                                    "{} · {}:{}",
                                                                    sp.name, sp.host, p
                                                                ),
                                                                None => format!(
                                                                    "{} · {}",
                                                                    sp.name, sp.host
                                                                ),
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("sp-test", spid as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::Plug)
                                                            .label(
                                                                BackupMsg::BtnTestConnection
                                                                    .get(locale),
                                                            )
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.test_storage_profile(
                                                                        spid, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("sp-edit", spid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label(BackupMsg::BtnEdit.get(locale))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.begin_edit_storage_profile(
                                                                        &sp_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(more_btn),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }

    fn render_native_tools_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(ref resp) = self.native_tools else {
            return PanelLoading::render(BackupMsg::LoadingNativeTools.get(locale), tokens)
                .into_any_element();
        };
        let tools = resp.tools.clone();
        div()
            .id("bk-tools-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .child(
                centered_content().child(section_group(
                    BackupMsg::NativeToolsTitle.get(locale),
                    Some(BackupMsg::NativeToolsDesc.get(locale).into()),
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(neutral_badge(
                                backup::format_native_tools_ready_count(
                                    tools.iter().filter(|t| t.available).count(),
                                    tools.len(),
                                    locale,
                                ),
                                tokens,
                            ))
                            .child(
                                Button::new("bk-redetect")
                                    .secondary()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .label(BackupMsg::BtnRedetect.get(locale))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.detect_native_tools(window, cx);
                                    })),
                            )
                            .into_any_element(),
                    ),
                    settings_card(tokens).child(div().flex().flex_col().children(tools.into_iter().map(|t| {
                        flat_row(tokens)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_2XS))
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(t.display_name),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(backup::format_native_tool_meta(
                                                t.resolved_path.as_deref(),
                                                t.version.as_deref(),
                                                locale,
                                            )),
                                    ),
                            )
                            .child(if t.available {
                                tinted_badge(
                                    BackupMsg::ToolAvailable.get(locale),
                                    tokens.success,
                                    tokens,
                                )
                            } else {
                                neutral_badge(BackupMsg::ToolNotInstalled.get(locale), tokens)
                            })
                    }))),
                    tokens,
                )),
            )
            .into_any_element()
    }
}

impl Render for BackupPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let ent_sub = cx.entity();

        // Full-width segmented sub-tab strip matching `drawer.rs` merged sub-tabs & `mcp_panel.rs`
        let sub_tabs_strip = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(px(SPACE_XL))
            .pb(px(SPACE_MD))
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(SegmentedControl::new("bk-sub-tab-ctrl").md().items(
                BackupSubTab::ALL.into_iter().enumerate().map(|(i, tab)| {
                    let ent = ent_sub.clone();
                    SegmentedOption::new(("bk-sub-pill", i), tab.label_for(locale))
                        .selected(self.sub_tab == tab)
                        .on_select(move |_, cx| {
                            ent.update(cx, |this, cx| {
                                this.sub_tab = tab;
                                this.status_msg = None;
                                cx.notify();
                            });
                        })
                }),
            ))
            .child(
                Button::new("bk-refresh-all")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label(BackupMsg::BtnRefresh.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reload_all(window, cx);
                    })),
            );

        let content = match self.sub_tab {
            BackupSubTab::Tasks => self
                .render_tasks_tab(&tokens, locale, cx)
                .into_any_element(),
            BackupSubTab::History => self
                .render_history_tab(&tokens, locale, cx)
                .into_any_element(),
            BackupSubTab::Restore => self
                .render_restore_tab(&tokens, locale, cx)
                .into_any_element(),
            BackupSubTab::Storage => self
                .render_storage_tab(&tokens, locale, cx)
                .into_any_element(),
            BackupSubTab::NativeTools => self
                .render_native_tools_tab(&tokens, locale, cx)
                .into_any_element(),
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(sub_tabs_strip)
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .px(px(SPACE_XL))
                        .pt(px(SPACE_MD))
                        .flex_shrink_0()
                        .child(
                            div()
                                .w_full()
                                .max_w(px(MGMT_CONTENT_MAX_W))
                                .mx_auto()
                                .child(inline_feedback_banner(ok, msg, &tokens)),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_backup_method_maps_supported_dialects_cleanly() {
        assert_eq!(
            native_backup_method_for_db(DbType::MySql),
            Some("MYSQLDUMP")
        );
        assert_eq!(
            native_backup_method_for_db(DbType::MariaDb),
            Some("MYSQLDUMP")
        );
        assert_eq!(
            native_backup_method_for_db(DbType::PostgreSql),
            Some("PG_DUMP")
        );
        assert_eq!(
            native_backup_method_for_db(DbType::Oracle),
            Some("ORACLE_EXP")
        );
        assert_eq!(
            native_backup_method_for_db(DbType::Dameng),
            Some("ORACLE_EXP")
        );
        assert_eq!(native_backup_method_for_db(DbType::Sqlite), None);
    }

    #[test]
    fn restore_format_detection_and_retention_days_parsing_work() {
        assert_eq!(
            resolve_restore_file_format("/backups/daily.sql", None),
            "SQL"
        );
        assert_eq!(
            resolve_restore_file_format("/backups/pg.dump", None),
            "PG_DUMP"
        );
        assert_eq!(
            resolve_restore_file_format("/backups/ora.dmp", None),
            "ORACLE_DMP"
        );
        assert_eq!(
            resolve_restore_file_format("/backups/daily.sql", Some("PG_DUMP")),
            "PG_DUMP"
        );
        for &loc in Locale::ALL {
            assert_eq!(parse_retention_days_for("", loc).unwrap(), None);
            assert_eq!(parse_retention_days_for("30", loc).unwrap(), Some(30));
            assert!(parse_retention_days_for("0", loc).is_err());
            assert!(parse_retention_days_for("-5", loc).is_err());
        }
        assert_eq!(
            parse_retention_days_for("0", Locale::ZhCn).unwrap_err(),
            "保留天数需为正整数。"
        );
        assert_eq!(
            parse_retention_days_for("0", Locale::ZhTw).unwrap_err(),
            "保留天數須為正整數。"
        );
        assert_eq!(
            parse_retention_days_for("0", Locale::En).unwrap_err(),
            "Retention days must be a positive integer."
        );
    }

    #[test]
    fn storage_protocol_and_mount_501_boundary_specs_distinguish_security_modes() {
        let light = ThemeTokens::light();
        assert_eq!(
            storage_protocol_badge_spec_for("FTP", Some("NONE"), Locale::ZhCn, &light),
            ("FTP · 明文".to_string(), light.warning)
        );
        assert_eq!(
            storage_protocol_badge_spec_for("FTP", Some("NONE"), Locale::ZhTw, &light),
            ("FTP · 明文".to_string(), light.warning)
        );
        assert_eq!(
            storage_protocol_badge_spec_for("FTP", Some("NONE"), Locale::En, &light),
            ("FTP · Plain".to_string(), light.warning)
        );
        for &loc in Locale::ALL {
            assert_eq!(
                storage_protocol_badge_spec_for("FTP", Some("EXPLICIT"), loc, &light),
                ("FTPS · TLS".to_string(), light.object_matview)
            );
            assert_eq!(
                storage_protocol_badge_spec_for("LOCAL", None, loc, &light),
                ("LOCAL".to_string(), light.success)
            );
        }
        assert!(is_mount_only_storage_501("SMB", None, None));
        assert!(is_mount_only_storage_501("NFS", None, Some("   ")));
        assert!(!is_mount_only_storage_501("SMB", Some("backups"), None));
        assert!(!is_mount_only_storage_501("SFTP", None, None));

        let sample_sp = StorageProfileRecord {
            id: 1,
            name: "nas".into(),
            storage_type: "SMB".into(),
            host: "10.0.0.20".into(),
            port: Some(445),
            base_path: None,
            username: None,
            has_password: false,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            has_private_key: false,
            has_private_key_passphrase: false,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
            last_test_status: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(
            storage_readiness_badge_spec_for(&sample_sp, Locale::ZhCn, &light),
            ("挂载点模式 (未配直连 -> 501)", Some(light.warning))
        );
        assert_eq!(
            storage_readiness_badge_spec_for(&sample_sp, Locale::ZhTw, &light),
            ("掛載點模式 (未設直連 -> 501)", Some(light.warning))
        );
        assert_eq!(
            storage_readiness_badge_spec_for(&sample_sp, Locale::En, &light),
            ("Mount-only (no direct config -> 501)", Some(light.warning))
        );
    }

    #[test]
    fn storage_protocol_transition_clears_port_and_password_only_when_protocol_changes() {
        let mut proto = "SFTP".to_string();
        let mut port = "22".to_string();
        let mut pass = "secret-pass".to_string();

        // Re-selecting same protocol preserves user inputs.
        assert!(!apply_storage_protocol_transition(
            &mut proto, "SFTP", &mut port, &mut pass
        ));
        assert_eq!(proto, "SFTP");
        assert_eq!(port, "22");
        assert_eq!(pass, "secret-pass");

        // Switching protocol updates protocol and clears port & password.
        assert!(apply_storage_protocol_transition(
            &mut proto, "FTP", &mut port, &mut pass
        ));
        assert_eq!(proto, "FTP");
        assert!(port.is_empty());
        assert!(pass.is_empty());
    }

    #[test]
    fn backup_method_and_restore_conflict_items_preserve_dialect_and_danger_tone() {
        let sqlite_items = build_backup_method_items(Some(DbType::Sqlite), "SQL", Locale::ZhCn);
        assert_eq!(sqlite_items.len(), 1);
        assert_eq!(sqlite_items[0].value, "SQL");

        let pg_items = build_backup_method_items(Some(DbType::PostgreSql), "SQL", Locale::En);
        assert_eq!(pg_items.len(), 2);
        assert_eq!(pg_items[1].value, "PG_DUMP");

        let conflicts = build_restore_conflict_items(Locale::ZhCn);
        assert_eq!(conflicts.len(), 3);
        assert_eq!(conflicts[0].tone, SelectTone::Normal);
        assert_eq!(conflicts[1].tone, SelectTone::Normal);
        assert_eq!(conflicts[2].tone, SelectTone::Danger);
    }

    #[test]
    fn storage_draft_secrets_never_exfiltrate_to_changed_host() {
        let saved = StorageProfileRecord {
            id: 5,
            name: "prod-sftp".into(),
            storage_type: "SFTP".into(),
            host: "backup.internal".into(),
            port: Some(22),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            has_password: true,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: Some("PASSWORD".into()),
            has_private_key: false,
            has_private_key_passphrase: false,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
            last_test_status: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let secrets = StorageProfileSecrets {
            password: Some("sftp-secret-pw".into()),
            private_key: None,
            private_key_passphrase: None,
        };
        // Same target preserves stored secret.
        let same_draft = StorageProfileRequest {
            name: "prod-sftp".into(),
            storage_type: "SFTP".into(),
            host: "backup.internal".into(),
            port: Some(22),
            username: Some("backup".into()),
            ..Default::default()
        };
        let resolved =
            resolve_storage_draft_secrets(&saved, &secrets, &same_draft, Locale::En).unwrap();
        assert_eq!(resolved.password.as_deref(), Some("sftp-secret-pw"));

        // Changed host with empty password MUST be rejected (P1-06).
        let changed_host = StorageProfileRequest {
            host: "attacker.example".into(),
            ..same_draft.clone()
        };
        assert!(
            resolve_storage_draft_secrets(&saved, &secrets, &changed_host, Locale::En).is_err()
        );

        // Changed host with explicitly re-entered password succeeds with ONLY the new password.
        let reentered = StorageProfileRequest {
            host: "new-backup.internal".into(),
            password: Some("fresh-pw".into()),
            ..same_draft.clone()
        };
        let resolved_new =
            resolve_storage_draft_secrets(&saved, &secrets, &reentered, Locale::En).unwrap();
        assert_eq!(resolved_new.password.as_deref(), Some("fresh-pw"));

        // Downgrading skip_server_verification (false -> true) MUST be rejected.
        let downgrade_verify = StorageProfileRequest {
            skip_server_verification: true,
            ..same_draft.clone()
        };
        assert!(
            resolve_storage_draft_secrets(&saved, &secrets, &downgrade_verify, Locale::En).is_err()
        );

        // Tampering server_fingerprint MUST be rejected.
        let tamper_fp = StorageProfileRequest {
            server_fingerprint: Some("SHA256:evil".into()),
            ..same_draft
        };
        assert!(resolve_storage_draft_secrets(&saved, &secrets, &tamper_fp, Locale::En).is_err());

        // Downgrading FTP TLS mode (EXPLICIT -> NONE) MUST be rejected.
        let saved_ftps = StorageProfileRecord {
            storage_type: "FTP".into(),
            port: Some(21),
            ftp_tls_mode: Some("EXPLICIT".into()),
            sftp_auth_mode: None,
            ..saved.clone()
        };
        let downgrade_ftps = StorageProfileRequest {
            name: "prod-ftps".into(),
            storage_type: "FTP".into(),
            host: "backup.internal".into(),
            port: Some(21),
            username: Some("backup".into()),
            ftp_tls_mode: Some("NONE".into()),
            ..Default::default()
        };
        assert!(
            resolve_storage_draft_secrets(&saved_ftps, &secrets, &downgrade_ftps, Locale::En)
                .is_err()
        );

        // Changing host and pasting a NEW passphrase-less private key when saved profile had a
        // passphrase-protected private key MUST succeed without leaking old secrets.
        let saved_key_profile = StorageProfileRecord {
            has_password: false,
            sftp_auth_mode: Some("PRIVATE_KEY".into()),
            has_private_key: true,
            has_private_key_passphrase: true,
            ..saved
        };
        let saved_key_secrets = StorageProfileSecrets {
            password: Some("legacy-pw".into()),
            private_key: Some("OLD_KEY".into()),
            private_key_passphrase: Some("OLD_PP".into()),
        };
        let new_host_unencrypted_key = StorageProfileRequest {
            name: "prod-sftp".into(),
            storage_type: "SFTP".into(),
            host: "dr-backup.internal".into(),
            port: Some(22),
            username: Some("backup".into()),
            sftp_auth_mode: Some("PRIVATE_KEY".into()),
            private_key: Some("FRESH_UNENCRYPTED_KEY".into()),
            private_key_passphrase: None,
            ..Default::default()
        };
        let resolved_key = resolve_storage_draft_secrets(
            &saved_key_profile,
            &saved_key_secrets,
            &new_host_unencrypted_key,
            Locale::En,
        )
        .expect("fresh passphrase-less key on new host should succeed");
        assert_eq!(resolved_key.password, None);
        assert_eq!(
            resolved_key.private_key.as_deref(),
            Some("FRESH_UNENCRYPTED_KEY")
        );
        assert_eq!(resolved_key.private_key_passphrase, None);

        // Changing host and switching SFTP auth mode to PASSWORD with a fresh password succeeds
        // and never leaks the previously saved private key/passphrase.
        let new_host_switch_to_pw = StorageProfileRequest {
            name: "prod-sftp".into(),
            storage_type: "SFTP".into(),
            host: "dr-backup.internal".into(),
            port: Some(22),
            username: Some("backup".into()),
            sftp_auth_mode: Some("PASSWORD".into()),
            password: Some("BRAND_NEW_PW".into()),
            ..Default::default()
        };
        let resolved_pw = resolve_storage_draft_secrets(
            &saved_key_profile,
            &saved_key_secrets,
            &new_host_switch_to_pw,
            Locale::En,
        )
        .expect("switching to password on new host should succeed");
        assert_eq!(resolved_pw.password.as_deref(), Some("BRAND_NEW_PW"));
        assert_eq!(resolved_pw.private_key, None);
        assert_eq!(resolved_pw.private_key_passphrase, None);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn retention_days_store_persists_per_task_and_never_falls_back_to_unrelated_form() {
        let dir = std::env::temp_dir().join(format!("zql-ret-days-{}", uuid::Uuid::new_v4()));
        let path = dir.join("backup-retention-days.json");
        let mut map = HashMap::new();
        map.insert(101_i64, 30_u32);
        save_retention_days_store(&path, &map).expect("save store");
        let loaded = load_retention_days_store(&path);
        assert_eq!(resolve_task_retention_days(&loaded, 101, None), Some(30));
        // Unconfigured task 202 returns None (no cross-task bleed).
        assert_eq!(resolve_task_retention_days(&loaded, 202, None), None);
        assert_eq!(
            resolve_task_retention_days(&loaded, 202, Some(14)),
            Some(14)
        );
        let _ = std::fs::remove_dir_all(&dir);

        // retention_count rejects <= 0 and garbage.
        assert_eq!(parse_retention_count_for("", Locale::En).unwrap(), None);
        assert_eq!(parse_retention_count_for("7", Locale::En).unwrap(), Some(7));
        assert!(parse_retention_count_for("0", Locale::En).is_err());
        assert!(parse_retention_count_for("-3", Locale::En).is_err());
        assert!(parse_retention_count_for("abc", Locale::En).is_err());
    }

    #[test]
    fn timezone_presets_and_unknown_restore_detection_work() {
        use zql_core::i18n::contains_cjk;
        for &loc in Locale::ALL {
            let items = build_schedule_timezone_items("Asia/Tokyo", Some("Pacific/Auckland"), loc);
            assert_eq!(items[0].value, "Asia/Tokyo");
            assert_eq!(items[1].value, "Pacific/Auckland");
            assert!(items.iter().any(|i| i.value == "UTC"));
            if loc == Locale::En {
                for it in &items {
                    assert!(!contains_cjk(it.label.as_ref()));
                }
            }
        }
        let unknown_job = RestoreJobRecord {
            id: 9,
            source_kind: "UPLOAD".into(),
            source_id: 0,
            source_name: "prod.sql".into(),
            source_file_path: "/tmp/prod.sql".into(),
            source_checksum: None,
            file_format: "SQL".into(),
            source_db_type: None,
            target_connection_id: 1,
            target_db_type: "POSTGRESQL".into(),
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            status: "UNKNOWN".into(),
            phase: Some("UNKNOWN".into()),
            progress_current: 10,
            progress_total: 10,
            message: Some("COMMIT disconnected".into()),
            cancel_requested: false,
            actor: "desktop".into(),
            started_at: None,
            finished_at: None,
            created_at: String::new(),
        };
        assert!(is_restore_job_unknown(&unknown_job));
    }
}
