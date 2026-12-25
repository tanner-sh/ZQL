use crate::i18n::backup::{self, BackupMsg};
use crate::runtime::{
    delete_backup_history, ensure_production_confirmation, list_restore_jobs, request_confirmation,
    run_on_tokio, update_weak,
};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        IndexPath, Sizable as _,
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
use std::path::PathBuf;
use std::sync::Arc;
use zql_core::i18n::{Locale, current_locale};
use zql_core::{BackupTask, DbType, ErrorCode, RestoreConflictMode};
use zql_ops::{
    AppServices, BackupStorageRegistry, BackupVerificationResponse, NativeToolsResponse,
    RestoreNativeOptions, RestorePreflightResponse, RestoreStartRequest,
    detect_restore_file_format, preview_cron_schedule,
};
use zql_store::{
    BackupHistoryRecord, BackupTaskRequest, RestoreJobRecord, StorageProfileRecord,
    StorageProfileRequest, StorageProfileSecrets,
};
use zql_ui_shell::{
    AppState, CONTROL_MD, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, FONT_XS,
    MGMT_CONTENT_MAX_W, PanelEmpty, PanelLoading, ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, SegmentedControl, SegmentedOption, SelectTone, ThemeTokens,
    ToneSelectItem, WorkbenchEvent, active_mono_font, callout_box, callout_row, centered_content,
    control_well_bg, flat_row, form_row, form_section, format_byte_size, group_header,
    inline_feedback_banner, labeled_field, labeled_field_with_action, mono_code_badge,
    neutral_badge, panel_toolbar, progress_bar, section_card, status_beacon, styled_form_select,
    tinted_badge, zql_icon_button,
};

const STORAGE_PROTOCOL_OPTIONS: &[&str] = &["SFTP", "FTP", "SMB", "NFS"];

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

