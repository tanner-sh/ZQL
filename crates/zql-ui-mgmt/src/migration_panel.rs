use crate::i18n::migration::{
    MigrationMsg, format_artifact_ref, format_artifact_row_meta, format_artifact_selected_label,
    format_artifacts_section_title, format_assess_completed, format_assessment_result_header,
    format_assessment_showing_summary, format_conflict_and_verify_summary, format_job_cancelled,
    format_job_progress, format_jobs_section_title, format_migration_job_summary,
    format_report_save_failed, format_report_saved, format_retry_completed,
    format_sub_tab_artifacts, format_sub_tab_jobs, format_supported_dialects,
    format_table_item_progress, format_table_items_header, format_topological_order,
    format_verified_at, format_verified_diff_tables, format_verified_matched_tables,
    format_verify_completed,
};
use crate::runtime::{ensure_production_confirmation, request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputState},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use zql_client::{FilePickOptions, FileSource, SaveOutcome, WorkbenchClient};
use zql_core::dto::{
    DirectMigrationRequest, ExportArtifactRequest, IdentifierCasePolicy, ImportArtifactRequest,
    MigrationArtifactRecord, MigrationAssessRequest, MigrationAssessment, MigrationItemRecord,
    MigrationJobRecord, MigrationOptions, MigrationVerificationReport, VerificationLevel,
};
use zql_core::i18n::Locale;
use zql_core::{ConnectionProfile, Environment, MigrationConflictMode};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ConnectionSelectCallback, ConnectionSelectOptions, FONT_MD,
    FONT_SM, FONT_XS, ICON_SM, ICON_XS, MGMT_CONTENT_MAX_W, NotificationKind, PanelEmpty,
    SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, SegmentedControl,
    SegmentedOption, SelectTone, ThemeTokens, ToneSelectItem, WorkbenchEvent, action_bar,
    callout_box, callout_row, centered_content, connection_env_badge, connection_select_trigger,
    control_well_bg, db_type_badge_for, flat_row, form_cell, form_row, format_byte_size,
    inline_feedback_banner, labeled_field, list_row, mono_code_badge, neutral_badge, panel_toolbar,
    progress_bar, section_card, section_group, segmented_meter, settings_card, styled_form_select,
    tinted_badge,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationWizardMode {
    DirectOnline,
    ExportArtifact,
    ImportArtifact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MigrationSubTab {
    Wizard,
    Jobs,
    Artifacts,
}

fn wizard_mode_label(mode: MigrationWizardMode, locale: Locale) -> &'static str {
    match mode {
        MigrationWizardMode::DirectOnline => MigrationMsg::ModeDirectOnline.get(locale),
        MigrationWizardMode::ExportArtifact => MigrationMsg::ModeExportArtifact.get(locale),
        MigrationWizardMode::ImportArtifact => MigrationMsg::ModeImportArtifact.get(locale),
    }
}

fn start_button_label(mode: MigrationWizardMode, locale: Locale) -> &'static str {
    match mode {
        MigrationWizardMode::DirectOnline => MigrationMsg::BtnStartDirect.get(locale),
        MigrationWizardMode::ExportArtifact => MigrationMsg::BtnStartExport.get(locale),
        MigrationWizardMode::ImportArtifact => MigrationMsg::BtnStartImport.get(locale),
    }
}

fn conflict_mode_label(mode: MigrationConflictMode, locale: Locale) -> &'static str {
    match mode {
        MigrationConflictMode::Fail => MigrationMsg::ConflictFail.get(locale),
        MigrationConflictMode::Skip => MigrationMsg::ConflictSkip.get(locale),
        MigrationConflictMode::Truncate => MigrationMsg::ConflictTruncate.get(locale),
        MigrationConflictMode::Recreate => MigrationMsg::ConflictRecreate.get(locale),
    }
}

fn case_policy_label(policy: IdentifierCasePolicy, locale: Locale) -> &'static str {
    match policy {
        IdentifierCasePolicy::Preserve => MigrationMsg::CasePreserve.get(locale),
        IdentifierCasePolicy::Lower => MigrationMsg::CaseLower.get(locale),
        IdentifierCasePolicy::Upper => MigrationMsg::CaseUpper.get(locale),
    }
}

fn verify_level_label(level: VerificationLevel, locale: Locale) -> &'static str {
    match level {
        VerificationLevel::None | VerificationLevel::L1Count => {
            MigrationMsg::VerifyL1Count.get(locale)
        }
        VerificationLevel::L2Sampled => MigrationMsg::VerifyL2Sampled.get(locale),
        VerificationLevel::L3FullHash => MigrationMsg::VerifyL3FullHash.get(locale),
    }
}

fn build_wizard_mode_items(locale: Locale) -> Vec<PlainSelectItem<MigrationWizardMode>> {
    [
        MigrationWizardMode::DirectOnline,
        MigrationWizardMode::ExportArtifact,
        MigrationWizardMode::ImportArtifact,
    ]
    .into_iter()
    .map(|m| PlainSelectItem::new(m, wizard_mode_label(m, locale)))
    .collect()
}

fn build_migration_conflict_items(locale: Locale) -> Vec<ToneSelectItem<MigrationConflictMode>> {
    [
        (MigrationConflictMode::Fail, SelectTone::Normal),
        (MigrationConflictMode::Skip, SelectTone::Normal),
        (MigrationConflictMode::Truncate, SelectTone::Danger),
        (MigrationConflictMode::Recreate, SelectTone::Danger),
    ]
    .into_iter()
    .map(|(cm, tone)| ToneSelectItem::new(cm, conflict_mode_label(cm, locale)).tone(tone))
    .collect()
}

fn build_case_policy_items(locale: Locale) -> Vec<PlainSelectItem<IdentifierCasePolicy>> {
    [
        IdentifierCasePolicy::Preserve,
        IdentifierCasePolicy::Lower,
        IdentifierCasePolicy::Upper,
    ]
    .into_iter()
    .map(|cp| PlainSelectItem::new(cp, case_policy_label(cp, locale)))
    .collect()
}

fn build_verify_level_items(locale: Locale) -> Vec<PlainSelectItem<VerificationLevel>> {
    [
        VerificationLevel::L1Count,
        VerificationLevel::L2Sampled,
        VerificationLevel::L3FullHash,
    ]
    .into_iter()
    .map(|vl| PlainSelectItem::new(vl, verify_level_label(vl, locale)))
    .collect()
}

/// Apply a migration wizard mode transition; clears stale `assessment` when switching mode.
pub(crate) fn apply_wizard_mode_transition(
    current: &mut MigrationWizardMode,
    next: MigrationWizardMode,
    assessment: &mut Option<MigrationAssessment>,
) -> bool {
    if *current == next {
        return false;
    }
    *current = next;
    *assessment = None;
    true
}

/// Parse migration worker concurrency strictly: blank -> `None` (backend default),
/// `1..=8` -> `Some(n)`, otherwise localized error (never silently fall back on invalid input).
pub(crate) fn parse_migration_concurrency_for(
    raw: &str,
    locale: Locale,
) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<usize>() {
        Ok(n) if (1..=8).contains(&n) => Ok(Some(n)),
        _ => Err(MigrationMsg::ErrInvalidConcurrency.get(locale).into()),
    }
}

/// Pre-flight validation for starting migration (runs BEFORE any PROD / destructive confirmation).
pub(crate) fn validate_migration_start_inputs(
    mode: MigrationWizardMode,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    artifact_id: Option<i64>,
    concurrency_raw: &str,
    locale: Locale,
) -> Result<Option<usize>, String> {
    match mode {
        MigrationWizardMode::DirectOnline => {
            if source_conn_id.is_none() {
                return Err(MigrationMsg::ErrSelectSourceConn.get(locale).into());
            }
            if target_conn_id.is_none() {
                return Err(MigrationMsg::ErrSelectTargetConn.get(locale).into());
            }
        }
        MigrationWizardMode::ExportArtifact => {
            if source_conn_id.is_none() {
                return Err(MigrationMsg::ErrSelectSourceConn.get(locale).into());
            }
        }
        MigrationWizardMode::ImportArtifact => {
            if artifact_id.is_none() {
                return Err(MigrationMsg::ErrSelectArtifact.get(locale).into());
            }
            if target_conn_id.is_none() {
                return Err(MigrationMsg::ErrSelectTargetConn.get(locale).into());
            }
        }
    }
    parse_migration_concurrency_for(concurrency_raw, locale)
}

fn is_migration_job_cancellable(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_uppercase().as_str(),
        "RUNNING" | "QUEUED" | "PENDING"
    )
}

/// Parse lines of `table.column=TARGET_TYPE` into a `BTreeMap`.
pub fn parse_column_type_overrides(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }
    map
}

