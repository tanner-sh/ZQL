use crate::runtime::{ensure_production_confirmation, run_on_tokio, update_weak};
use crate::style::{
    MGMT_CONTENT_MAX_W, centered_content, field_label, flat_row, group_header, inline_field,
    list_row, neutral_pill, section_stack, soft_pill,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
    },
    div, px,
};
use zql_ops::{
    AppServices, DirectMigrationRequest, ExportArtifactRequest, IdentifierCasePolicy,
    ImportArtifactRequest, MigrationAssessRequest, MigrationAssessment, MigrationConflictMode,
    MigrationOptions, MigrationVerificationReport, VerificationLevel,
};
use zql_store::{MigrationArtifactRecord, MigrationItemRecord, MigrationJobRecord};
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, PanelEmpty, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens, inline_feedback_banner,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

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
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    sub_tab: MigrationSubTab,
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
    _app_state_sub: Subscription,
}

async fn confirm_migration(
    state: Entity<AppState>,
    source: Option<zql_core::ConnectionProfile>,
    target: Option<zql_core::ConnectionProfile>,
    cx: &mut gpui_kit::AsyncWindowContext,
) -> zql_core::ZqlResult<(Option<String>, Option<String>)> {
    let src = ensure_production_confirmation(
        state.clone(), source, "读取迁移源库", Some("迁移任务将读取所选源表的数据。".into()), cx,
    ).await?;
    let dst = ensure_production_confirmation(
        state, target, "写入迁移目标库", Some("迁移任务将在目标库建表并批量写入数据。".into()), cx,
    ).await?;
    Ok((src, dst))
}

