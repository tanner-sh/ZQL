use crate::i18n::migration::{
    MigrationMsg, format_artifact_menu_item, format_artifact_ref, format_artifact_row_meta,
    format_artifact_selected_label, format_artifacts_section_title, format_assess_completed,
    format_assessment_result_header, format_conflict_and_verify_summary, format_job_progress,
    format_jobs_section_title, format_migration_job_summary, format_report_saved,
    format_retry_completed, format_sub_tab_artifacts, format_sub_tab_jobs,
    format_supported_dialects, format_table_item_progress, format_table_items_header,
    format_topological_order, format_verified_at, format_verified_diff_tables,
    format_verified_matched_tables, format_verify_completed,
};
use crate::runtime::{ensure_production_confirmation, run_on_tokio, update_weak};
use crate::style::{
    MGMT_CONTENT_MAX_W, action_bar, callout_box, callout_row, centered_content, control_well_bg,
    flat_row, form_cell, form_row, form_section, format_byte_size, group_header, labeled_field,
    list_row, mono_code_pill, neutral_pill, panel_toolbar, progress_meter, section_card,
    segmented_meter, soft_pill,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Side, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use zql_core::i18n::Locale;
use zql_core::{ConnectionProfile, Environment};
use zql_ops::{
    AppServices, DirectMigrationRequest, ExportArtifactRequest, IdentifierCasePolicy,
    ImportArtifactRequest, MigrationAssessRequest, MigrationAssessment, MigrationConflictMode,
    MigrationOptions, MigrationVerificationReport, VerificationLevel,
};
use zql_store::{MigrationArtifactRecord, MigrationItemRecord, MigrationJobRecord};
use zql_ui_shell::{
    AppState, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_LG, ICON_SM, ICON_XS, ROW_MENU, SPACE_2XL,
    SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, ThemeTokens, WorkbenchEvent,
    connection_avatar, connection_env_badge, connection_menu_item_for, db_type_badge,
    inline_feedback_banner, readonly_badge_for, segmented_text_item, segmented_trough,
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

fn mig_empty_block(
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    div()
        .w_full()
        .py(px(SPACE_2XL))
        .px(px(SPACE_LG))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(SPACE_XS))
        .child(
            Icon::new(icon)
                .size(px(ICON_LG))
                .text_color(ThemeTokens::color(tokens.text_disabled)),
        )
        .child(
            div()
                .text_size(px(FONT_LG))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(subtitle.into()),
        )
}

fn mig_conn_dropdown(
    id: &'static str,
    selected_id: Option<i64>,
    connections: &[ConnectionProfile],
    locale: Locale,
    tokens: &ThemeTokens,
    entity: Entity<MigrationPanelView>,
    is_source: bool,
) -> gpui_kit::AnyElement {
    let selected = selected_id.and_then(|cid| connections.iter().find(|c| c.id == cid));
    let trigger = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .child(connection_avatar(
            selected.map(|c| c.db_type),
            selected.map(|c| c.environment),
            18.0,
            tokens,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(FONT_MD))
                .text_color(ThemeTokens::color(if selected.is_some() {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
                .child(
                    selected
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| MigrationMsg::SelectDbConnection.get(locale).to_string()),
                ),
        )
        .when_some(selected, |d, c| {
            d.child(connection_env_badge(c.environment, &c.tags, tokens))
                .when(c.readonly, |d2| d2.child(readonly_badge_for(locale, tokens)))
        });

    let list = connections.to_vec();
    Button::new(id)
        .outline()
        .w_full()
        .dropdown_caret(true)
        .child(trigger)
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu
                .min_w(px(304.0))
                .max_h(px(320.0))
                .scrollable(true)
                .check_side(Side::Right);
            if list.is_empty() {
                menu = menu.item(
                    PopupMenuItem::new(MigrationMsg::NoAvailableConnections.get(locale))
                        .disabled(true),
                );
            } else {
                for c in &list {
                    let cid = c.id;
                    let checked = selected_id == Some(cid);
                    let ent = entity.clone();
                    menu = menu.item(connection_menu_item_for(c, false, checked, locale).on_click(
                        move |_, _, cx| {
                            ent.update(cx, |this, cx| {
                                if is_source {
                                    this.source_conn_id = Some(cid);
                                } else {
                                    this.target_conn_id = Some(cid);
                                }
                                cx.notify();
                            });
                        },
                    ));
                }
            }
            menu
        })
        .into_any_element()
}

/// Full 11-dialect Heterogeneous Database Migration Panel:
/// Direct Online / Export `.zqlpkg` / Import `.zqlpkg` wizard, Assessment & type mapping overrides,
/// Execution monitor with checkpoint `retry_failed` & cancel, and `L1`/`L2`/`L3_FULL_HASH`
/// verification + Markdown report export.
pub struct MigrationPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    sub_tab: MigrationSubTab,
    wizard_step: usize,
    mode: MigrationWizardMode,

    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    selected_artifact_id: Option<i64>,
    src_schema_input: Entity<InputState>,
    dst_schema_input: Entity<InputState>,
    tables_input: Entity<InputState>,
    artifact_name_input: Entity<InputState>,
    concurrency_input: Entity<InputState>,
    overrides_editor: Entity<EditorState>,

    conflict_mode: MigrationConflictMode,
    case_policy: IdentifierCasePolicy,
    verify_level: VerificationLevel,
    create_indexes: bool,

    assessment: Option<MigrationAssessment>,
    jobs: Vec<MigrationJobRecord>,
    selected_job_id: Option<i64>,
    selected_job_items: Vec<MigrationItemRecord>,
    artifacts: Vec<MigrationArtifactRecord>,
    last_verification: Option<MigrationVerificationReport>,
    report_markdown: Option<String>,
    report_editor: Option<Entity<EditorState>>,

    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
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
        Some(MigrationMsg::ConfirmReadSourceDetail.get(locale).to_string()),
        cx,
    )
    .await?;
    let dst = ensure_production_confirmation(
        state,
        target,
        MigrationMsg::ConfirmWriteTargetAction.get(locale),
        Some(MigrationMsg::ConfirmWriteTargetDetail.get(locale).to_string()),
        cx,
    )
    .await?;
    Ok((src, dst))
}