/// Full 11-dialect Heterogeneous Database Migration Panel:
/// Direct Online / Export `.zqlpkg` / Import `.zqlpkg` wizard, Assessment & type mapping overrides,
/// Execution monitor with checkpoint `retry_failed` & cancel, and `L1`/`L2`/`L3_FULL_HASH`
/// verification + Markdown report export.
pub struct MigrationPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    sub_tab: MigrationSubTab,
    wizard_step: usize,
    dialect_count: usize,
    reload_revision: u64,
    mode: MigrationWizardMode,
    mode_select: Entity<SelectState<SearchableVec<PlainSelectItem<MigrationWizardMode>>>>,

    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    selected_artifact_id: Option<i64>,
    artifact_select: Entity<SelectState<SearchableVec<PlainSelectItem<i64>>>>,
    artifact_select_dirty: bool,
    src_schema_input: Entity<InputState>,
    dst_schema_input: Entity<InputState>,
    tables_input: Entity<InputState>,
    artifact_name_input: Entity<InputState>,
    concurrency_input: Entity<InputState>,
    overrides_editor: Entity<EditorState>,

    conflict_mode: MigrationConflictMode,
    conflict_mode_select: Entity<SelectState<SearchableVec<ToneSelectItem<MigrationConflictMode>>>>,
    case_policy: IdentifierCasePolicy,
    case_policy_select: Entity<SelectState<SearchableVec<PlainSelectItem<IdentifierCasePolicy>>>>,
    verify_level: VerificationLevel,
    verify_level_select: Entity<SelectState<SearchableVec<PlainSelectItem<VerificationLevel>>>>,
    create_indexes: bool,

    assessment: Option<MigrationAssessment>,
    assessment_show_all: bool,
    jobs: Vec<MigrationJobRecord>,
    selected_job_id: Option<i64>,
    selected_job_items: Vec<MigrationItemRecord>,
    artifacts: Vec<MigrationArtifactRecord>,
    last_verification: Option<MigrationVerificationReport>,
    report_markdown: Option<String>,
    report_editor: Option<Entity<EditorState>>,

    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

async fn confirm_migration(
    state: Entity<AppState>,
    source: Option<zql_core::ConnectionProfile>,
    target: Option<zql_core::ConnectionProfile>,
    locale: Locale,
    cx: &mut gpui_kit::AsyncWindowContext,
) -> zql_core::ZqlResult<(Option<String>, Option<String>)> {
    let src = ensure_production_confirmation(
        state.clone(),
        source,
        MigrationMsg::ConfirmReadSourceAction.get(locale),
        Some(
            MigrationMsg::ConfirmReadSourceDetail
                .get(locale)
                .to_string(),
        ),
        cx,
    )
    .await?;
    let dst = ensure_production_confirmation(
        state,
        target,
        MigrationMsg::ConfirmWriteTargetAction.get(locale),
        Some(
            MigrationMsg::ConfirmWriteTargetDetail
                .get(locale)
                .to_string(),
        ),
        cx,
    )
    .await?;
    Ok((src, dst))
}