/// Map a remote storage protocol (+ FTP TLS mode) to a semantic label and accent color using `current_locale()`.
pub fn storage_protocol_badge_spec(
    storage_type: &str,
    ftp_tls_mode: Option<&str>,
    tokens: &ThemeTokens,
) -> (String, u32) {
    storage_protocol_badge_spec_for(storage_type, ftp_tls_mode, current_locale(), tokens)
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

/// Evaluate readiness or HTTP `501` mount-point boundary status for a `StorageProfileRecord` using `current_locale()`.
pub fn storage_readiness_badge_spec(
    sp: &StorageProfileRecord,
    tokens: &ThemeTokens,
) -> (&'static str, Option<u32>) {
    storage_readiness_badge_spec_for(sp, current_locale(), tokens)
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

/// Parse optional positive integer `retention_days` from form text using `current_locale()`.
pub fn parse_retention_days(raw: &str) -> Result<Option<u32>, String> {
    parse_retention_days_for(raw, current_locale())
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

    pub fn label(self) -> &'static str {
        self.label_for(current_locale())
    }
}

/// 5-tab Backup & Restore management panel: Tasks, History (+SHA-256 Verify),
/// Restore Center (+Preflight + implicit-DDL warning), File Services (SMB/NFS/FTP/SFTP),
/// and Native CLI Tools auto-detection.
pub struct BackupPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    sub_tab: BackupSubTab,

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
    task_scope: String,  // FULL | SCHEMA | TABLES
    task_scope_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    task_method: String, // SQL | MYSQLDUMP | PG_DUMP | ORACLE_EXP
    task_method_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    last_method_db_type: Option<DbType>,
    task_schema_input: Entity<InputState>,
    task_tables_input: Entity<InputState>,
    task_cron_input: Entity<InputState>,
    task_tz_input: Entity<InputState>,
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
    restore_conflict_mode: RestoreConflictMode,
    restore_conflict_select: Entity<SelectState<SearchableVec<ToneSelectItem<RestoreConflictMode>>>>,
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
        services: Arc<AppServices>,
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
            InputState::new(window, cx)
                .placeholder(BackupMsg::PlaceholderRestoreFile.get(locale))
        });
        let restore_input_sub =
            cx.subscribe_in(&restore_file_input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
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
            |this, _, ev: &SelectEvent<SearchableVec<ToneSelectItem<RestoreConflictMode>>>, _, cx| {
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
        let env_retention_days = std::env::var("ZQL_BACKUP_RETENTION_DAYS")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&d| d > 0);
        let mut view = Self {
            services,
            app_state,
            sub_tab: BackupSubTab::Tasks,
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
            task_tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskTz.get(locale))
                    .default_value("Asia/Shanghai")
            }),
            task_retention_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskRetentionCount.get(locale))
                    .default_value("10")
            }),
            task_retention_days_input: cx.new(|cx| {
                let mut st = InputState::new(window, cx)
                    .placeholder(BackupMsg::PlaceholderTaskRetentionDays.get(locale));
                if let Some(days) = env_retention_days {
                    st = st.default_value(days.to_string());
                }
                st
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

    fn sync_storage_select(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let active_db_type = self.app_state.read(cx).active_connection().map(|c| c.db_type);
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
            s.set_items(SearchableVec::new(build_backup_scope_items(locale)), window, cx);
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
            s.set_items(SearchableVec::new(build_sftp_auth_items(locale)), window, cx);
            s.set_selected_value(&cur_sftp_auth, window, cx);
        });

        let cur_ftp_tls = self.sp_ftp_tls_mode.clone();
        self.sp_ftp_tls_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(build_ftp_tls_items(locale)), window, cx);
            s.set_selected_value(&cur_ftp_tls, window, cx);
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
        let inputs: [(&Entity<InputState>, BackupMsg); 24] = [
            (&self.task_name_input, BackupMsg::PlaceholderTaskName),
            (&self.task_schema_input, BackupMsg::PlaceholderTaskSchema),
            (&self.task_tables_input, BackupMsg::PlaceholderTaskTables),
            (&self.task_cron_input, BackupMsg::PlaceholderTaskCron),
            (&self.task_tz_input, BackupMsg::PlaceholderTaskTz),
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
            (&self.sp_passphrase_input, BackupMsg::PlaceholderSpPassphrase),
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
        let services = self.services.clone();
        self.tasks = services.ops.backup.list_tasks(conn_id).unwrap_or_default();
        self.history = services.ops.backup.list_history(None, 200).unwrap_or_default();
        self.restore_jobs = list_restore_jobs(&services.store, 50).unwrap_or_default();
        self.storage_profiles = services.store.list_storage_profiles().unwrap_or_default();
        self.sync_storage_select(locale, window, cx);
        self.sync_task_method_select(locale, window, cx);
        self.detect_native_tools(window, cx);
        cx.notify();
    }

    fn detect_native_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let resp =
                run_on_tokio(async move { services.ops.native_tools.detect_all().await }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.native_tools = Some(resp);
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_cron(&mut self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let expr = self.task_cron_input.read(cx).value().trim().to_string();
        let tz = self.task_tz_input.read(cx).value().trim().to_string();
        match preview_cron_schedule(&expr, if tz.is_empty() { None } else { Some(&tz) }, 5) {
            Ok(runs) => {
                self.cron_preview = runs;
                self.status_msg = Some((
                    true,
                    BackupMsg::StatusCronValidPreview.get(locale).into(),
                ));
            }
            Err(err) => {
                self.cron_preview.clear();
                self.status_msg = Some((false, err.message));
            }
        }
        cx.notify();
    }

    fn begin_edit_task(&mut self, task: &BackupTask, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.task_scope = task.scope.clone();
        self.task_scope_select
            .update(cx, |s, cx| s.set_selected_value(&self.task_scope, window, cx));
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
        self.task_tz_input.update(cx, |i, cx| {
            i.set_value(
                task.schedule_zone
                    .clone()
                    .unwrap_or_else(|| "Asia/Shanghai".into()),
                window,
                cx,
            );
        });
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
        self.status_msg = Some((
            true,
            backup::format_editing_backup_task(&task.name, locale),
        ));
        cx.notify();
    }

    fn reset_task_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.editing_task_id = None;
        self.task_enabled = true;
        self.task_scope = "FULL".into();
        self.task_scope_select
            .update(cx, |s, cx| s.set_selected_value(&self.task_scope, window, cx));
        self.task_method = "SQL".into();
        self.sync_task_method_select(locale, window, cx);
        self.task_storage_id = None;
        self.task_storage_select
            .update(cx, |s, cx| s.set_selected_value(&None, window, cx));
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
        let req = BackupTaskRequest {
            name: task.name.clone(),
            connection_id: task.connection_id,
            scope: task.scope.clone(),
            schema_name: task.schema_name.clone(),
            table_name: task.table_name.clone(),
            table_names: task.table_names.clone(),
            backup_method: task.backup_method.clone(),
            tool_path: task.tool_path.clone(),
            extra_args: task.extra_args.clone(),
            native_connect_name: task.native_connect_name.clone(),
            cron: task.cron.clone(),
            schedule_zone: task.schedule_zone.clone(),
            retention_count: task.retention_count,
            storage_profile_id: task.storage_profile_id,
            remote_path: task.remote_path.clone(),
            enabled: !task.enabled,
        };
        match self
            .services
            .ops
            .backup
            .save_task(Some(task.id), &req, "desktop")
        {
            Ok(updated) => {
                let locale = self.app_state.read(cx).locale();
                self.status_msg = Some((
                    true,
                    backup::format_task_toggled(updated.enabled, &updated.name, locale),
                ));
                self.reload_all(window, cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn cancel_backup_run(
        &mut self,
        rec: BackupHistoryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let cancelled =
                run_on_tokio(async move { services.ops.backup.cancel_run(&rec).await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.status_msg = Some((
                    cancelled,
                    if cancelled {
                        BackupMsg::StatusCancelRequested.get(locale).into()
                    } else {
                        BackupMsg::StatusCancelUnavailable.get(locale).into()
                    },
                ));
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
        let retention = self
            .task_retention_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .ok();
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

        let req = BackupTaskRequest {
            name,
            connection_id: conn_id,
            scope: self.task_scope.clone(),
            schema_name: opt(&self.task_schema_input),
            table_name: table_names.first().cloned(),
            table_names,
            backup_method: effective_method,
            cron: opt(&self.task_cron_input),
            schedule_zone: opt(&self.task_tz_input),
            retention_count: retention,
            storage_profile_id: self.task_storage_id,
            remote_path: opt(&self.task_remote_path_input),
            enabled: self.task_enabled,
            ..Default::default()
        };

        let editing = self.editing_task_id;
        match self.services.ops.backup.save_task(editing, &req, "desktop") {
            Ok(task) => {
                if let Some(days) = retention_days {
                    self.task_retention_days_map.insert(task.id, days);
                } else {
                    self.task_retention_days_map.remove(&task.id);
                }
                self.status_msg = Some((
                    true,
                    backup::format_task_saved(editing.is_some(), &task.name, locale),
                ));
                self.reset_task_form(window, cx);
                self.reload_all(window, cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn effective_retention_days_for_task(&self, task_id: i64, cx: &Context<Self>) -> Option<u32> {
        if let Some(&days) = self.task_retention_days_map.get(&task_id) {
            return Some(days);
        }
        let form_raw = self.task_retention_days_input.read(cx).value().to_string();
        if let Ok(Some(days)) = parse_retention_days(&form_raw) {
            return Some(days);
        }
        std::env::var("ZQL_BACKUP_RETENTION_DAYS")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&d| d > 0)
    }

    fn prune_task_retention(
        &mut self,
        task: &BackupTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let keep_count = task.retention_count.filter(|&k| k > 0).map(|k| k as usize);
        let retention_days = self.effective_retention_days_for_task(task.id, cx);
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
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let pruned = run_on_tokio(async move {
                services
                    .ops
                    .backup
                    .prune_retention(tid, keep_count, retention_days)
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                this.status_msg = Some((
                    true,
                    backup::format_retention_pruned(&tname, pruned, retention_days, locale),
                ));
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn run_backup_now(&mut self, task_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let keep_count = self
            .tasks
            .iter()
            .find(|t| t.id == task_id)
            .and_then(|t| t.retention_count)
            .filter(|&k| k > 0)
            .map(|k| k as usize);
        let retention_days = self.effective_retention_days_for_task(task_id, cx);
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let rec = services.ops.backup.run_task(task_id, "desktop").await?;
                let pruned = if rec.status == "SUCCESS" && retention_days.is_some() {
                    services
                        .ops
                        .backup
                        .prune_retention(task_id, keep_count, retention_days)
                        .await
                } else {
                    0
                };
                Ok::<_, zql_core::ZqlError>((rec, pruned))
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok((rec, pruned)) => {
                        this.status_msg = Some((
                            rec.status == "SUCCESS",
                            backup::format_backup_run_done(
                                &rec.status,
                                rec.file_path.as_deref().unwrap_or("-"),
                                pruned,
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
        self.busy = true;
        self.last_verify = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.ops.backup.verify_history(&rec, "desktop").await })
                    .await;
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
            let v = self.restore_ns_map_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let explicit_format = self.restore_format_override.clone();
        let conflict_mode = self.restore_conflict_mode;

        self.busy = true;
        self.restore_preflight = None;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .restore
                    .preflight_inspect(
                        &PathBuf::from(&path),
                        conn_id,
                        None,
                        explicit_format.as_deref(),
                        ns_map.as_deref(),
                        Some(conflict_mode),
                    )
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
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
            let v = self.restore_ns_map_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let profile = self.app_state.read(cx).connection_by_id(conn_id).cloned();
        let conn_name = profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let source_kind = self.restore_source_kind.clone();
        let source_id = self.restore_source_id;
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

        let services = self.services.clone();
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

            let req = RestoreStartRequest {
                source_kind,
                source_id,
                source_name,
                source_file_path: path,
                target_connection_id: conn_id,
                conflict_mode: conflict_mode.code().to_string(),
                namespace_mapping: ns_map,
                production_confirmation: prod_confirm,
                actor: Some("desktop".into()),
            };

            let run_once = |svc: Arc<AppServices>,
                            r: RestoreStartRequest,
                            opts: RestoreNativeOptions,
                            unscoped: bool| async move {
                if submit_background {
                    svc.ops
                        .restore
                        .submit_with_options(&r, unscoped, opts, None)
                        .await
                } else {
                    svc.ops
                        .restore
                        .execute_restore_with_options(&r, unscoped, &opts)
                        .await
                }
            };

            let first_res = run_on_tokio(run_once(
                services.clone(),
                req.clone(),
                native_opts.clone(),
                false,
            ))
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
                        run_on_tokio(run_once(services, req, native_opts, true)).await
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
                match res {
                    Ok(job) => {
                        let ok = matches!(job.status.as_str(), "SUCCESS" | "RUNNING" | "QUEUED");
                        let label = backup::format_restore_job_status(
                            submit_background,
                            job.id,
                            &job.status,
                            locale,
                        );
                        this.status_msg = Some((ok, label));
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
        self.sp_pass_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.sp_private_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.sp_passphrase_input
            .update(cx, |i, cx| i.set_value("", window, cx));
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
        let res = match self.editing_sp_id {
            Some(id) => self.services.store.update_storage_profile(id, &req),
            None => self.services.store.create_storage_profile(&req),
        };
        match res {
            Ok(sp) => {
                self.status_msg = Some((
                    true,
                    backup::format_storage_profile_saved(
                        self.editing_sp_id.is_some(),
                        &sp.name,
                        locale,
                    ),
                ));
                self.reset_storage_form(window, cx);
                self.reload_all(window, cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn test_draft_storage_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let existing_secrets = editing_id
                    .and_then(|id| services.store.get_storage_profile_secrets(id).ok())
                    .unwrap_or_default();
                let secrets = StorageProfileSecrets {
                    password: req.password.clone().or(existing_secrets.password),
                    private_key: req.private_key.clone().or(existing_secrets.private_key),
                    private_key_passphrase: req
                        .private_key_passphrase
                        .clone()
                        .or(existing_secrets.private_key_passphrase),
                };
                let draft_profile = StorageProfileRecord {
                    id: editing_id.unwrap_or(0),
                    name: req.name,
                    storage_type: req.storage_type,
                    host: req.host,
                    port: req.port,
                    base_path: req.base_path,
                    username: req.username,
                    has_password: secrets.password.is_some(),
                    smb_share: req.smb_share,
                    smb_domain: req.smb_domain,
                    nfs_export_path: req.nfs_export_path,
                    nfs_uid: req.nfs_uid,
                    nfs_gid: req.nfs_gid,
                    nfs_groups: req.nfs_groups,
                    ftp_tls_mode: req.ftp_tls_mode,
                    sftp_auth_mode: req.sftp_auth_mode,
                    has_private_key: secrets.private_key.is_some(),
                    has_private_key_passphrase: secrets.private_key_passphrase.is_some(),
                    server_fingerprint: req.server_fingerprint,
                    skip_server_verification: req.skip_server_verification,
                    enabled: true,
                    last_test_status: None,
                    last_test_message: None,
                    last_tested_at: None,
                    created_at: String::new(),
                    updated_at: String::new(),
                };
                let storage = BackupStorageRegistry::for_profile(draft_profile, secrets)?;
                storage.test_connection().await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(msg) => {
                        this.status_msg = Some((true, backup::format_draft_test_passed(&msg, locale)));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_storage_profile(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let profile = services.store.get_storage_profile(id)?;
                let secrets = services.store.get_storage_profile_secrets(id)?;
                let storage = BackupStorageRegistry::for_profile(profile, secrets)?;
                storage.test_connection().await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => this.status_msg = Some((true, msg)),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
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

        let active_db_type = self.app_state.read(cx).active_connection().map(|c| c.db_type);
        let method_items = build_backup_method_items(active_db_type, &self.task_method, locale);

        let scope_select = styled_form_select(&self.task_scope_select, tokens, false)
            .id("bk-sc-select");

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
                    .child(
                        form_section(
                            if self.editing_task_id.is_some() {
                                BackupMsg::FormEditTaskTitle.get(locale)
                            } else {
                                BackupMsg::FormNewTaskTitle.get(locale)
                            },
                            None,
                            tokens,
                        )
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
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.preview_cron(cx);
                                        }))
                                        .into_any_element(),
                                    Input::new(&self.task_cron_input).into_any_element(),
                                    cron_hint.filter(|_| self.cron_preview.is_empty()),
                                    tokens,
                                ))
                                .child(labeled_field(
                                    BackupMsg::FieldScheduleZone.get(locale),
                                    Input::new(&self.task_tz_input).into_any_element(),
                                    None,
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
                    )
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
                                                menu.min_w(px(220.0))
                                                    .item(
                                                        PopupMenuItem::new(if enabled {
                                                            BackupMsg::MenuDisableSchedule
                                                                .get(locale)
                                                        } else {
                                                            BackupMsg::MenuEnableSchedule
                                                                .get(locale)
                                                        })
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
                                                        .on_click(move |_, window, cx| {
                                                            e3.update(cx, |this, cx| {
                                                                let _ = this
                                                                    .services
                                                                    .ops
                                                                    .backup
                                                                    .delete_task(
                                                                        tid, "desktop",
                                                                    );
                                                                this.reload_all(window, cx);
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
                        let fp_copy = fp.clone();
                        let fp_restore = fp.clone();
                        let e_menu = entity.clone();

                        let more_btn = zql_icon_button(
                            ("bkh-more", hid as usize),
                            IconName::Ellipsis,
                        )
                        .tooltip(BackupMsg::TooltipMoreActions.get(locale))
                        .dropdown_menu(move |menu: PopupMenu, _, _| {
                            let fp_c = fp_copy.clone();
                            let e_del = e_menu.clone();
                            menu.min_w(px(200.0))
                                .item(
                                    PopupMenuItem::new(
                                        BackupMsg::MenuCopyArtifactPath.get(locale),
                                    )
                                    .icon(IconName::Copy)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            fp_c.clone(),
                                        ));
                                    }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(
                                        BackupMsg::MenuDeleteHistory.get(locale),
                                    )
                                    .icon(IconName::Trash)
                                    .danger()
                                    .on_click(move |_, window, cx| {
                                        e_del.update(cx, |this, cx| {
                                            let _ = delete_backup_history(
                                                &this.services.store,
                                                hid,
                                            );
                                            this.reload_all(window, cx);
                                        });
                                    }),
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
                                                        .font_weight(
                                                            gpui_kit::FontWeight::MEDIUM,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text,
                                                        ))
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
            .child(div().flex_1().min_w_0().child(Input::new(&self.restore_file_input)))
            .child(
                Button::new("rst-browse-file")
                    .outline()
                    .icon(IconName::FolderOpen)
                    .label(BackupMsg::BtnChooseFile.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let click_locale = this.app_state.read(cx).locale();
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some(
                                BackupMsg::PromptChooseRestoreFile.get(click_locale).into(),
                            ),
                        });
                        let inp = this.restore_file_input.clone();
                        let weak = cx.entity().downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            if let Ok(Ok(Some(paths))) = rx.await
                                && let Some(first) = paths.into_iter().next()
                            {
                                let p = first.to_string_lossy().to_string();
                                let _ = inp.update_in(cx, |st, window, cx| {
                                    st.set_value(p, window, cx);
                                });
                                update_weak(&weak, cx, |this, window, cx| {
                                    this.restore_source_kind = "UPLOAD".into();
                                    this.restore_source_id = 0;
                                    this.restore_format_override = None;
                                    this.restore_format_select.update(cx, |s, cx| {
                                        s.set_selected_value(&None, window, cx);
                                    });
                                    this.restore_preflight = None;
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    })),
            );

        let format_select = styled_form_select(&self.restore_format_select, tokens, false)
            .id("rst-fmt-select");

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
                    .child(
                        form_section(
                            BackupMsg::FormRestoreConfigTitle.get(locale),
                            Some(BackupMsg::FormRestoreConfigDesc.get(locale).into()),
                            tokens,
                        )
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
                                        .outline()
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
                    )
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
                    .child(
                        section_card(tokens)
                            .child(group_header(
                                backup::format_restore_jobs_header(jobs.len(), locale),
                                None,
                                None,
                                tokens,
                            ))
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
                                        let status_hex = if j.status == "SUCCESS" {
                                            tokens.success
                                        } else if j.status == "FAILED" {
                                            tokens.danger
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
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!(
                                                        "#{} {} → {} ({}/{})",
                                                        j.id,
                                                        j.source_name,
                                                        j.target_db_type,
                                                        j.progress_current,
                                                        j.progress_total
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_MD))
                                                    .flex_shrink_0()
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
                            }),
                    ),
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
                    .child(
                        form_section(
                            if self.editing_sp_id.is_some() {
                                BackupMsg::FormEditStorageTitle.get(locale)
                            } else {
                                BackupMsg::FormAddStorageTitle.get(locale)
                            },
                            protocol_desc,
                            tokens,
                        )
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
                                            Input::new(&self.sp_base_path_input)
                                                .into_any_element(),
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
                                            Input::new(&self.sp_pass_input).into_any_element(),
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
                                        Input::new(&self.sp_pass_input).into_any_element(),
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
                                        Input::new(&self.sp_pass_input).into_any_element(),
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
                                        .outline()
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
                    )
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
                                        let sp_edit = sp.clone();
                                        let e_del = entity.clone();

                                        let more_btn = zql_icon_button(
                                            ("sp-more", spid as usize),
                                            IconName::Ellipsis,
                                        )
                                        .tooltip(BackupMsg::TooltipMoreActions.get(locale))
                                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                                let e_d = e_del.clone();
                                                menu.min_w(px(200.0)).item(
                                                    PopupMenuItem::new(
                                                        BackupMsg::MenuDeleteStorage.get(locale),
                                                    )
                                                    .icon(IconName::Trash)
                                                    .danger()
                                                    .on_click(move |_, window, cx| {
                                                        e_d.update(cx, |this, cx| {
                                                            let _ = this
                                                                .services
                                                                .store
                                                                .delete_storage_profile(spid);
                                                            this.reload_all(window, cx);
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
                                                        proto_lbl,
                                                        proto_hex,
                                                        tokens,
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
                centered_content().child(
                    form_section(
                        BackupMsg::NativeToolsTitle.get(locale),
                        Some(BackupMsg::NativeToolsDesc.get(locale).into()),
                        tokens,
                    )
                    .child(
                        panel_toolbar()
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
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .children(tools.into_iter().map(|t| {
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
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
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
                                        neutral_badge(
                                            BackupMsg::ToolNotInstalled.get(locale),
                                            tokens,
                                        )
                                    })
                            })),
                    ),
                ),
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
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                SegmentedControl::new("bk-sub-tab-ctrl").md().items(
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
                ),
            )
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
            BackupSubTab::Tasks => self.render_tasks_tab(&tokens, locale, cx).into_any_element(),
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
        assert_eq!(native_backup_method_for_db(DbType::MySql), Some("MYSQLDUMP"));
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
        assert_eq!(resolve_restore_file_format("/backups/daily.sql", None), "SQL");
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
        assert_eq!(parse_retention_days("").unwrap(), None);
        assert_eq!(parse_retention_days("30").unwrap(), Some(30));
        assert!(parse_retention_days("0").is_err());
        assert!(parse_retention_days("-5").is_err());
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
        zql_core::i18n::with_locale(Locale::En, || {
            assert_eq!(
                storage_protocol_badge_spec("FTP", Some("NONE"), &light),
                ("FTP · Plain".to_string(), light.warning)
            );
        });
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
}