impl MigrationPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, initial_locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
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
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            services,
            app_state,
            sub_tab: MigrationSubTab::Wizard,
            wizard_step: 0,
            mode: MigrationWizardMode::DirectOnline,
            source_conn_id: active,
            target_conn_id: None,
            selected_artifact_id: None,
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
            case_policy: IdentifierCasePolicy::Preserve,
            verify_level: VerificationLevel::L3FullHash,
            create_indexes: true,
            assessment: None,
            jobs: Vec::new(),
            selected_job_id: None,
            selected_job_items: Vec::new(),
            artifacts: Vec::new(),
            last_verification: None,
            report_markdown: None,
            report_editor: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![app_obs, lang_sub],
        };
        view.reload_records(cx);
        view
    }

    pub fn reload_records(&mut self, cx: &mut Context<Self>) {
        self.jobs = self.services.ops.migration.list_jobs(50).unwrap_or_default();
        self.artifacts = self
            .services
            .ops
            .migration
            .list_artifacts(50)
            .unwrap_or_default();
        if self.selected_artifact_id.is_none() {
            self.selected_artifact_id = self.artifacts.first().map(|a| a.id);
        }
        if let Some(jid) = self.selected_job_id {
            self.selected_job_items = self
                .services
                .ops
                .migration
                .list_job_items(jid)
                .unwrap_or_default();
        }
        cx.notify();
    }

    fn build_options(&self, cx: &Context<Self>, prod_confirmed: bool) -> MigrationOptions {
        let concurrency = self
            .concurrency_input
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .ok();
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
            options: self.build_options(cx, false),
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.ops.migration.assess(&req).await }).await;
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
        let mode = self.mode;
        let src_cid = self.source_conn_id;
        let dst_cid = self.target_conn_id;
        let art_id = self.selected_artifact_id;
        let src_sc = Self::opt_input(&self.src_schema_input, cx);
        let dst_sc = Self::opt_input(&self.dst_schema_input, cx);
        let tables = self.parsed_tables(cx);
        let art_name = Self::opt_input(&self.artifact_name_input, cx);
        let conflict_mode = self.conflict_mode;
        let mut options = self.build_options(cx, false);
        let locale = self.app_state.read(cx).locale();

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

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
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

            let res = run_on_tokio(async move {
                match mode {
                    MigrationWizardMode::DirectOnline => {
                        let s = src_cid.ok_or_else(|| {
                            zql_core::ZqlError::bad_request(
                                MigrationMsg::ErrSelectSourceConn.get(locale),
                            )
                        })?;
                        let t = dst_cid.ok_or_else(|| {
                            zql_core::ZqlError::bad_request(
                                MigrationMsg::ErrSelectTargetConn.get(locale),
                            )
                        })?;
                        services
                            .ops
                            .migration
                            .start_direct_migration(DirectMigrationRequest {
                                source_connection_id: s,
                                source_schema: src_sc,
                                target_connection_id: t,
                                target_schema: dst_sc,
                                tables,
                                conflict_mode,
                                options,
                                actor: "desktop".into(),
                            })
                            .await
                    }
                    MigrationWizardMode::ExportArtifact => {
                        let s = src_cid.ok_or_else(|| {
                            zql_core::ZqlError::bad_request(
                                MigrationMsg::ErrSelectSourceConn.get(locale),
                            )
                        })?;
                        services
                            .ops
                            .migration
                            .export_to_artifact(ExportArtifactRequest {
                                source_connection_id: s,
                                source_schema: src_sc,
                                tables,
                                artifact_name: art_name,
                                storage_profile_id: None,
                                remote_path: None,
                                options,
                                actor: "desktop".into(),
                            })
                            .await
                    }
                    MigrationWizardMode::ImportArtifact => {
                        let a = art_id.ok_or_else(|| {
                            zql_core::ZqlError::bad_request(
                                MigrationMsg::ErrSelectArtifact.get(locale),
                            )
                        })?;
                        let t = dst_cid.ok_or_else(|| {
                            zql_core::ZqlError::bad_request(
                                MigrationMsg::ErrSelectTargetConn.get(locale),
                            )
                        })?;
                        services
                            .ops
                            .migration
                            .import_from_artifact(ImportArtifactRequest {
                                artifact_id: a,
                                target_connection_id: t,
                                target_schema: dst_sc,
                                tables,
                                conflict_mode,
                                options,
                                actor: "desktop".into(),
                            })
                            .await
                    }
                }
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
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
                        this.reload_records(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_failed(&mut self, job_id: i64, window: &mut Window, cx: &mut Context<Self>) {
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
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok((src, dst)) = confirm_migration(state, source, target, locale, cx).await else {
                update_weak(&weak, cx, |this, _, cx| {
                    this.busy = false;
                    cx.notify();
                });
                return;
            };
            let res = run_on_tokio(async move {
                services
                    .ops
                    .migration
                    .retry_with_confirmations(job_id, "desktop", src, dst)
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(s) => {
                        this.status_msg = Some((
                            s.job.failed_items == 0,
                            format_retry_completed(s.job.id, &s.job.status, locale),
                        ));
                        this.reload_records(cx);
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
        self.busy = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let rep = services.ops.migration.verify_job(job_id, level).await?;
                let md = services
                    .ops
                    .migration
                    .generate_markdown_report(job_id)
                    .unwrap_or_default();
                Ok::<_, zql_core::ZqlError>((rep, md))
            })
            .await;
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
                                    .hover(move |s| {
                                        if is_cur { s } else { s.bg(hover_bg) }
                                    })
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
            .child(neutral_pill(
                format_supported_dialects(dialect_count, locale),
                tokens,
            ))
    }

    fn render_wizard_step_0(
        &self,
        connections: &[ConnectionProfile],
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let entity = cx.entity().clone();
        let selected_art = self
            .selected_artifact_id
            .and_then(|aid| self.artifacts.iter().find(|a| a.id == aid));
        let art_label = selected_art
            .map(|a| {
                format_artifact_selected_label(a.id, &a.name, a.table_count, a.total_rows, locale)
            })
            .unwrap_or_else(|| MigrationMsg::SelectOfflinePackage.get(locale).to_string());
        let arts_list = self.artifacts.clone();
        let sel_art_id = self.selected_artifact_id;
        let ent_art = entity.clone();

        let source_cell = if self.mode == MigrationWizardMode::ImportArtifact {
            form_cell().child(labeled_field(
                MigrationMsg::FieldSourceArtifact.get(locale),
                Button::new("mig-art-select")
                    .outline()
                    .w_full()
                    .dropdown_caret(true)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(if selected_art.is_some() {
                                tokens.text
                            } else {
                                tokens.text_muted
                            }))
                            .child(art_label),
                    )
                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                        menu = menu.min_w(px(320.0)).max_h(px(300.0)).scrollable(true);
                        if arts_list.is_empty() {
                            menu = menu.item(
                                PopupMenuItem::new(
                                    MigrationMsg::NoPackagesExportFirst.get(locale),
                                )
                                .disabled(true),
                            );
                        } else {
                            for a in &arts_list {
                                let aid = a.id;
                                let ent = ent_art.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format_artifact_menu_item(
                                        a.id,
                                        &a.name,
                                        a.table_count,
                                        locale,
                                    ))
                                    .checked(sel_art_id == Some(aid))
                                    .on_click(move |_, _, cx| {
                                        ent.update(cx, |this, cx| {
                                            this.selected_artifact_id = Some(aid);
                                            cx.notify();
                                        });
                                    }),
                                );
                            }
                        }
                        menu
                    })
                    .into_any_element(),
                Some(MigrationMsg::HintSourceArtifactTab.get(locale).into()),
                tokens,
            ))
        } else {
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    MigrationMsg::FieldSourceConn.get(locale),
                    mig_conn_dropdown(
                        "mig-src-conn",
                        self.source_conn_id,
                        connections,
                        locale,
                        tokens,
                        entity.clone(),
                        true,
                    ),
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
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    MigrationMsg::FieldTargetConn.get(locale),
                    mig_conn_dropdown(
                        "mig-dst-conn",
                        self.target_conn_id,
                        connections,
                        locale,
                        tokens,
                        entity,
                        false,
                    ),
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

        let mut endpoints_section = form_section(
            MigrationMsg::SectionEndpoints.get(locale),
            Some(MigrationMsg::SectionEndpointsDesc.get(locale).into()),
            tokens,
        );
        if target_is_prod {
            endpoints_section = endpoints_section
                .border_color(ThemeTokens::color_alpha(tokens.danger, 0.45));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(
                form_section(
                    MigrationMsg::SectionExecutionMode.get(locale),
                    Some(MigrationMsg::SectionExecutionModeDesc.get(locale).into()),
                    tokens,
                )
                .child(
                    segmented_trough(tokens).self_start().children(
                        [
                            MigrationWizardMode::DirectOnline,
                            MigrationWizardMode::ExportArtifact,
                            MigrationWizardMode::ImportArtifact,
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, m)| {
                            let active = self.mode == m;
                            segmented_text_item(
                                ("mig-mode", i),
                                wizard_mode_label(m, locale),
                                active,
                                false,
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = m;
                                this.assessment = None;
                                cx.notify();
                            }))
                        }),
                    ),
                ),
            )
            .child(
                endpoints_section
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
            )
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
            .gap(px(SPACE_LG))
            .child(
                form_section(
                    MigrationMsg::SectionScopeAndConcurrency.get(locale),
                    Some(MigrationMsg::SectionScopeAndConcurrencyDesc.get(locale).into()),
                    tokens,
                )
                .child(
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
            )
            .child(
                form_section(
                    MigrationMsg::SectionPolicies.get(locale),
                    Some(MigrationMsg::SectionPoliciesDesc.get(locale).into()),
                    tokens,
                )
                .when(self.mode != MigrationWizardMode::ExportArtifact, |d| {
                    d.child(labeled_field(
                        MigrationMsg::FieldConflictMode.get(locale),
                        segmented_trough(tokens)
                            .w_full()
                            .children(
                                [
                                    (MigrationConflictMode::Fail, false),
                                    (MigrationConflictMode::Skip, false),
                                    (MigrationConflictMode::Truncate, true),
                                    (MigrationConflictMode::Recreate, true),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (cm, danger))| {
                                    let active = self.conflict_mode == cm;
                                    segmented_text_item(
                                        ("mig-cm", i),
                                        conflict_mode_label(cm, locale),
                                        active,
                                        danger,
                                        tokens,
                                    )
                                    .flex_1()
                                    .px(px(SPACE_MD))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conflict_mode = cm;
                                        cx.notify();
                                    }))
                                }),
                            )
                            .into_any_element(),
                        None,
                        tokens,
                    ))
                })
                .child(
                    form_row()
                        .child(labeled_field(
                            MigrationMsg::FieldCasePolicy.get(locale),
                            segmented_trough(tokens)
                                .w_full()
                                .children(
                                    [
                                        IdentifierCasePolicy::Preserve,
                                        IdentifierCasePolicy::Lower,
                                        IdentifierCasePolicy::Upper,
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, cp)| {
                                        let active = self.case_policy == cp;
                                        segmented_text_item(
                                            ("mig-cp", i),
                                            case_policy_label(cp, locale),
                                            active,
                                            false,
                                            tokens,
                                        )
                                        .flex_1()
                                        .px(px(SPACE_MD))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.case_policy = cp;
                                            cx.notify();
                                        }))
                                    }),
                                )
                                .into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            MigrationMsg::FieldVerifyLevel.get(locale),
                            segmented_trough(tokens)
                                .w_full()
                                .children(
                                    [
                                        VerificationLevel::L1Count,
                                        VerificationLevel::L2Sampled,
                                        VerificationLevel::L3FullHash,
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, vl)| {
                                        let active = self.verify_level == vl;
                                        segmented_text_item(
                                            ("mig-vl", i),
                                            verify_level_label(vl, locale),
                                            active,
                                            false,
                                            tokens,
                                        )
                                        .flex_1()
                                        .px(px(SPACE_MD))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.verify_level = vl;
                                            cx.notify();
                                        }))
                                    }),
                                )
                                .into_any_element(),
                            None,
                            tokens,
                        )),
                )
                .child(
                    Checkbox::new("mig-create-indexes")
                        .checked(self.create_indexes)
                        .label(MigrationMsg::CheckboxCreateIndexes.get(locale))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.create_indexes = *checked;
                            cx.notify();
                        })),
                ),
            )
            .child(
                form_section(
                    MigrationMsg::SectionTypeOverrides.get(locale),
                    Some(MigrationMsg::SectionTypeOverridesDesc.get(locale).into()),
                    tokens,
                )
                .child(
                    div().h(px(88.0)).child(
                        Editor::new(&self.overrides_editor)
                            .h_full()
                            .bordered(true),
                    ),
                ),
            )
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
            MigrationWizardMode::ExportArtifact => {
                Self::opt_input(&self.artifact_name_input, cx)
                    .unwrap_or_else(|| MigrationMsg::AutoNamedArchive.get(locale).into())
            }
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
                d.child(db_type_badge(c.db_type, tokens))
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
                d.child(db_type_badge(c.db_type, tokens))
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
            .gap(px(SPACE_LG))
            .child(
                form_section(
                    MigrationMsg::SectionSummaryAndAssess.get(locale),
                    Some(MigrationMsg::SectionSummaryAndAssessDesc.get(locale).into()),
                    tokens,
                )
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
            )
            .child(if let Some(a) = self.assessment.clone() {
                let warnings: Vec<String> = a
                    .policy_warnings
                    .into_iter()
                    .chain(a.program_object_warnings)
                    .collect();
                section_card(tokens)
                    .child(group_header(
                        format_assessment_result_header(a.tables.len(), locale),
                        (!a.execution_order.is_empty()).then(|| {
                            SharedString::from(format_topological_order(
                                &a.execution_order.join(" → "),
                                locale,
                            ))
                        }),
                        None,
                        tokens,
                    ))
                    .when(!warnings.is_empty(), |d| {
                        d.child(
                            callout_box(tokens.warning).children(warnings.into_iter().map(|w| {
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child(format!("• {w}"))
                            })),
                        )
                    })
                    .children(a.tables.into_iter().take(20).map(|t| {
                        let mono = mono_font.clone();
                        let mapping_preview = t
                            .column_mappings
                            .iter()
                            .take(6)
                            .map(|m| {
                                format!("{}: {} → {}", m.source_column, m.source_type, m.target_type)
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
                    }))
                    .into_any_element()
            } else {
                mig_empty_block(
                    IconName::Eye,
                    MigrationMsg::EmptyAssessmentTitle.get(locale),
                    MigrationMsg::EmptyAssessmentSubtitle.get(locale),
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
        let connections = self.app_state.read(cx).connections.clone();
        let dialect_count = self.services.ops.migration.supported_dialects().len();

        let step_body = match self.wizard_step {
            0 => self.render_wizard_step_0(&connections, locale, tokens, cx),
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
                                    .outline()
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
                    .child(
                        section_card(tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_jobs_section_title(jobs.len(), locale)),
                                    )
                                    .child(
                                        Button::new("mig-refresh-jobs")
                                            .outline()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(MigrationMsg::BtnRefresh.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reload_records(cx)
                                            })),
                                    ),
                            )
                            .child(if jobs.is_empty() {
                                mig_empty_block(
                                    IconName::Layers,
                                    MigrationMsg::EmptyJobsTitle.get(locale),
                                    MigrationMsg::EmptyJobsSubtitle.get(locale),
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
                                let total_f = (j.total_items.max(1)) as f32;
                                let ok_frac = (j.completed_items.max(0) as f32 / total_f).clamp(0.0, 1.0);
                                let err_frac = (j.failed_items.max(0) as f32 / total_f).clamp(0.0, 1.0);
                                let verify_pill = match j
                                    .verify_status
                                    .as_deref()
                                    .map(|s| s.trim().to_ascii_uppercase())
                                    .as_deref()
                                {
                                    Some("PASSED" | "SUCCESS" | "VALID") => soft_pill(
                                        MigrationMsg::VerifyPillPassed.get(locale),
                                        tokens.success,
                                        tokens,
                                    ),
                                    Some("FAILED" | "MISMATCH" | "INVALID") => soft_pill(
                                        MigrationMsg::VerifyPillMismatch.get(locale),
                                        tokens.danger,
                                        tokens,
                                    ),
                                    Some(other) if !other.is_empty() => {
                                        soft_pill(other.to_string(), tokens.warning, tokens)
                                    }
                                    _ => neutral_pill(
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
                                                    .child(soft_pill(
                                                        format!("#{jid} {}", j.mode),
                                                        tokens.primary,
                                                        tokens,
                                                    ))
                                                    .child(soft_pill(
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
                                                        move |this, _, _, cx| {
                                                            this.selected_job_id = Some(jid);
                                                            this.reload_records(cx);
                                                        },
                                                    )),
                                            )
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
                    )
                    .when(!items.is_empty(), |d| {
                        d.child(
                            section_card(tokens)
                                .child(group_header(
                                    format_table_items_header(items.len(), locale),
                                    None,
                                    None,
                                    tokens,
                                ))
                                .children(items.into_iter().map(|it| {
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
                                                        .child(progress_meter(
                                                            row_pct,
                                                            item_color,
                                                            5.0,
                                                            tokens,
                                                        )),
                                                )
                                                .child(soft_pill(it.status, item_color, tokens)),
                                        )
                                })),
                        )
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
                                            .child(soft_pill(
                                                if rep.passed {
                                                    MigrationMsg::VerifyBannerPassed.get(locale)
                                                } else {
                                                    MigrationMsg::VerifyBannerMismatch.get(locale)
                                                },
                                                banner_hex,
                                                tokens,
                                            ))
                                            .child(mono_code_pill(
                                                rep.level.as_str().to_string(),
                                                tokens,
                                            ))
                                            .child(soft_pill(
                                                format_verified_matched_tables(passed_cnt, locale),
                                                tokens.success,
                                                tokens,
                                            ))
                                            .when(diff_cnt > 0, |d2| {
                                                d2.child(soft_pill(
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
                        d.child(
                            section_card(tokens)
                                .child(group_header(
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
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                md_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                            )
                                            .child(
                                                Button::new("mig-save-md")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Download)
                                                    .label(MigrationMsg::BtnDownloadMd.get(locale))
                                                    .on_click(cx.listener(
                                                        move |_this, _, window, cx| {
                                                            let data = md_save.clone();
                                                            let weak = cx.entity().downgrade();
                                                            cx.spawn_in(window, async move |_, cx| {
                                                                let dir = std::env::var("HOME")
                                                                    .map(|h| {
                                                                        PathBuf::from(h)
                                                                            .join("Downloads")
                                                                    })
                                                                    .unwrap_or_else(|_| {
                                                                        std::env::temp_dir()
                                                                    });
                                                                let path = dir
                                                                    .join("migration-report.md");
                                                                let res =
                                                                    run_on_tokio(async move {
                                                                        let _ = tokio::fs::create_dir_all(
                                                                            &dir,
                                                                        )
                                                                        .await;
                                                                        tokio::fs::write(
                                                                            &path, data,
                                                                        )
                                                                        .await
                                                                        .map(|_| path)
                                                                    })
                                                                    .await;
                                                                update_weak(
                                                                    &weak,
                                                                    cx,
                                                                    |this, _, cx| {
                                                                        if let Ok(p) = res {
                                                                            let locale = this
                                                                                .app_state
                                                                                .read(cx)
                                                                                .locale();
                                                                            this.status_msg = Some((
                                                                                true,
                                                                                format_report_saved(
                                                                                    &p.display()
                                                                                        .to_string(),
                                                                                    locale,
                                                                                ),
                                                                            ));
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                );
                                                            })
                                                            .detach();
                                                        },
                                                    )),
                                            )
                                            .into_any_element(),
                                    ),
                                    tokens,
                                ))
                                .child(
                                    div().h(px(200.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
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
            .child(
                centered_content()
                    .child(
                        section_card(tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_artifacts_section_title(
                                                arts.len(),
                                                locale,
                                            )),
                                    )
                                    .child(
                                        Button::new("mig-refresh-arts")
                                            .outline()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(MigrationMsg::BtnRefresh.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reload_records(cx)
                                            })),
                                    ),
                            )
                            .child(if arts.is_empty() {
                                mig_empty_block(
                                    IconName::Folder,
                                    MigrationMsg::EmptyArtifactsTitle.get(locale),
                                    MigrationMsg::EmptyArtifactsSubtitle.get(locale),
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
                                                    .child(mono_code_pill(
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
                                        Button::new(("mig-use-art", aid as usize))
                                            .secondary()
                                            .small()
                                            .label(MigrationMsg::BtnUseForImport.get(locale))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_artifact_id = Some(aid);
                                                this.mode = MigrationWizardMode::ImportArtifact;
                                                this.wizard_step = 0;
                                                this.sub_tab = MigrationSubTab::Wizard;
                                                cx.notify();
                                            })),
                                    )
                            }))
                            .into_any_element()
                            }),
                    ),
            )
    }
}

impl Render for MigrationPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let sub_bar = segmented_trough(&tokens).children(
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
                let is_active = self.sub_tab == tab;
                let mut item = div()
                    .id(("mig-sub-tab", ix))
                    .h(px(ROW_MENU - 2.0))
                    .px(px(SPACE_LG))
                    .rounded(ThemeTokens::radius_sm())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .text_size(px(FONT_MD))
                    .font_weight(if is_active {
                        gpui_kit::FontWeight::MEDIUM
                    } else {
                        gpui_kit::FontWeight::NORMAL
                    })
                    .text_color(ThemeTokens::color(if is_active {
                        tokens.text
                    } else {
                        tokens.text_secondary
                    }))
                    .hover(|s| {
                        if is_active {
                            s
                        } else {
                            s.text_color(ThemeTokens::color(tokens.text))
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.sub_tab = tab;
                            cx.notify();
                        }),
                    );
                if is_active {
                    item = item
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .shadow(tokens.thumb_shadow());
                }
                item.child(lbl)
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
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(content))
    }
}

trait MigWhenExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
}

impl MigWhenExt for gpui_kit::Div {}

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
}