impl MigrationPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, initial_locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.src_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            MigrationMsg::PlaceholderDefaultSchema.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.dst_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            MigrationMsg::PlaceholderDefaultSchema.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.tables_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            MigrationMsg::PlaceholderTablesCsv.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.artifact_name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            MigrationMsg::PlaceholderArtifactName.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.concurrency_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            MigrationMsg::PlaceholderConcurrency.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.artifact_select_dirty = true;
                    this.sync_artifact_select(locale, window, cx);
                    this.sync_localized_selects(locale, window, cx);
                    cx.notify();
                }
            },
        );
        let mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_wizard_mode_items(initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let mode_sub = cx.subscribe_in(
            &mode_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<PlainSelectItem<MigrationWizardMode>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(m)) = ev
                    && apply_wizard_mode_transition(&mut this.mode, *m, &mut this.assessment)
                {
                    cx.notify();
                }
            },
        );
        let conflict_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_migration_conflict_items(initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let conflict_mode_sub = cx.subscribe_in(
            &conflict_mode_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<ToneSelectItem<MigrationConflictMode>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(cm)) = ev
                    && this.conflict_mode != *cm
                {
                    this.conflict_mode = *cm;
                    cx.notify();
                }
            },
        );
        let case_policy_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_case_policy_items(initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let case_policy_sub = cx.subscribe_in(
            &case_policy_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<PlainSelectItem<IdentifierCasePolicy>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(cp)) = ev
                    && this.case_policy != *cp
                {
                    this.case_policy = *cp;
                    cx.notify();
                }
            },
        );
        let verify_level_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_verify_level_items(initial_locale)),
                Some(IndexPath::new(2)),
                window,
                cx,
            )
            .searchable(false)
        });
        let verify_level_sub = cx.subscribe_in(
            &verify_level_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<PlainSelectItem<VerificationLevel>>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(vl)) = ev
                    && this.verify_level != *vl
                {
                    this.verify_level = *vl;
                    cx.notify();
                }
            },
        );
        let artifact_select =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let art_sub = cx.subscribe_in(
            &artifact_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<i64>>>, _, cx| {
                if let SelectEvent::Confirm(Some(aid)) = ev {
                    this.selected_artifact_id = Some(*aid);
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            client,
            app_state,
            sub_tab: MigrationSubTab::Wizard,
            wizard_step: 0,
            dialect_count: zql_core::DbType::ALL.len(),
            reload_revision: 0,
            mode: MigrationWizardMode::DirectOnline,
            mode_select,
            source_conn_id: active,
            target_conn_id: None,
            selected_artifact_id: None,
            artifact_select,
            artifact_select_dirty: true,
            src_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(MigrationMsg::PlaceholderDefaultSchema.get(initial_locale))
            }),
            dst_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(MigrationMsg::PlaceholderDefaultSchema.get(initial_locale))
            }),
            tables_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(MigrationMsg::PlaceholderTablesCsv.get(initial_locale))
            }),
            artifact_name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(MigrationMsg::PlaceholderArtifactName.get(initial_locale))
            }),
            concurrency_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(MigrationMsg::PlaceholderConcurrency.get(initial_locale))
                    .default_value("4")
            }),
            overrides_editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .line_number(false)
                    .soft_wrap(true)
                    .default_value("")
            }),
            conflict_mode: MigrationConflictMode::Fail,
            conflict_mode_select,
            case_policy: IdentifierCasePolicy::Preserve,
            case_policy_select,
            verify_level: VerificationLevel::L3FullHash,
            verify_level_select,
            create_indexes: true,
            assessment: None,
            assessment_show_all: false,
            jobs: Vec::new(),
            selected_job_id: None,
            selected_job_items: Vec::new(),
            artifacts: Vec::new(),
            last_verification: None,
            report_markdown: None,
            report_editor: None,
            busy: false,
            status_msg: None,
            _subs: vec![
                app_state_sub,
                lang_sub,
                art_sub,
                mode_sub,
                conflict_mode_sub,
                case_policy_sub,
                verify_level_sub,
            ],
        };
        view.reload_records(window, cx);
        view
    }

    pub fn reload_records(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_revision = self.reload_revision.wrapping_add(1);
        let rev = self.reload_revision;
        let selected_jid = self.selected_job_id;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let dialects = client.ops().migration_dialects().await.ok();
            let jobs = client
                .ops()
                .list_migration_jobs(50)
                .await
                .unwrap_or_default();
            let artifacts = client
                .ops()
                .list_migration_artifacts(50)
                .await
                .unwrap_or_default();
            let items = match selected_jid {
                Some(jid) => client
                    .ops()
                    .list_migration_items(jid)
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_revision != rev {
                    return;
                }
                if let Some(d) = dialects
                    && !d.is_empty()
                {
                    this.dialect_count = d.len();
                }
                this.jobs = jobs;
                this.artifacts = artifacts;
                if this.selected_artifact_id.is_none()
                    || this
                        .selected_artifact_id
                        .is_some_and(|id| !this.artifacts.iter().any(|a| a.id == id))
                {
                    this.selected_artifact_id = this.artifacts.first().map(|a| a.id);
                }
                this.artifact_select_dirty = true;
                if this.selected_job_id == selected_jid {
                    this.selected_job_items = items;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload_artifact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let platform = self.app_state.read(cx).platform().clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        cx.spawn_in(window, async move |_, cx| {
            let picked = platform
                .pick_file(
                    FilePickOptions::new(MigrationMsg::PromptUploadArtifact.get(locale))
                        .with_extensions(["zqlpkg"]),
                )
                .await;
            let res = match picked {
                Ok(Some(file)) => Some(
                    client
                        .ops()
                        .upload_migration_artifact(FileSource::from(file))
                        .await,
                ),
                Ok(None) => None,
                Err(err) => Some(Err(err)),
            };
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Some(Ok(art)) => {
                        this.selected_artifact_id = Some(art.id);
                        this.status_msg = Some((
                            true,
                            format!(
                                "{}: #{} {}",
                                MigrationMsg::StatusArtifactUploaded.get(cur_locale),
                                art.id,
                                art.name
                            ),
                        ));
                        this.reload_records(window, cx);
                    }
                    Some(Err(err)) => this.status_msg = Some((false, err.message)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn download_artifact(&mut self, artifact_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = match client.ops().download_migration_artifact(artifact_id).await {
                Ok(file) => {
                    platform
                        .save_bytes(&file.file_name, &file.content_type, file.bytes)
                        .await
                }
                Err(err) => Err(err),
            };
            update_weak(&weak, cx, |this, _, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(SaveOutcome::SavedToPath(p)) => {
                        this.app_state
                            .update(cx, |s, cx| s.remember_export_dir(&p, cx));
                        this.status_msg = Some((
                            true,
                            format!(
                                "{}: {}",
                                MigrationMsg::StatusArtifactDownloaded.get(cur_locale),
                                p.display()
                            ),
                        ));
                    }
                    Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                        this.status_msg = Some((
                            true,
                            format!(
                                "{}: {}",
                                MigrationMsg::StatusArtifactDownloaded.get(cur_locale),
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

    fn delete_artifact(&mut self, artifact_id: i64, window: &mut Window, cx: &mut Context<Self>) {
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
                    title: MigrationMsg::ConfirmDeleteArtifactTitle.get(locale).into(),
                    description: MigrationMsg::ConfirmDeleteArtifactDesc.get(locale).into(),
                    confirm_label: MigrationMsg::BtnDeleteArtifact.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_migration_artifact(artifact_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(()) => {
                        if this.selected_artifact_id == Some(artifact_id) {
                            this.selected_artifact_id = None;
                        }
                        this.status_msg = Some((
                            true,
                            MigrationMsg::StatusArtifactDeleted.get(cur_locale).into(),
                        ));
                        this.reload_records(window, cx);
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

    fn sync_artifact_select(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.artifact_select_dirty {
            return;
        }
        self.artifact_select_dirty = false;
        let items: Vec<PlainSelectItem<i64>> = self
            .artifacts
            .iter()
            .map(|a| {
                PlainSelectItem::new(
                    a.id,
                    format_artifact_selected_label(
                        a.id,
                        &a.name,
                        a.table_count,
                        a.total_rows,
                        locale,
                    ),
                )
            })
            .collect();
        let selected = self.selected_artifact_id;
        self.artifact_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            if let Some(aid) = selected {
                s.set_selected_value(&aid, window, cx);
            } else {
                s.set_selected_index(None, window, cx);
            }
        });
    }

    fn sync_localized_selects(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur_mode = self.mode;
        self.mode_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_wizard_mode_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_mode, window, cx);
        });

        let cur_cm = self.conflict_mode;
        self.conflict_mode_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_migration_conflict_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_cm, window, cx);
        });

        let cur_cp = self.case_policy;
        self.case_policy_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_case_policy_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_cp, window, cx);
        });

        let cur_vl = self.verify_level;
        self.verify_level_select.update(cx, |s, cx| {
            s.set_items(
                SearchableVec::new(build_verify_level_items(locale)),
                window,
                cx,
            );
            s.set_selected_value(&cur_vl, window, cx);
        });
    }

    fn build_options(
        &self,
        cx: &Context<Self>,
        concurrency: Option<usize>,
        prod_confirmed: bool,
    ) -> MigrationOptions {
        let overrides = parse_column_type_overrides(&self.overrides_editor.read(cx).value());
        MigrationOptions {
            concurrency,
            identifier_case_policy: self.case_policy,
            column_type_overrides: overrides,
            create_indexes: self.create_indexes,
            verification_level: self.verify_level,
            production_confirmed: prod_confirmed,
            production_confirmation: None,
            source_production_confirmation: None,
        }
    }

    fn parsed_tables(&self, cx: &Context<Self>) -> Vec<String> {
        self.tables_input
            .read(cx)
            .value()
            .split([',', '\u{FF0C}'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn opt_input(e: &Entity<InputState>, cx: &Context<Self>) -> Option<String> {
        let v = e.read(cx).value().trim().to_string();
        if v.is_empty() { None } else { Some(v) }
    }

    fn run_assess(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let concurrency =
            match parse_migration_concurrency_for(&self.concurrency_input.read(cx).value(), locale)
            {
                Ok(c) => c,
                Err(msg) => {
                    self.status_msg = Some((false, msg));
                    cx.notify();
                    return;
                }
            };
        self.wizard_step = 2;
        let req = MigrationAssessRequest {
            source_connection_id: if self.mode == MigrationWizardMode::ImportArtifact {
                None
            } else {
                self.source_conn_id
            },
            source_artifact_id: if self.mode == MigrationWizardMode::ImportArtifact {
                self.selected_artifact_id
            } else {
                None
            },
            source_schema: Self::opt_input(&self.src_schema_input, cx),
            target_connection_id: if self.mode == MigrationWizardMode::ExportArtifact {
                None
            } else {
                self.target_conn_id
            },
            target_db_type: None,
            target_schema: Self::opt_input(&self.dst_schema_input, cx),
            tables: self.parsed_tables(cx),
            options: self.build_options(cx, concurrency, false),
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().assess_migration(req).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(a) => {
                        this.status_msg = Some((
                            a.ready,
                            format_assess_completed(
                                a.source_db_type.label_for(locale),
                                a.target_db_type.label_for(locale),
                                a.tables.len(),
                                a.cyclic_tables.len(),
                                locale,
                            ),
                        ));
                        this.assessment_show_all = false;
                        this.assessment = Some(a);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_migration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mode = self.mode;
        let src_cid = self.source_conn_id;
        let dst_cid = self.target_conn_id;
        let art_id = self.selected_artifact_id;
        let locale = self.app_state.read(cx).locale();
        let concurrency = match validate_migration_start_inputs(
            mode,
            src_cid,
            dst_cid,
            art_id,
            &self.concurrency_input.read(cx).value(),
            locale,
        ) {
            Ok(c) => c,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let src_sc = Self::opt_input(&self.src_schema_input, cx);
        let dst_sc = Self::opt_input(&self.dst_schema_input, cx);
        let tables = self.parsed_tables(cx);
        let art_name = Self::opt_input(&self.artifact_name_input, cx);
        let conflict_mode = self.conflict_mode;
        let mut options = self.build_options(cx, concurrency, false);

        let source_profile = match mode {
            MigrationWizardMode::ImportArtifact => None,
            _ => src_cid.and_then(|id| self.app_state.read(cx).connection_by_id(id).cloned()),
        };
        let target_profile = match mode {
            MigrationWizardMode::ExportArtifact => None,
            _ => dst_cid.and_then(|id| self.app_state.read(cx).connection_by_id(id).cloned()),
        };

        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            if mode != MigrationWizardMode::ExportArtifact
                && matches!(
                    conflict_mode,
                    MigrationConflictMode::Truncate | MigrationConflictMode::Recreate
                )
            {
                let desc = match conflict_mode {
                    MigrationConflictMode::Truncate => {
                        MigrationMsg::ConfirmDestructiveConflictTruncateDesc.get(locale)
                    }
                    _ => MigrationMsg::ConfirmDestructiveConflictRecreateDesc.get(locale),
                };
                let confirmed = request_confirmation(
                    app_state.clone(),
                    ConfirmationPrompt::NoticeConfirm {
                        title: MigrationMsg::ConfirmDestructiveConflictTitle
                            .get(locale)
                            .into(),
                        description: desc.into(),
                        confirm_label: MigrationMsg::ConfirmDestructiveConflictBtn
                            .get(locale)
                            .into(),
                        danger: true,
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            }

            let Ok((src, dst)) =
                confirm_migration(app_state, source_profile, target_profile, locale, cx).await
            else {
                update_weak(&weak, cx, |this, _, cx| {
                    this.busy = false;
                    cx.notify();
                });
                return;
            };
            options.production_confirmed = dst.is_some();
            options.production_confirmation = dst;
            options.source_production_confirmation = src;

            let res = match mode {
                MigrationWizardMode::DirectOnline => {
                    match (src_cid, dst_cid) {
                        (Some(s), Some(t)) => {
                            client
                                .ops()
                                .start_direct_migration(DirectMigrationRequest {
                                    source_connection_id: s,
                                    source_schema: src_sc,
                                    target_connection_id: t,
                                    target_schema: dst_sc,
                                    tables,
                                    conflict_mode,
                                    options,
                                    actor: String::new(),
                                })
                                .await
                        }
                        (None, _) => Err(zql_core::ZqlError::bad_request(
                            MigrationMsg::ErrSelectSourceConn.get(locale),
                        )),
                        (_, None) => Err(zql_core::ZqlError::bad_request(
                            MigrationMsg::ErrSelectTargetConn.get(locale),
                        )),
                    }
                }
                MigrationWizardMode::ExportArtifact => match src_cid {
                    Some(s) => {
                        client
                            .ops()
                            .start_export_artifact(ExportArtifactRequest {
                                source_connection_id: s,
                                source_schema: src_sc,
                                tables,
                                artifact_name: art_name,
                                storage_profile_id: None,
                                remote_path: None,
                                options,
                                actor: String::new(),
                            })
                            .await
                    }
                    None => Err(zql_core::ZqlError::bad_request(
                        MigrationMsg::ErrSelectSourceConn.get(locale),
                    )),
                },
                MigrationWizardMode::ImportArtifact => match (art_id, dst_cid) {
                    (Some(a), Some(t)) => {
                        client
                            .ops()
                            .start_import_artifact(ImportArtifactRequest {
                                artifact_id: a,
                                target_connection_id: t,
                                target_schema: dst_sc,
                                tables,
                                conflict_mode,
                                options,
                                actor: String::new(),
                            })
                            .await
                    }
                    (None, _) => Err(zql_core::ZqlError::bad_request(
                        MigrationMsg::ErrSelectArtifact.get(locale),
                    )),
                    (_, None) => Err(zql_core::ZqlError::bad_request(
                        MigrationMsg::ErrSelectTargetConn.get(locale),
                    )),
                },
            };

            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(summary) => {
                        let jid = summary.job.id;
                        this.selected_job_id = Some(jid);
                        this.last_verification = summary.verification;
                        this.status_msg = Some((
                            summary.job.failed_items == 0,
                            format_migration_job_summary(
                                jid,
                                &summary.job.status,
                                summary.job.completed_items,
                                summary.job.total_items,
                                summary.job.failed_items,
                                summary.job.migrated_rows,
                                locale,
                            ),
                        ));
                        this.sub_tab = MigrationSubTab::Jobs;
                        this.reload_records(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_job(&mut self, job_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().cancel_migration_job(job_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cancelled) => {
                        this.status_msg =
                            Some((cancelled, format_job_cancelled(job_id, cancelled, locale)));
                        this.reload_records(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_failed(&mut self, job_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(job) = self.jobs.iter().find(|job| job.id == job_id) else {
            return;
        };
        let state = self.app_state.clone();
        let locale = state.read(cx).locale();
        let source = job
            .source_connection_id
            .and_then(|id| state.read(cx).connection_by_id(id).cloned());
        let target = job
            .target_connection_id
            .and_then(|id| state.read(cx).connection_by_id(id).cloned());
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok((src, dst)) = confirm_migration(state, source, target, locale, cx).await else {
                update_weak(&weak, cx, |this, _, cx| {
                    this.busy = false;
                    cx.notify();
                });
                return;
            };
            let res = client.ops().retry_migration_job(job_id, src, dst).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(s) => {
                        this.status_msg = Some((
                            s.job.failed_items == 0,
                            format_retry_completed(s.job.id, &s.job.status, locale),
                        ));
                        this.reload_records(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_job(
        &mut self,
        job_id: i64,
        level: VerificationLevel,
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
            let res = match client.ops().verify_migration_job(job_id, level).await {
                Ok(rep) => {
                    let md = client
                        .ops()
                        .migration_report_markdown(job_id)
                        .await
                        .unwrap_or_default();
                    Ok((rep, md))
                }
                Err(err) => Err(err),
            };
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok((rep, md)) => {
                        this.status_msg = Some((
                            rep.passed,
                            format_verify_completed(rep.level.as_str(), rep.passed, locale),
                        ));
                        this.last_verification = Some(rep);
                        this.report_markdown = Some(md.clone());
                        this.report_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .line_number(true)
                                .soft_wrap(true)
                                .default_value(md)
                        }));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_step_bar(
        &self,
        dialect_count: usize,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let steps = [
            MigrationMsg::StepModeAndConnections.get(locale),
            MigrationMsg::StepScopeAndPolicy.get(locale),
            MigrationMsg::StepAssessAndStart.get(locale),
        ];
        panel_toolbar()
            .pb(px(SPACE_MD))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .min_w_0()
                    .children(steps.into_iter().enumerate().map(|(i, title)| {
                        let is_cur = self.wizard_step == i;
                        let is_done = i < self.wizard_step;
                        let (cur_fg, cur_bg, cur_bdr) = tokens.badge_tint(tokens.primary);
                        let badge_bg = if is_cur {
                            ThemeTokens::color(tokens.primary_button_bg())
                        } else if is_done {
                            ThemeTokens::color(tokens.success)
                        } else {
                            ThemeTokens::color(tokens.surface_inset)
                        };
                        let badge_fg = if is_cur || is_done {
                            ThemeTokens::color(tokens.primary_foreground())
                        } else {
                            ThemeTokens::color(tokens.text_secondary)
                        };
                        let hover_bg = ThemeTokens::color(tokens.surface_hover);
                        let connector_done = i <= self.wizard_step;

                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .when(i > 0, |d| {
                                d.child(
                                    div()
                                        .w(px(24.0))
                                        .h(px(if connector_done { 2.0 } else { 1.0 }))
                                        .rounded(px(1.0))
                                        .bg(if connector_done {
                                            ThemeTokens::color_alpha(tokens.success, 0.72)
                                        } else {
                                            ThemeTokens::color(tokens.border)
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .px(px(SPACE_MD))
                                    .py(px(SPACE_XS))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(if is_cur {
                                        cur_bg
                                    } else {
                                        ThemeTokens::transparent()
                                    })
                                    .when(is_cur, |d| d.border_1().border_color(cur_bdr))
                                    .id(("mig-wiz-step", i))
                                    .cursor_pointer()
                                    .hover(move |s| if is_cur { s } else { s.bg(hover_bg) })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.wizard_step = i;
                                        cx.notify();
                                    }))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        div()
                                            .size(px(20.0))
                                            .rounded(px(99.0))
                                            .bg(badge_bg)
                                            .text_color(badge_fg)
                                            .text_size(px(FONT_XS))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .child(if is_done {
                                                Icon::new(IconName::Check)
                                                    .size(px(ICON_XS))
                                                    .into_any_element()
                                            } else {
                                                div().child((i + 1).to_string()).into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .whitespace_nowrap()
                                            .text_size(px(FONT_MD))
                                            .font_weight(if is_cur {
                                                gpui_kit::FontWeight::SEMIBOLD
                                            } else if is_done {
                                                gpui_kit::FontWeight::MEDIUM
                                            } else {
                                                gpui_kit::FontWeight::NORMAL
                                            })
                                            .text_color(if is_cur {
                                                cur_fg
                                            } else if is_done {
                                                ThemeTokens::color(tokens.text)
                                            } else {
                                                ThemeTokens::color(tokens.text_secondary)
                                            })
                                            .child(title),
                                    ),
                            )
                    })),
            )
            .child(neutral_badge(
                format_supported_dialects(dialect_count, locale),
                tokens,
            ))
    }

    fn render_wizard_step_0(
        &self,
        connections: &[ConnectionProfile],
        favorites: &HashSet<i64>,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let ent_dst = entity.clone();

        let source_cell = if self.mode == MigrationWizardMode::ImportArtifact {
            form_cell().child(labeled_field(
                MigrationMsg::FieldSourceArtifact.get(locale),
                styled_form_select(&self.artifact_select, tokens, false)
                    .id("mig-art-select")
                    .placeholder(if self.artifacts.is_empty() {
                        MigrationMsg::NoPackagesExportFirst.get(locale)
                    } else {
                        MigrationMsg::SelectOfflinePackage.get(locale)
                    })
                    .disabled(self.artifacts.is_empty())
                    .into_any_element(),
                Some(MigrationMsg::HintSourceArtifactTab.get(locale).into()),
                tokens,
            ))
        } else {
            let on_src: ConnectionSelectCallback = Rc::new(move |cid, _, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(cid);
                    cx.notify();
                });
            });
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    MigrationMsg::FieldSourceConn.get(locale),
                    connection_select_trigger(
                        "mig-src-conn",
                        ConnectionSelectOptions::new_for(self.source_conn_id, connections, locale)
                            .favorites(favorites),
                        tokens,
                        on_src,
                    )
                    .into_any_element(),
                    None,
                    tokens,
                ))
                .child(labeled_field(
                    MigrationMsg::FieldSourceSchema.get(locale),
                    Input::new(&self.src_schema_input).into_any_element(),
                    None,
                    tokens,
                ))
        };

        let target_cell = if self.mode == MigrationWizardMode::ExportArtifact {
            form_cell().child(labeled_field(
                MigrationMsg::FieldExportArtifactName.get(locale),
                Input::new(&self.artifact_name_input).into_any_element(),
                Some(MigrationMsg::HintExportArtifactName.get(locale).into()),
                tokens,
            ))
        } else {
            let on_dst: ConnectionSelectCallback = Rc::new(move |cid, _, cx| {
                ent_dst.update(cx, |this, cx| {
                    this.target_conn_id = Some(cid);
                    cx.notify();
                });
            });
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    MigrationMsg::FieldTargetConn.get(locale),
                    connection_select_trigger(
                        "mig-dst-conn",
                        ConnectionSelectOptions::new_for(self.target_conn_id, connections, locale)
                            .favorites(favorites),
                        tokens,
                        on_dst,
                    )
                    .into_any_element(),
                    None,
                    tokens,
                ))
                .child(labeled_field(
                    MigrationMsg::FieldTargetSchema.get(locale),
                    Input::new(&self.dst_schema_input).into_any_element(),
                    None,
                    tokens,
                ))
        };

        let target_conn = (self.mode != MigrationWizardMode::ExportArtifact)
            .then_some(self.target_conn_id)
            .flatten()
            .and_then(|cid| connections.iter().find(|c| c.id == cid));
        let target_is_prod = target_conn.is_some_and(|c| c.environment == Environment::Prod);
        let target_is_ro = target_conn.is_some_and(|c| c.readonly);
        let flow_accent = if target_is_prod {
            tokens.danger
        } else {
            tokens.primary
        };
        let (flow_fg, flow_bg, flow_bdr) = tokens.badge_tint(flow_accent);
        let direction_connector = div()
            .pt(px(22.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(28.0))
                    .rounded(px(99.0))
                    .bg(flow_bg)
                    .border_1()
                    .border_color(flow_bdr)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::ArrowRight)
                            .size(px(ICON_SM))
                            .text_color(flow_fg),
                    ),
            );

        // Keep `endpoints_card` without `overflow_hidden` so Select / connection dropdowns are
        // never clipped; round the top PROD warning rail within the card corners instead.
        let mut endpoints_card = settings_card(tokens).relative();
        if target_is_prod {
            endpoints_card = endpoints_card.child(
                div()
                    .absolute()
                    .left(px(6.0))
                    .right(px(6.0))
                    .top(px(0.5))
                    .h(px(2.0))
                    .rounded(px(2.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2XL))
            .child(section_group(
                MigrationMsg::SectionExecutionMode.get(locale),
                Some(MigrationMsg::SectionExecutionModeDesc.get(locale).into()),
                None,
                settings_card(tokens).child(div().w(px(360.0)).max_w_full().child(
                    styled_form_select(&self.mode_select, tokens, false).id("mig-mode-select"),
                )),
                tokens,
            ))
            .child(section_group(
                MigrationMsg::SectionEndpoints.get(locale),
                Some(MigrationMsg::SectionEndpointsDesc.get(locale).into()),
                None,
                endpoints_card
                    .child(
                        form_row()
                            .child(source_cell)
                            .child(direction_connector)
                            .child(target_cell),
                    )
                    .when(target_is_prod, |d| {
                        d.child(callout_row(
                            IconName::TriangleAlert,
                            tokens.danger,
                            MigrationMsg::WarnTargetProd.get(locale),
                        ))
                    })
                    .when(target_is_ro, |d| {
                        d.child(callout_row(
                            IconName::Lock,
                            tokens.readonly_accent,
                            MigrationMsg::WarnTargetReadonly.get(locale),
                        ))
                    }),
                tokens,
            ))
    }

    fn render_wizard_step_1(
        &self,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2XL))
            .child(section_group(
                MigrationMsg::SectionScopeAndConcurrency.get(locale),
                Some(
                    MigrationMsg::SectionScopeAndConcurrencyDesc
                        .get(locale)
                        .into(),
                ),
                None,
                settings_card(tokens).child(
                    form_row()
                        .child(labeled_field(
                            MigrationMsg::FieldTables.get(locale),
                            Input::new(&self.tables_input).into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            MigrationMsg::FieldConcurrency.get(locale),
                            Input::new(&self.concurrency_input).into_any_element(),
                            None,
                            tokens,
                        )),
                ),
                tokens,
            ))
            .child(section_group(
                MigrationMsg::SectionPolicies.get(locale),
                Some(MigrationMsg::SectionPoliciesDesc.get(locale).into()),
                None,
                settings_card(tokens)
                    .when(self.mode != MigrationWizardMode::ExportArtifact, |d| {
                        let is_danger_conflict = matches!(
                            self.conflict_mode,
                            MigrationConflictMode::Truncate | MigrationConflictMode::Recreate
                        );
                        d.child(labeled_field(
                            MigrationMsg::FieldConflictMode.get(locale),
                            styled_form_select(
                                &self.conflict_mode_select,
                                tokens,
                                is_danger_conflict,
                            )
                            .id("mig-cm-select")
                            .into_any_element(),
                            None,
                            tokens,
                        ))
                    })
                    .child(
                        form_row()
                            .child(labeled_field(
                                MigrationMsg::FieldCasePolicy.get(locale),
                                styled_form_select(&self.case_policy_select, tokens, false)
                                    .id("mig-cp-select")
                                    .into_any_element(),
                                None,
                                tokens,
                            ))
                            .child(labeled_field(
                                MigrationMsg::FieldVerifyLevel.get(locale),
                                styled_form_select(&self.verify_level_select, tokens, false)
                                    .id("mig-vl-select")
                                    .into_any_element(),
                                None,
                                tokens,
                            )),
                    )
                    .child(
                        Checkbox::new("mig-create-indexes")
                            .checked(self.create_indexes)
                            .label(MigrationMsg::CheckboxCreateIndexes.get(locale))
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.create_indexes = *checked;
                                cx.notify();
                            })),
                    ),
                tokens,
            ))
            .child(section_group(
                MigrationMsg::SectionTypeOverrides.get(locale),
                Some(MigrationMsg::SectionTypeOverridesDesc.get(locale).into()),
                None,
                settings_card(tokens).child(
                    div()
                        .h(px(88.0))
                        .child(Editor::new(&self.overrides_editor).h_full().bordered(true)),
                ),
                tokens,
            ))
    }

    fn render_wizard_step_2(
        &self,
        connections: &[ConnectionProfile],
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &Context<Self>,
    ) -> gpui_kit::Div {
        let mono_font = cx.theme().mono_font_family.clone();
        let src_summary = match self.mode {
            MigrationWizardMode::ImportArtifact => self
                .selected_artifact_id
                .and_then(|aid| self.artifacts.iter().find(|a| a.id == aid))
                .map(|a| format_artifact_ref(a.id, &a.name, locale))
                .unwrap_or_else(|| MigrationMsg::UnselectedArtifact.get(locale).into()),
            _ => self
                .source_conn_id
                .and_then(|cid| connections.iter().find(|c| c.id == cid))
                .map(|c| format!("{} ({})", c.name, c.db_type.label_for(locale)))
                .unwrap_or_else(|| MigrationMsg::UnselectedSourceConn.get(locale).into()),
        };
        let dst_summary = match self.mode {
            MigrationWizardMode::ExportArtifact => Self::opt_input(&self.artifact_name_input, cx)
                .unwrap_or_else(|| MigrationMsg::AutoNamedArchive.get(locale).into()),
            _ => self
                .target_conn_id
                .and_then(|cid| connections.iter().find(|c| c.id == cid))
                .map(|c| format!("{} ({})", c.name, c.db_type.label_for(locale)))
                .unwrap_or_else(|| MigrationMsg::UnselectedTargetConn.get(locale).into()),
        };
        let mode_label = wizard_mode_label(self.mode, locale);
        let conflict_label = conflict_mode_label(self.conflict_mode, locale);

        let src_conn_opt = (self.mode != MigrationWizardMode::ImportArtifact)
            .then_some(self.source_conn_id)
            .flatten()
            .and_then(|cid| connections.iter().find(|c| c.id == cid));
        let dst_conn_opt = (self.mode != MigrationWizardMode::ExportArtifact)
            .then_some(self.target_conn_id)
            .flatten()
            .and_then(|cid| connections.iter().find(|c| c.id == cid));
        let dst_is_prod = dst_conn_opt.is_some_and(|c| c.environment == Environment::Prod);

        let flow_summary_row = div()
            .px(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(control_well_bg(tokens))
            .border_1()
            .border_color(if dst_is_prod {
                ThemeTokens::color_alpha(tokens.danger, 0.42)
            } else {
                ThemeTokens::color(tokens.border)
            })
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .flex_wrap()
            .when_some(src_conn_opt, |d, c| {
                d.child(db_type_badge_for(c.db_type, locale, tokens))
                    .child(connection_env_badge(c.environment, &c.tags, tokens))
            })
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(src_summary),
            )
            .child(
                Icon::new(IconName::ArrowRight)
                    .size(px(ICON_SM))
                    .text_color(ThemeTokens::color(if dst_is_prod {
                        tokens.danger
                    } else {
                        tokens.primary
                    })),
            )
            .when_some(dst_conn_opt, |d, c| {
                d.child(db_type_badge_for(c.db_type, locale, tokens))
                    .child(connection_env_badge(c.environment, &c.tags, tokens))
            })
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(if dst_is_prod {
                        tokens.danger
                    } else {
                        tokens.text
                    }))
                    .child(dst_summary),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2XL))
            .child(section_group(
                MigrationMsg::SectionSummaryAndAssess.get(locale),
                Some(MigrationMsg::SectionSummaryAndAssessDesc.get(locale).into()),
                None,
                settings_card(tokens)
                    .child(flow_summary_row)
                    .child(
                        form_row()
                            .child(
                                form_cell()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(MigrationMsg::LabelExecutionMode.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(mode_label),
                                    ),
                            )
                            .child(
                                form_cell()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(MigrationMsg::LabelPolicyAndVerify.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_conflict_and_verify_summary(
                                                conflict_label,
                                                self.verify_level.as_str(),
                                                locale,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child(if self.create_indexes {
                                                MigrationMsg::AutoCreateSecondaryIndexes.get(locale)
                                            } else {
                                                MigrationMsg::SkipSecondaryIndexes.get(locale)
                                            }),
                                    ),
                            ),
                    ),
                tokens,
            ))
            .child(if let Some(a) = self.assessment.clone() {
                let total_tables = a.tables.len();
                let show_all = self.assessment_show_all;
                let display_limit = if show_all { total_tables } else { 20 };
                let shown_tables = total_tables.min(display_limit);
                let warnings: Vec<String> = a
                    .policy_warnings
                    .into_iter()
                    .chain(a.program_object_warnings)
                    .collect();
                let header_right = (total_tables > 20).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(neutral_badge(
                            format_assessment_showing_summary(shown_tables, total_tables, locale),
                            tokens,
                        ))
                        .child(
                            Button::new("mig-assess-toggle-all")
                                .secondary()
                                .small()
                                .label(if show_all {
                                    MigrationMsg::BtnCollapseTables.get(locale)
                                } else {
                                    MigrationMsg::BtnShowAllTables.get(locale)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.assessment_show_all = !this.assessment_show_all;
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                });
                section_group(
                    format_assessment_result_header(total_tables, locale),
                    (!a.execution_order.is_empty()).then(|| {
                        SharedString::from(format_topological_order(
                            &a.execution_order.join(" → "),
                            locale,
                        ))
                    }),
                    header_right,
                    section_card(tokens)
                        .when(!warnings.is_empty(), |d| {
                            d.child(callout_box(tokens.warning).children(
                                warnings.into_iter().map(|w| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(format!("• {w}"))
                                }),
                            ))
                        })
                        .children(a.tables.into_iter().take(display_limit).map(|t| {
                            let mono = mono_font.clone();
                            let mapping_preview = t
                                .column_mappings
                                .iter()
                                .take(6)
                                .map(|m| {
                                    format!(
                                        "{}: {} → {}",
                                        m.source_column, m.source_type, m.target_type
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" · ");
                            div()
                                .py(px(SPACE_MD))
                                .px(px(SPACE_MD))
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_2XS))
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!("{} → {}", t.source_name, t.target_name)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(mapping_preview),
                                )
                                .child(
                                    div()
                                        .font_family(mono)
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.code_keyword))
                                        .truncate()
                                        .child(t.target_create_ddl),
                                )
                        })),
                    tokens,
                )
                .into_any_element()
            } else {
                PanelEmpty::render(
                    IconName::Eye,
                    MigrationMsg::EmptyAssessmentTitle.get(locale),
                    Some(MigrationMsg::EmptyAssessmentSubtitle.get(locale).into()),
                    tokens,
                )
                .into_any_element()
            })
    }

    fn render_wizard_tab(
        &self,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (connections, favorites) = {
            let st = self.app_state.read(cx);
            (st.connections.clone(), st.favorite_connection_ids.clone())
        };
        let dialect_count = self.dialect_count;

        let step_body = match self.wizard_step {
            0 => self.render_wizard_step_0(&connections, &favorites, locale, tokens, cx),
            1 => self.render_wizard_step_1(locale, tokens, cx),
            _ => self.render_wizard_step_2(&connections, locale, tokens, cx),
        };

        let start_label = start_button_label(self.mode, locale);

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_shrink_0()
                    .mb(px(SPACE_LG))
                    .child(self.render_step_bar(dialect_count, locale, tokens, cx)),
            )
            .child(
                div()
                    .id("mig-wizard-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(centered_content().child(step_body)),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_shrink_0()
                    .child(
                        action_bar(tokens)
                            .px(px(0.0))
                            .child(
                                Button::new("mig-assess-btn")
                                    .secondary()
                                    .icon(IconName::Eye)
                                    .label(MigrationMsg::BtnAssessAndPreview.get(locale))
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_assess(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .when(self.wizard_step > 0, |d| {
                                        d.child(
                                            Button::new("mig-prev-step")
                                                .ghost()
                                                .label(MigrationMsg::BtnPrevStep.get(locale))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.wizard_step =
                                                        this.wizard_step.saturating_sub(1);
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(if self.wizard_step < 2 {
                                        Button::new("mig-next-step")
                                            .primary()
                                            .label(MigrationMsg::BtnNextStep.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.wizard_step = (this.wizard_step + 1).min(2);
                                                cx.notify();
                                            }))
                                    } else {
                                        Button::new("mig-start-btn")
                                            .primary()
                                            .icon(IconName::Play)
                                            .label(start_label)
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_migration(window, cx);
                                            }))
                                    }),
                            ),
                    ),
            )
    }

    fn render_jobs_tab(
        &self,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let jobs = self.jobs.clone();
        let items = self.selected_job_items.clone();
        let md_text = self.report_markdown.clone();

        div()
            .id("mig-jobs-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(section_group(
                        format_jobs_section_title(jobs.len(), locale),
                        None,
                        Some(
                            Button::new("mig-refresh-jobs")
                                .secondary()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label(MigrationMsg::BtnRefresh.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reload_records(window, cx);
                                }))
                                .into_any_element(),
                        ),
                        section_card(tokens).child(if jobs.is_empty() {
                                PanelEmpty::render(
                                    IconName::Layers,
                                    MigrationMsg::EmptyJobsTitle.get(locale),
                                    Some(MigrationMsg::EmptyJobsSubtitle.get(locale).into()),
                                    tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_2XS))
                                    .children(jobs.into_iter().map(|j| {
                                let jid = j.id;
                                let is_sel = self.selected_job_id == Some(jid);
                                let has_failed = j.failed_items > 0;
                                let can_cancel = is_migration_job_cancellable(&j.status);
                                let total_f = (j.total_items.max(1)) as f32;
                                let ok_frac = (j.completed_items.max(0) as f32 / total_f).clamp(0.0, 1.0);
                                let err_frac = (j.failed_items.max(0) as f32 / total_f).clamp(0.0, 1.0);
                                let verify_pill = match j
                                    .verify_status
                                    .as_deref()
                                    .map(|s| s.trim().to_ascii_uppercase())
                                    .as_deref()
                                {
                                    Some("PASSED" | "SUCCESS" | "VALID") => tinted_badge(
                                        MigrationMsg::VerifyPillPassed.get(locale),
                                        tokens.success,
                                        tokens,
                                    ),
                                    Some("FAILED" | "MISMATCH" | "INVALID") => tinted_badge(
                                        MigrationMsg::VerifyPillMismatch.get(locale),
                                        tokens.danger,
                                        tokens,
                                    ),
                                    Some(other) if !other.is_empty() => {
                                        tinted_badge(other.to_string(), tokens.warning, tokens)
                                    }
                                    _ => neutral_badge(
                                        MigrationMsg::VerifyPillUnverified.get(locale),
                                        tokens,
                                    ),
                                };
                                list_row(("mig-job-row", jid as usize), is_sel, tokens)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_XS))
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .flex_wrap()
                                                    .child(tinted_badge(
                                                        format!("#{jid} {}", j.mode),
                                                        tokens.primary,
                                                        tokens,
                                                    ))
                                                    .child(tinted_badge(
                                                        j.status.clone(),
                                                        if matches!(
                                                            j.status.as_str(),
                                                            "COMPLETED" | "SUCCESS"
                                                        ) && !has_failed {
                                                            tokens.success
                                                        } else if has_failed || j.status == "FAILED" {
                                                            tokens.danger
                                                        } else {
                                                            tokens.warning
                                                        },
                                                        tokens,
                                                    ))
                                                    .child(verify_pill)
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .truncate()
                                                            .child(format!(
                                                                "{} → {}",
                                                                j.source_db_type, j.target_db_type
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_MD))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .w(px(136.0))
                                                            .flex_shrink_0()
                                                            .child(segmented_meter(
                                                                &[
                                                                    (ok_frac, tokens.success),
                                                                    (err_frac, tokens.danger),
                                                                ],
                                                                5.5,
                                                                tokens,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .truncate()
                                                            .child(format_job_progress(
                                                                j.completed_items,
                                                                j.total_items,
                                                                j.failed_items,
                                                                j.migrated_rows,
                                                                locale,
                                                            )),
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
                                                Button::new(("mig-items", jid as usize))
                                                    .ghost()
                                                    .small()
                                                    .label(MigrationMsg::BtnTableDetails.get(locale))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.selected_job_id = Some(jid);
                                                            this.reload_records(window, cx);
                                                        },
                                                    )),
                                            )
                                            .when(can_cancel, |d| {
                                                d.child(
                                                    Button::new(("mig-cancel", jid as usize))
                                                        .danger()
                                                        .small()
                                                        .icon(IconName::X)
                                                        .label(MigrationMsg::BtnCancelJob.get(locale))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.cancel_job(jid, window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .when(has_failed, |d| {
                                                d.child(
                                                    Button::new(("mig-retry", jid as usize))
                                                        .warning()
                                                        .small()
                                                        .icon(IconName::RefreshCw)
                                                        .label(
                                                            MigrationMsg::BtnRetryFailed.get(locale),
                                                        )
                                                        .loading(self.busy)
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.retry_failed(jid, window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new(("mig-verify", jid as usize))
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::CircleCheck)
                                                    .label(
                                                        MigrationMsg::BtnVerifyL3AndReport
                                                            .get(locale),
                                                    )
                                                    .loading(self.busy)
                                                    .disabled(self.busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.verify_job(
                                                                jid,
                                                                VerificationLevel::L3FullHash,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            ),
                                    )
                            }))
                            .into_any_element()
                            }),
                        tokens,
                    ))
                    .when(!items.is_empty(), |d| {
                        d.child(section_group(
                            format_table_items_header(items.len(), locale),
                            None,
                            None,
                            section_card(tokens).children(items.into_iter().map(|it| {
                                    let st_up = it.status.trim().to_ascii_uppercase();
                                    let item_color = match st_up.as_str() {
                                        "COMPLETED" | "SUCCESS" => tokens.success,
                                        "FAILED" | "ERROR" => tokens.danger,
                                        "RUNNING" => tokens.primary,
                                        _ => tokens.warning,
                                    };
                                    let row_pct = if it.source_rows > 0 {
                                        (it.migrated_rows as f32 / it.source_rows as f32) * 100.0
                                    } else if matches!(st_up.as_str(), "COMPLETED" | "SUCCESS") {
                                        100.0
                                    } else {
                                        0.0
                                    };
                                    flat_row(tokens)
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format_table_item_progress(
                                                            &it.source_name,
                                                            &it.target_name,
                                                            it.migrated_rows,
                                                            it.source_rows,
                                                            locale,
                                                        )),
                                                )
                                                .when_some(
                                                    it.error_message
                                                        .filter(|e| !e.trim().is_empty()),
                                                    |d2, err| {
                                                        d2.child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.danger,
                                                                ))
                                                                .child(err),
                                                        )
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .flex_shrink_0()
                                                .child(
                                                    div()
                                                        .w(px(72.0))
                                                        .child(progress_bar(
                                                            ("mig-item-prog", it.id as usize),
                                                            Some(row_pct),
                                                            item_color,
                                                            5.0,
                                                        )),
                                                )
                                                .child(tinted_badge(it.status, item_color, tokens)),
                                        )
                                })),
                            tokens,
                        ))
                    })
                    .when_some(self.last_verification.clone(), |d, rep| {
                        let passed_cnt = rep.tables.iter().filter(|t| t.passed).count();
                        let diff_cnt = rep.tables.len().saturating_sub(passed_cnt);
                        let banner_hex = if rep.passed {
                            tokens.success
                        } else {
                            tokens.danger
                        };
                        d.child(
                            callout_box(banner_hex).child(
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
                                            .child(tinted_badge(
                                                if rep.passed {
                                                    MigrationMsg::VerifyBannerPassed.get(locale)
                                                } else {
                                                    MigrationMsg::VerifyBannerMismatch.get(locale)
                                                },
                                                banner_hex,
                                                tokens,
                                            ))
                                            .child(mono_code_badge(
                                                rep.level.as_str().to_string(),
                                                tokens,
                                            ))
                                            .child(tinted_badge(
                                                format_verified_matched_tables(passed_cnt, locale),
                                                tokens.success,
                                                tokens,
                                            ))
                                            .when(diff_cnt > 0, |d2| {
                                                d2.child(tinted_badge(
                                                    format_verified_diff_tables(diff_cnt, locale),
                                                    tokens.danger,
                                                    tokens,
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format_verified_at(&rep.verified_at, locale)),
                                    ),
                            ),
                        )
                    })
                    .when_some(self.report_editor.clone(), |d, ed| {
                        let md_copy = md_text.clone().unwrap_or_default();
                        let md_save = md_copy.clone();
                        d.child(section_group(
                            MigrationMsg::ReportMarkdownTitle.get(locale),
                            None,
                            Some(
                                div()
                                    .flex()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        Button::new("mig-copy-md")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label(MigrationMsg::BtnCopyReport.get(locale))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    md_copy.clone(),
                                                ));
                                            }),
                                    )
                                    .child(
                                        Button::new("mig-save-md")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Download)
                                            .label(MigrationMsg::BtnDownloadMd.get(locale))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let data = md_save.clone();
                                                let suggested = this
                                                    .selected_job_id
                                                    .map(|id| format!("migration-report-{id}.md"))
                                                    .unwrap_or_else(|| {
                                                        "migration-report.md".to_string()
                                                    });
                                                let platform =
                                                    this.app_state.read(cx).platform().clone();
                                                let weak = cx.entity().downgrade();
                                                cx.spawn_in(window, async move |_, cx| {
                                                    let res = platform
                                                        .save_bytes(
                                                            &suggested,
                                                            "text/markdown; charset=utf-8",
                                                            data.into_bytes(),
                                                        )
                                                        .await;
                                                    update_weak(&weak, cx, |this, _, cx| {
                                                        let locale =
                                                            this.app_state.read(cx).locale();
                                                        match res {
                                                            Ok(SaveOutcome::SavedToPath(p)) => {
                                                                let ps = p.display().to_string();
                                                                let msg = format_report_saved(
                                                                    &ps, locale,
                                                                );
                                                                this.status_msg =
                                                                    Some((true, msg.clone()));
                                                                this.app_state.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.remember_export_dir(
                                                                            &p, cx,
                                                                        );
                                                                        s.push_notification(
                                                                            NotificationKind::Success,
                                                                            MigrationMsg::ReportNotifTitle.get(locale),
                                                                            msg,
                                                                            Some(ps),
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            }
                                                            Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                                                                let msg = format_report_saved(
                                                                    &file_name, locale,
                                                                );
                                                                this.status_msg =
                                                                    Some((true, msg.clone()));
                                                                this.app_state.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.push_notification(
                                                                            NotificationKind::Success,
                                                                            MigrationMsg::ReportNotifTitle.get(locale),
                                                                            msg,
                                                                            None,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            }
                                                            Ok(SaveOutcome::Cancelled) => {}
                                                            Err(err) => {
                                                                this.status_msg = Some((
                                                                    false,
                                                                    format_report_save_failed(
                                                                        &err.message,
                                                                        locale,
                                                                    ),
                                                                ));
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    )
                                    .into_any_element(),
                            ),
                            section_card(tokens).child(
                                div().h(px(200.0)).child(
                                    Editor::new(&ed).h_full().bordered(true).readonly(true),
                                ),
                            ),
                            tokens,
                        ))
                    }),
            )
    }

    fn render_artifacts_tab(
        &self,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let arts = self.artifacts.clone();
        div()
            .id("mig-arts-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(centered_content().child(section_group(
                format_artifacts_section_title(arts.len(), locale),
                None,
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            Button::new("mig-upload-art")
                                .primary()
                                .small()
                                .icon(IconName::Upload)
                                .label(MigrationMsg::BtnUploadArtifact.get(locale))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.upload_artifact(window, cx);
                                })),
                        )
                        .child(
                            Button::new("mig-refresh-arts")
                                .secondary()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label(MigrationMsg::BtnRefresh.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reload_records(window, cx);
                                })),
                        )
                        .into_any_element(),
                ),
                section_card(tokens).child(if arts.is_empty() {
                            PanelEmpty::render(
                                IconName::Folder,
                                MigrationMsg::EmptyArtifactsTitle.get(locale),
                                Some(MigrationMsg::EmptyArtifactsSubtitle.get(locale).into()),
                                tokens,
                            )
                            .into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_2XS))
                                .children(arts.into_iter().map(|a| {
                                    let aid = a.id;
                                    list_row(("mig-art-row", aid as usize), false, tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_2XS))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!("#{aid} {}", a.name)),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .min_w_0()
                                                        .child(mono_code_badge(
                                                            a.source_db_type,
                                                            tokens,
                                                        ))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text_secondary,
                                                                ))
                                                                .child(format_artifact_row_meta(
                                                                    a.table_count,
                                                                    a.total_rows,
                                                                    &format_byte_size(
                                                                        a.file_size.max(0) as u64,
                                                                    ),
                                                                    &a.file_path,
                                                                    locale,
                                                                )),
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
                                                    Button::new(("mig-use-art", aid as usize))
                                                        .secondary()
                                                        .small()
                                                        .label(
                                                            MigrationMsg::BtnUseForImport
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.selected_artifact_id =
                                                                    Some(aid);
                                                                this.artifact_select.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_selected_value(
                                                                            &aid, window, cx,
                                                                        );
                                                                    },
                                                                );
                                                                let _ =
                                                                    apply_wizard_mode_transition(
                                                                        &mut this.mode,
                                                                        MigrationWizardMode::ImportArtifact,
                                                                        &mut this.assessment,
                                                                    );
                                                                this.mode_select.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_selected_value(
                                                                            &MigrationWizardMode::ImportArtifact,
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                                this.wizard_step = 0;
                                                                this.sub_tab =
                                                                    MigrationSubTab::Wizard;
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("mig-dl-art", aid as usize))
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Download)
                                                        .label(
                                                            MigrationMsg::BtnDownloadArtifact
                                                                .get(locale),
                                                        )
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.download_artifact(
                                                                    aid, window, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new(("mig-del-art", aid as usize))
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Trash)
                                                        .label(
                                                            MigrationMsg::BtnDeleteArtifact
                                                                .get(locale),
                                                        )
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.delete_artifact(
                                                                    aid, window, cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        )
                                }))
                                .into_any_element()
                        }),
                tokens,
            )))
    }
}