impl MigrationPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            sub_tab: MigrationSubTab::Wizard,
            mode: MigrationWizardMode::DirectOnline,
            source_conn_id: active,
            target_conn_id: None,
            selected_artifact_id: None,
            src_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("源 Schema（可选）")),
            dst_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("目标 Schema（可选）")),
            tables_input: cx.new(|cx| InputState::new(window, cx).placeholder("指定表名（逗号分隔，留空迁移全库表）")),
            artifact_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("迁移包名称（如 orders_v1.zqlpkg）")),
            concurrency_input: cx.new(|cx| InputState::new(window, cx).placeholder("并发数 1-8").default_value("4")),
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
            _app_state_sub,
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
            .split([',', '，'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn opt_input(e: &Entity<InputState>, cx: &Context<Self>) -> Option<String> {
        let v = e.read(cx).value().trim().to_string();
        if v.is_empty() { None } else { Some(v) }
    }

    fn run_assess(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                match res {
                    Ok(a) => {
                        this.status_msg = Some((
                            a.ready,
                            format!(
                                "迁移评估完成：{} → {}（{} 张表，循环表 {}）",
                                a.source_db_type.label(),
                                a.target_db_type.label(),
                                a.tables.len(),
                                a.cyclic_tables.len()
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
            let Ok((src, dst)) = confirm_migration(app_state, source_profile, target_profile, cx).await else {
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
                        let s = src_cid.ok_or_else(|| zql_core::ZqlError::bad_request("请选择源连接"))?;
                        let t = dst_cid.ok_or_else(|| zql_core::ZqlError::bad_request("请选择目标连接"))?;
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
                        let s = src_cid.ok_or_else(|| zql_core::ZqlError::bad_request("请选择源连接"))?;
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
                        let a = art_id.ok_or_else(|| zql_core::ZqlError::bad_request("请选择迁移包 (.zqlpkg)"))?;
                        let t = dst_cid.ok_or_else(|| zql_core::ZqlError::bad_request("请选择目标连接"))?;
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
                match res {
                    Ok(summary) => {
                        let jid = summary.job.id;
                        this.selected_job_id = Some(jid);
                        this.last_verification = summary.verification;
                        this.status_msg = Some((
                            summary.job.failed_items == 0,
                            format!(
                                "迁移任务 #{} 状态：{}（成功 {}/{}，失败 {}，迁移 {} 行）",
                                jid,
                                summary.job.status,
                                summary.job.completed_items,
                                summary.job.total_items,
                                summary.job.failed_items,
                                summary.job.migrated_rows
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
        let source = job.source_connection_id.and_then(|id| state.read(cx).connection_by_id(id).cloned());
        let target = job.target_connection_id.and_then(|id| state.read(cx).connection_by_id(id).cloned());
        self.busy = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok((src, dst)) = confirm_migration(state, source, target, cx).await else {
                update_weak(&weak, cx, |this, _, cx| {
                    this.busy = false;
                    cx.notify();
                });
                return;
            };
            let res = run_on_tokio(async move {
                services.ops.migration.retry_with_confirmations(job_id, "desktop", src, dst).await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(s) => {
                        this.status_msg = Some((
                            s.job.failed_items == 0,
                            format!("断点续传重试完成 #{}：{}", s.job.id, s.job.status),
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
                match res {
                    Ok((rep, md)) => {
                        this.status_msg = Some((
                            rep.passed,
                            format!(
                                "校验完成 ({})：{}",
                                rep.level.as_str(),
                                if rep.passed { "全部通过" } else { "存在差异" }
                            ),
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

    fn render_wizard_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let supported = self.services.ops.migration.supported_dialects();

        div()
            .id("mig-wizard-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Mode selector + 11 dialects pill strip
                    .child(
                        div()
                            .w_full()
                            .pb(px(SPACE_MD))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .flex_wrap()
                            .child(
                                div().flex().gap(px(SPACE_SM)).children(
                                    [
                                        (MigrationWizardMode::DirectOnline, "在线直迁 (Direct)"),
                                        (MigrationWizardMode::ExportArtifact, "导出迁移包 (.zqlpkg)"),
                                        (MigrationWizardMode::ImportArtifact, "导入迁移包 (.zqlpkg)"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, (m, lbl))| {
                                        let active = self.mode == m;
                                        Button::new(("mig-mode", i))
                                            .xsmall()
                                            .label(lbl)
                                            .when(active, |b| b.secondary())
                                            .when(!active, |b| b.ghost())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.mode = m;
                                                this.assessment = None;
                                                cx.notify();
                                            }))
                                    }),
                                ),
                            )
                            .child(neutral_pill(
                                format!("支持 {} 种数据库方言", supported.len()),
                                tokens,
                            )),
                    )
                    // Source & Target selection section
                    .child(
                        section_stack()
                            .child(group_header("迁移源、目标与策略配置", None, None, tokens))
                            .when(self.mode != MigrationWizardMode::ImportArtifact, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .flex_wrap()
                                        .child(field_label("源连接：", tokens))
                                        .children(connections.iter().map(|c| {
                                            let cid = c.id;
                                            let active = self.source_conn_id == Some(cid);
                                            Button::new(("mig-src", cid as usize))
                                                .xsmall()
                                                .label(c.name.clone())
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.source_conn_id = Some(cid);
                                                    cx.notify();
                                                }))
                                        })),
                                )
                            })
                            .when(self.mode == MigrationWizardMode::ImportArtifact, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .flex_wrap()
                                        .child(field_label("选择 .zqlpkg 迁移包：", tokens))
                                        .children(self.artifacts.iter().map(|a| {
                                            let aid = a.id;
                                            let active = self.selected_artifact_id == Some(aid);
                                            Button::new(("mig-art", aid as usize))
                                                .xsmall()
                                                .label(format!(
                                                    "#{aid} {} ({} 表)",
                                                    a.name, a.table_count
                                                ))
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_artifact_id = Some(aid);
                                                    cx.notify();
                                                }))
                                        })),
                                )
                            })
                            .when(self.mode != MigrationWizardMode::ExportArtifact, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .flex_wrap()
                                        .child(field_label("目标连接：", tokens))
                                        .children(connections.iter().map(|c| {
                                            let cid = c.id;
                                            let active = self.target_conn_id == Some(cid);
                                            Button::new(("mig-dst", cid as usize))
                                                .xsmall()
                                                .label(c.name.clone())
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.target_conn_id = Some(cid);
                                                    cx.notify();
                                                }))
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .w(px(140.0))
                                            .child(Input::new(&self.src_schema_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .w(px(140.0))
                                            .child(Input::new(&self.dst_schema_input).xsmall()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.tables_input).xsmall()),
                                    )
                                    .child(inline_field(
                                        "并发数",
                                        div()
                                            .w(px(64.0))
                                            .child(Input::new(&self.concurrency_input).xsmall())
                                            .into_any_element(),
                                        tokens,
                                    )),
                            )
                            .when(self.mode == MigrationWizardMode::ExportArtifact, |d| {
                                d.child(Input::new(&self.artifact_name_input).xsmall())
                            })
                            // Conflict mode, Case Policy, Verification level
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_LG))
                                    .flex_wrap()
                                    .child(
                                        div().flex().gap(px(SPACE_XS)).children(
                                            [
                                                (MigrationConflictMode::Fail, "冲突失败"),
                                                (MigrationConflictMode::Skip, "跳过已存在"),
                                                (MigrationConflictMode::Truncate, "清空重写"),
                                                (MigrationConflictMode::Recreate, "删表重建"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (cm, lbl))| {
                                                let active = self.conflict_mode == cm;
                                                Button::new(("mig-cm", i))
                                                    .xsmall()
                                                    .label(lbl)
                                                    .when(active, |b| b.secondary())
                                                    .when(!active, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.conflict_mode = cm;
                                                        cx.notify();
                                                    }))
                                            }),
                                        ),
                                    )
                                    .child(
                                        div().flex().gap(px(SPACE_XS)).children(
                                            [
                                                (IdentifierCasePolicy::Preserve, "保留大小写"),
                                                (IdentifierCasePolicy::Lower, "全小写"),
                                                (IdentifierCasePolicy::Upper, "全大写"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (cp, lbl))| {
                                                let active = self.case_policy == cp;
                                                Button::new(("mig-cp", i))
                                                    .xsmall()
                                                    .label(lbl)
                                                    .when(active, |b| b.secondary())
                                                    .when(!active, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.case_policy = cp;
                                                        cx.notify();
                                                    }))
                                            }),
                                        ),
                                    )
                                    .child(
                                        div().flex().gap(px(SPACE_XS)).children(
                                            [
                                                (VerificationLevel::L1Count, "L1 行数"),
                                                (VerificationLevel::L2Sampled, "L2 采样"),
                                                (VerificationLevel::L3FullHash, "L3 全量哈希"),
                                            ]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, (vl, lbl))| {
                                                let active = self.verify_level == vl;
                                                Button::new(("mig-vl", i))
                                                    .xsmall()
                                                    .label(lbl)
                                                    .when(active, |b| b.secondary())
                                                    .when(!active, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.verify_level = vl;
                                                        cx.notify();
                                                    }))
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(field_label(
                                        "列类型映射覆盖（每行一条：table.column=TARGET_TYPE，可选）",
                                        tokens,
                                    ))
                                    .child(
                                        div().h(px(64.0)).child(
                                            Editor::new(&self.overrides_editor)
                                                .h_full()
                                                .bordered(true),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .pt(px(SPACE_XS))
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Button::new("mig-assess-btn")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Eye)
                                            .label("迁移评估与 DDL 预览")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_assess(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("mig-start-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("启动迁移任务")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_migration(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    // Assessment Preview
                    .when_some(self.assessment.clone(), |d, a| {
                        d.child(
                            section_stack()
                                .child(group_header(
                                    format!(
                                        "评估结果：拓扑执行序 ({}) → {}",
                                        a.execution_order.len(),
                                        a.execution_order.join(" → ")
                                    ),
                                    None,
                                    None,
                                    tokens,
                                ))
                                .children(
                                    a.policy_warnings
                                        .into_iter()
                                        .chain(a.program_object_warnings)
                                        .map(|w| {
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.warning))
                                                .child(format!("⚠ {w}"))
                                        }),
                                )
                                .children(a.tables.into_iter().take(20).map(|t| {
                                    let mapping_preview = t
                                        .column_mappings
                                        .iter()
                                        .take(6)
                                        .map(|m| {
                                            format!(
                                                "{}: {}→{}",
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
                                                .child(format!(
                                                    "{} → {}",
                                                    t.source_name, t.target_name
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(mapping_preview),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.code_keyword))
                                                .truncate()
                                                .child(t.target_create_ddl),
                                        )
                                })),
                        )
                    }),
            )
    }

    fn render_jobs_tab(
        &self,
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
                    .child(group_header(
                        format!("迁移任务列表 ({})", jobs.len()),
                        None,
                        Some(
                            Button::new("mig-refresh-jobs")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RefreshCw)
                                .label("刷新")
                                .on_click(cx.listener(|this, _, _, cx| this.reload_records(cx)))
                                .into_any_element(),
                        ),
                        tokens,
                    ))
                    .child(if jobs.is_empty() {
                        PanelEmpty::render(IconName::Layers, "暂无迁移任务", None, tokens)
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
                                list_row(("mig-job-row", jid as usize), is_sel, tokens)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_2XS))
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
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
                                                        ) {
                                                            tokens.success
                                                        } else {
                                                            tokens.warning
                                                        },
                                                        tokens,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(format!(
                                                                "{} → {}",
                                                                j.source_db_type, j.target_db_type
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child(format!(
                                                        "完成 {}/{} 表 · 失败 {} · 迁移 {} 行 · 校验: {}",
                                                        j.completed_items,
                                                        j.total_items,
                                                        j.failed_items,
                                                        j.migrated_rows,
                                                        j.verify_status
                                                            .as_deref()
                                                            .unwrap_or("未校验")
                                                    )),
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
                                                    .xsmall()
                                                    .label("表详情")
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
                                                        .xsmall()
                                                        .icon(IconName::RefreshCw)
                                                        .label("重试失败项")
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
                                                    .xsmall()
                                                    .icon(IconName::CircleCheck)
                                                    .label("L3 校验 & 报告")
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
                    })
                    .when(!items.is_empty(), |d| {
                        d.child(
                            section_stack()
                                .child(group_header(
                                    format!("表迁移明细 ({})", items.len()),
                                    None,
                                    None,
                                    tokens,
                                ))
                                .children(items.into_iter().map(|it| {
                                    flat_row(tokens)
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .truncate()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "{} → {} · {}/{} 行 {}",
                                                    it.source_name,
                                                    it.target_name,
                                                    it.migrated_rows,
                                                    it.source_rows,
                                                    it.error_message.as_deref().unwrap_or("")
                                                )),
                                        )
                                        .child(soft_pill(it.status, tokens.primary, tokens))
                                })),
                        )
                    })
                    .when_some(self.report_editor.clone(), |d, ed| {
                        let md_copy = md_text.clone().unwrap_or_default();
                        let md_save = md_copy.clone();
                        d.child(
                            section_stack()
                                .child(group_header(
                                    "迁移校验报告 (Markdown)",
                                    None,
                                    Some(
                                        div()
                                            .flex()
                                            .gap(px(SPACE_XS))
                                            .child(
                                                Button::new("mig-copy-md")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Copy)
                                                    .label("复制报告")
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
                                                    .xsmall()
                                                    .icon(IconName::Download)
                                                    .label("下载 .md")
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
                                                                let path = dir.join(
                                                                    "migration-report.md",
                                                                );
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
                                                                            this.status_msg = Some((
                                                                                true,
                                                                                format!(
                                                                                    "报告已保存至 {}",
                                                                                    p.display()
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
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let arts = self.artifacts.clone();
        if arts.is_empty() {
            return PanelEmpty::render(IconName::Folder, "暂无 .zqlpkg 迁移包资产", None, tokens)
                .into_any_element();
        }
        div()
            .id("mig-arts-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2XS))
                        .children(arts.into_iter().map(|a| {
                            let aid = a.id;
                            flat_row(tokens)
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
                                                .truncate()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(format!(
                                                    "来源 {} · {} 表 · {} 行 · {} B · 路径 {}",
                                                    a.source_db_type,
                                                    a.table_count,
                                                    a.total_rows,
                                                    a.file_size,
                                                    a.file_path
                                                )),
                                        ),
                                )
                                .child(
                                    Button::new(("mig-use-art", aid as usize))
                                        .secondary()
                                        .xsmall()
                                        .label("用于导入")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.selected_artifact_id = Some(aid);
                                            this.mode = MigrationWizardMode::ImportArtifact;
                                            this.sub_tab = MigrationSubTab::Wizard;
                                            cx.notify();
                                        })),
                                )
                        })),
                ),
            )
            .into_any_element()
    }
}

impl Render for MigrationPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let tab_idx = match self.sub_tab {
            MigrationSubTab::Wizard => 0,
            MigrationSubTab::Jobs => 1,
            MigrationSubTab::Artifacts => 2,
        };
        let sub_bar = TabBar::new("mig-sub-tabs")
            .underline()
            .selected_index(tab_idx)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.sub_tab = match *ix {
                    1 => MigrationSubTab::Jobs,
                    2 => MigrationSubTab::Artifacts,
                    _ => MigrationSubTab::Wizard,
                };
                cx.notify();
            }))
            .child(Tab::new().label("迁移向导与评估"))
            .child(Tab::new().label(format!("任务监控与校验 ({})", self.jobs.len())))
            .child(Tab::new().label(format!("迁移包资产 .zqlpkg ({})", self.artifacts.len())));

        let content = match self.sub_tab {
            MigrationSubTab::Wizard => self.render_wizard_tab(&tokens, cx).into_any_element(),
            MigrationSubTab::Jobs => self.render_jobs_tab(&tokens, cx).into_any_element(),
            MigrationSubTab::Artifacts => self.render_artifacts_tab(&tokens, cx).into_any_element(),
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
impl MigWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_column_type_overrides_ignoring_comments() {
        let map = parse_column_type_overrides("# override\norders.amount = NUMERIC(18,2)\nusers.bio=CLOB\n");
        assert_eq!(map.get("orders.amount").map(String::as_str), Some("NUMERIC(18,2)"));
        assert_eq!(map.get("users.bio").map(String::as_str), Some("CLOB"));
    }
}