impl Render for MigrationPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        self.sync_artifact_select(locale, window, cx);
        let ent_tab = cx.entity();
        let sub_bar = SegmentedControl::new("mig-sub-tab-ctrl").md().items(
            [
                (
                    MigrationSubTab::Wizard,
                    SharedString::from(MigrationMsg::SubTabWizard.get(locale)),
                ),
                (
                    MigrationSubTab::Jobs,
                    SharedString::from(format_sub_tab_jobs(self.jobs.len(), locale)),
                ),
                (
                    MigrationSubTab::Artifacts,
                    SharedString::from(format_sub_tab_artifacts(self.artifacts.len(), locale)),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (tab, lbl))| {
                let ent = ent_tab.clone();
                SegmentedOption::new(("mig-sub-tab", ix), lbl)
                    .selected(self.sub_tab == tab)
                    .on_select(move |_, cx| {
                        ent.update(cx, |this, cx| {
                            this.sub_tab = tab;
                            cx.notify();
                        });
                    })
            }),
        );

        let content = match self.sub_tab {
            MigrationSubTab::Wizard => self
                .render_wizard_tab(locale, &tokens, cx)
                .into_any_element(),
            MigrationSubTab::Jobs => self.render_jobs_tab(locale, &tokens, cx).into_any_element(),
            MigrationSubTab::Artifacts => self
                .render_artifacts_tab(locale, &tokens, cx)
                .into_any_element(),
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .mx_auto()
                    .flex_shrink_0()
                    .child(sub_bar),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(MGMT_CONTENT_MAX_W))
                        .mx_auto()
                        .flex_shrink_0()
                        .child(inline_feedback_banner(ok, msg, &tokens)),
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
    use zql_core::i18n::contains_cjk;

    #[test]
    fn parses_column_type_overrides_ignoring_comments() {
        let map = parse_column_type_overrides(
            "# override\norders.amount = NUMERIC(18,2)\nusers.bio=CLOB\n",
        );
        assert_eq!(
            map.get("orders.amount").map(String::as_str),
            Some("NUMERIC(18,2)")
        );
        assert_eq!(map.get("users.bio").map(String::as_str), Some("CLOB"));
    }

    #[test]
    fn trilingual_wizard_and_policy_labels_are_complete_and_clean() {
        let modes = [
            MigrationWizardMode::DirectOnline,
            MigrationWizardMode::ExportArtifact,
            MigrationWizardMode::ImportArtifact,
        ];
        let conflicts = [
            MigrationConflictMode::Fail,
            MigrationConflictMode::Skip,
            MigrationConflictMode::Truncate,
            MigrationConflictMode::Recreate,
        ];
        let cases = [
            IdentifierCasePolicy::Preserve,
            IdentifierCasePolicy::Lower,
            IdentifierCasePolicy::Upper,
        ];
        let verify_levels = [
            VerificationLevel::None,
            VerificationLevel::L1Count,
            VerificationLevel::L2Sampled,
            VerificationLevel::L3FullHash,
        ];

        for &loc in Locale::ALL {
            for mode in modes {
                let lbl = wizard_mode_label(mode, loc);
                let start = start_button_label(mode, loc);
                assert!(!lbl.trim().is_empty());
                assert!(!start.trim().is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "CJK in mode label: {lbl:?}");
                    assert!(!contains_cjk(start), "CJK in start label: {start:?}");
                }
            }
            for cm in conflicts {
                let lbl = conflict_mode_label(cm, loc);
                assert!(!lbl.trim().is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "CJK in conflict label: {lbl:?}");
                }
            }
            for cp in cases {
                let lbl = case_policy_label(cp, loc);
                assert!(!lbl.trim().is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "CJK in case policy label: {lbl:?}");
                }
            }
            for vl in verify_levels {
                let lbl = verify_level_label(vl, loc);
                assert!(!lbl.trim().is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "CJK in verify level label: {lbl:?}");
                }
            }
        }
    }

    #[test]
    fn wizard_mode_transition_clears_assessment_only_on_actual_mode_change() {
        let dummy = MigrationAssessment {
            source_db_type: zql_core::DbType::PostgreSql,
            target_db_type: zql_core::DbType::MySql,
            source_schema: None,
            target_schema: None,
            tables: Vec::new(),
            execution_order: Vec::new(),
            cyclic_tables: Vec::new(),
            policy_warnings: Vec::new(),
            program_object_warnings: Vec::new(),
            ready: true,
        };
        let mut mode = MigrationWizardMode::DirectOnline;
        let mut assessment = Some(dummy);

        // Selecting the same mode keeps existing assessment intact.
        assert!(!apply_wizard_mode_transition(
            &mut mode,
            MigrationWizardMode::DirectOnline,
            &mut assessment
        ));
        assert!(assessment.is_some());

        // Switching to a different mode clears stale assessment.
        assert!(apply_wizard_mode_transition(
            &mut mode,
            MigrationWizardMode::ExportArtifact,
            &mut assessment
        ));
        assert_eq!(mode, MigrationWizardMode::ExportArtifact);
        assert!(assessment.is_none());
    }

    #[test]
    fn migration_conflict_select_items_mark_destructive_strategies_danger() {
        let items = build_migration_conflict_items(Locale::ZhCn);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].tone, SelectTone::Normal);
        assert_eq!(items[1].tone, SelectTone::Normal);
        assert_eq!(items[2].tone, SelectTone::Danger);
        assert_eq!(items[3].tone, SelectTone::Danger);
    }

    #[test]
    fn parses_migration_concurrency_strictly_and_validates_required_inputs_preflight() {
        assert_eq!(parse_migration_concurrency_for("", Locale::En), Ok(None));
        assert_eq!(
            parse_migration_concurrency_for("4", Locale::En),
            Ok(Some(4))
        );
        assert_eq!(
            parse_migration_concurrency_for("8", Locale::En),
            Ok(Some(8))
        );
        assert!(parse_migration_concurrency_for("0", Locale::En).is_err());
        assert!(parse_migration_concurrency_for("9", Locale::En).is_err());
        assert!(parse_migration_concurrency_for("abc", Locale::En).is_err());

        assert!(
            validate_migration_start_inputs(
                MigrationWizardMode::DirectOnline,
                None,
                Some(2),
                None,
                "4",
                Locale::ZhCn
            )
            .is_err()
        );
        assert!(
            validate_migration_start_inputs(
                MigrationWizardMode::DirectOnline,
                Some(1),
                None,
                None,
                "4",
                Locale::ZhCn
            )
            .is_err()
        );
        assert!(
            validate_migration_start_inputs(
                MigrationWizardMode::ImportArtifact,
                None,
                Some(2),
                None,
                "4",
                Locale::ZhCn
            )
            .is_err()
        );
        assert_eq!(
            validate_migration_start_inputs(
                MigrationWizardMode::DirectOnline,
                Some(1),
                Some(2),
                None,
                "4",
                Locale::ZhCn
            ),
            Ok(Some(4))
        );
        assert!(is_migration_job_cancellable("RUNNING"));
        assert!(is_migration_job_cancellable("queued"));
        assert!(!is_migration_job_cancellable("COMPLETED"));
    }
}
