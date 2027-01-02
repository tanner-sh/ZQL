use crate::i18n::data::{self as i18n, DataMsg};
use crate::runtime::{ensure_production_confirmation, request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        select::{SearchableVec, SelectEvent, SelectState},
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::collections::HashSet;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use zql_client::{
    ObjectPageQuery, ObjectSearchQuery, SaveOutcome, SnapshotTargetSaveRequest, WorkbenchClient,
};
use zql_core::dto::{
    DataDiffRequest, DataDiffResponse, DataSearchRequest, DataSearchResponse,
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult, ScheduledQueryCreateRequest,
    ScheduledQueryRecord, ScheduledQueryRunRecord, SchemaDiffOptions, SchemaDiffRequest,
    SchemaDiffResponse, SchemaDriftResponse, SchemaExportResponse, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SqlFileExecutionRecord,
};
use zql_core::{
    DbType, ErrorCode, ExportFormat, ImportConflictMode, StatusKind, WorkspaceStatus, i18n::Locale,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ConnectionSelectOptions, DropdownOption, DropdownSelect,
    DropdownTone, FONT_MD, FONT_SM, ICON_SM, MGMT_CONTENT_MAX_W, PanelEmpty, ROW_LIST,
    ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, ThemeTokens,
    WorkbenchEvent, active_mono_font, callout_box, callout_row, centered_content,
    connection_select_trigger, control_well_bg, flat_row, form_cell, form_row, format_byte_size,
    group_header, inline_feedback_banner, inline_field, labeled_field, list_row, mono_code_badge,
    neutral_badge, null_pill, panel_toolbar, progress_bar, section_card, settings_card,
    styled_form_select, table_head_strip, task_kind_badge_for, tinted_badge, type_chip,
    zql_icon_button,
};

fn build_transfer_source_mode_items(locale: Locale) -> Vec<PlainSelectItem<bool>> {
    vec![
        PlainSelectItem::new(false, DataMsg::TransferModeTable.get(locale)),
        PlainSelectItem::new(true, DataMsg::TransferModeCustomSql.get(locale)),
    ]
}

fn build_transfer_conflict_items() -> Vec<PlainSelectItem<ImportConflictMode>> {
    vec![
        PlainSelectItem::new(ImportConflictMode::Insert, "INSERT"),
        PlainSelectItem::new(ImportConflictMode::Skip, "SKIP"),
        PlainSelectItem::new(ImportConflictMode::Upsert, "UPSERT"),
    ]
}

const EXPORT_FORMAT_OPTIONS: &[(ExportFormat, DataMsg)] = &[
    (ExportFormat::Csv, DataMsg::ExportFmtCsv),
    (ExportFormat::Json, DataMsg::ExportFmtJson),
    (ExportFormat::Sql, DataMsg::ExportFmtSql),
    (ExportFormat::Xml, DataMsg::ExportFmtXml),
    (ExportFormat::Markdown, DataMsg::ExportFmtMarkdown),
    (ExportFormat::Xlsx, DataMsg::ExportFmtXlsx),
];

const TZ_PRESET_OPTIONS: &[&str] = &[
    "Asia/Shanghai",
    "UTC",
    "Asia/Tokyo",
    "America/New_York",
    "Europe/London",
];

fn export_format_accent(raw: &str, tokens: &ThemeTokens) -> u32 {
    match raw.trim().to_ascii_uppercase().as_str() {
        "SQL" => tokens.code_keyword,
        "CSV" | "XLSX" => tokens.success,
        "JSON" => tokens.data_json,
        "XML" => tokens.object_trigger,
        "MARKDOWN" | "MD" => tokens.object_matview,
        _ => tokens.primary,
    }
}

fn export_run_status_pill(
    status: Option<&str>,
    locale: Locale,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    let raw = status.map(str::trim).filter(|s| !s.is_empty());
    let Some(s) = raw else {
        return neutral_badge(DataMsg::StatusNotRun.get(locale), tokens);
    };
    match s.to_ascii_uppercase().as_str() {
        "SUCCESS" | "COMPLETED" | "OK" => {
            tinted_badge(DataMsg::StatusSuccess.get(locale), tokens.success, tokens)
        }
        "FAILED" | "ERROR" => {
            tinted_badge(DataMsg::StatusFailed.get(locale), tokens.danger, tokens)
        }
        "RUNNING" => tinted_badge(DataMsg::StatusRunning.get(locale), tokens.primary, tokens),
        _ => neutral_badge(s.to_string(), tokens),
    }
}

fn truncate_diff_value(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn trimmed_opt_schema(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn send_sql_to_workbench(
    app_state: &Entity<AppState>,
    conn_id: i64,
    schema: Option<String>,
    title: String,
    sql: String,
    cx: &mut gpui_kit::App,
) {
    app_state.update(cx, |s, cx| {
        s.close_management(cx);
        cx.emit(WorkbenchEvent::OpenSqlWithScript {
            connection_id: conn_id,
            schema,
            title,
            sql,
        });
    });
}

// ---------------------------------------------------------------------------
// 1. Schema Diff Panel (`ManagementSection::SchemaDiff`)
// ---------------------------------------------------------------------------

pub struct SchemaDiffPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    source_schema_input: Entity<InputState>,
    target_schema_input: Entity<InputState>,
    include_drops: bool,
    result: Option<SchemaDiffResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaDiffPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.source_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaDiffSrcSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.target_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaDiffDstSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        Self {
            client,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            source_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SchemaDiffSrcSchemaPlaceholder.get(locale))
            }),
            target_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SchemaDiffDstSchemaPlaceholder.get(locale))
            }),
            include_drops: false,
            result: None,
            ddl_editor: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub],
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
            cx.notify();
            return;
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let req = SchemaDiffRequest {
            source_connection_id: src,
            source_schema: opt(&self.source_schema_input),
            target_connection_id: dst,
            target_schema: opt(&self.target_schema_input),
            actor: Some("desktop".into()),
        };
        let options = SchemaDiffOptions {
            include_drops: self.include_drops,
            tables: None,
        };
        self.busy = true;
        self.error = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().compare_schema_diff(req, options).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let script = resp.migration_script.clone();
                        this.ddl_editor = if script.trim().is_empty() {
                            None
                        } else {
                            let db_type = this.target_conn_id.and_then(|id| {
                                this.app_state
                                    .read(cx)
                                    .connection_by_id(id)
                                    .map(|c| c.db_type)
                            });
                            Some(cx.new(|cx| {
                                zql_ui_shell::configure_sql_editor(
                                    EditorState::new(window, cx),
                                    db_type,
                                )
                                .line_number(true)
                                .default_value(script)
                            }))
                        };
                        this.result = Some(resp);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, connections, favorites) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "sd-src-conn",
            ConnectionSelectOptions::new_for(self.source_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let dst_picker = connection_select_trigger(
            "sd-dst-conn",
            ConnectionSelectOptions::new_for(self.target_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                entity.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let script_opt = self
            .result
            .as_ref()
            .map(|r| r.migration_script.clone())
            .filter(|s| !s.trim().is_empty());
        let dst_cid = self.target_conn_id.unwrap_or(0);

        div()
            .id("sd-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .child(
                                        Checkbox::new("sd-include-drops")
                                            .checked(self.include_drops)
                                            .label(DataMsg::SchemaDiffIncludeDrops.get(locale))
                                            .on_change(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.include_drops = *checked;
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when_some(script_opt, |d, script| {
                                                let copy_sql = script.clone();
                                                d.child(
                                                    Button::new("sd-copy-ddl")
                                                        .secondary()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label(
                                                            DataMsg::SchemaDiffBtnCopyDdl
                                                                .get(locale),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    copy_sql.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("sd-send-sql")
                                                        .secondary()
                                                        .small()
                                                        .icon(IconName::FileCode)
                                                        .label(
                                                            DataMsg::BtnSendToSqlWorkbench
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let sc = {
                                                                    let v = this
                                                                        .target_schema_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    if v.is_empty() {
                                                                        None
                                                                    } else {
                                                                        Some(v)
                                                                    }
                                                                };
                                                                let loc =
                                                                    this.app_state.read(cx).locale();
                                                                send_sql_to_workbench(
                                                                    &this.app_state,
                                                                    dst_cid,
                                                                    sc,
                                                                    DataMsg::SchemaDiffMigrationTabTitle
                                                                        .get(loc)
                                                                        .to_string(),
                                                                    script.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("sd-compare-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Play)
                                                    .label(DataMsg::SchemaDiffBtnCompare.get(locale))
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.compare(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            // Symmetric 2-column Source vs Target grid
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::LabelSourceConnRequired.get(locale),
                                        src_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetConnRequired.get(locale),
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::LabelSourceSchemaOptional.get(locale),
                                        Input::new(&self.source_schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetSchemaOptional.get(locale),
                                        Input::new(&self.target_schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .child(if let Some(res) = self.result.clone() {
                        let diff_items: Vec<_> = res
                            .items
                            .into_iter()
                            .filter(|i| i.status != "IDENTICAL")
                            .collect();
                        section_card(&tokens)
                            .child(group_header(
                                DataMsg::SchemaDiffResultHeading.get(locale),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            i18n::format_schema_diff_added(
                                                res.added_tables,
                                                locale,
                                            ),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            i18n::format_schema_diff_modified(
                                                res.modified_tables,
                                                locale,
                                            ),
                                            tokens.warning,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            i18n::format_schema_diff_removed(
                                                res.removed_tables,
                                                locale,
                                            ),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .child(neutral_badge(
                                            i18n::format_schema_diff_identical(
                                                res.identical_tables,
                                                locale,
                                            ),
                                            &tokens,
                                        ))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .when(!res.warnings.is_empty(), |d2| {
                                d2.child(
                                    callout_box(tokens.warning)
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    Icon::new(IconName::TriangleAlert)
                                                        .size(px(ICON_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.warning,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.warning,
                                                        ))
                                                        .child(
                                                            i18n::format_schema_diff_warnings_heading(
                                                                res.warnings.len(),
                                                                locale,
                                                            ),
                                                        ),
                                                ),
                                        )
                                        .children(res.warnings.iter().map(|w| {
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(format!("• {w}"))
                                        })),
                                )
                            })
                            .child(if diff_items.is_empty() {
                                PanelEmpty::render(
                                    IconName::CircleCheck,
                                    DataMsg::SchemaDiffIdenticalTitle.get(locale),
                                    Some(
                                        i18n::format_schema_diff_identical_subtitle(
                                            res.identical_tables,
                                            locale,
                                        )
                                        .into(),
                                    ),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_SM))
                                    .children(diff_items.into_iter().map(|item| {
                                        let (status_lbl, badge_fg, row_bg, rail_color) =
                                            match item.status.as_str() {
                                                "ADDED" | "ONLY_IN_SOURCE" => (
                                                    DataMsg::SchemaDiffStatusAdded.get(locale),
                                                    tokens.success,
                                                    tokens.diff_add_bg,
                                                    tokens.success,
                                                ),
                                                "REMOVED" | "ONLY_IN_TARGET" => (
                                                    DataMsg::SchemaDiffStatusRemoved.get(locale),
                                                    tokens.danger,
                                                    tokens.diff_del_bg,
                                                    tokens.danger,
                                                ),
                                                _ => (
                                                    DataMsg::SchemaDiffStatusModified.get(locale),
                                                    tokens.warning,
                                                    tokens.row_update_bg,
                                                    tokens.warning,
                                                ),
                                            };
                                        div()
                                            .relative()
                                            .overflow_hidden()
                                            .min_h(px(ROW_LIST))
                                            .px(px(SPACE_LG))
                                            .py(px(SPACE_MD))
                                            .rounded(ThemeTokens::radius_md())
                                            .bg(ThemeTokens::color(row_bg))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .gap(px(SPACE_XS))
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left_0()
                                                    .top_0()
                                                    .bottom_0()
                                                    .w(px(2.5))
                                                    .bg(ThemeTokens::color(rail_color)),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(tinted_badge(
                                                        status_lbl, badge_fg, &tokens,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .truncate()
                                                            .child(item.table_name),
                                                    ),
                                            )
                                            .children(
                                                item.column_diffs
                                                    .into_iter()
                                                    .chain(item.index_diffs)
                                                    .map(|diff| {
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .child(format!("• {diff}"))
                                                    }),
                                            )
                                    }))
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        PanelEmpty::render(
                            IconName::GitCompare,
                            DataMsg::SchemaDiffEmptyTitle.get(locale),
                            Some(DataMsg::SchemaDiffEmptySubtitle.get(locale).into()),
                            &tokens,
                        )
                        .into_any_element()
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    DataMsg::SchemaDiffDdlPreviewHeading.get(locale),
                                    None,
                                    None,
                                    &tokens,
                                ))
                                .child(
                                    div().h(px(220.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 2. Schema Snapshots & Drift Panel (`ManagementSection::SchemaSnapshots`)
// ---------------------------------------------------------------------------

pub fn infer_default_snapshot_schema(state: &AppState) -> String {
    if let Some(sc) = state
        .explorer_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sc.to_string();
    }
    if let Some(sc) = state
        .active_catalog()
        .and_then(|c| {
            c.active_schema
                .as_deref()
                .or_else(|| c.schemas.first().map(String::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sc.to_string();
    }
    if let Some(conn) = state.active_connection() {
        if let Some(sc) = conn
            .default_schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return sc.to_string();
        }
        return match conn.db_type {
            DbType::Sqlite => "main".to_string(),
            DbType::SqlServer => "dbo".to_string(),
            DbType::PostgreSql => "public".to_string(),
            DbType::ClickHouse => "default".to_string(),
            _ => String::new(),
        };
    }
    String::new()
}

pub struct SchemaSnapshotsPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    label_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    keep_input: Entity<InputState>,
    last_connection_id: Option<i64>,
    last_auto_schema: String,
    reload_revision: u64,
    snapshots: Vec<SchemaSnapshotRecord>,
    targets: Vec<SchemaSnapshotTargetRecord>,
    compare_baseline_id: Option<i64>,
    compare_target_id: Option<i64>,
    drift: Option<SchemaDriftResponse>,
    drift_target_id: Option<i64>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaSnapshotsPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_connection_id, default_sc, locale) = {
            let state = app_state.read(cx);
            (
                state.active_connection_id,
                infer_default_snapshot_schema(state),
                state.locale(),
            )
        };
        let app_state_sub = cx.observe_in(&app_state, window, |this, state, window, cx| {
            let (cid, inferred) = {
                let s = state.read(cx);
                (s.active_connection_id, infer_default_snapshot_schema(s))
            };
            let conn_changed = cid != this.last_connection_id;
            if conn_changed || (!inferred.is_empty() && inferred != this.last_auto_schema) {
                let cur = this.schema_input.read(cx).value().trim().to_string();
                if conn_changed || cur.is_empty() || cur == this.last_auto_schema {
                    let next_val = inferred.clone();
                    this.schema_input
                        .update(cx, |st, cx| st.set_value(next_val, window, cx));
                }
                this.last_connection_id = cid;
                this.last_auto_schema = inferred;
                if conn_changed {
                    this.compare_baseline_id = None;
                    this.compare_target_id = None;
                    this.drift = None;
                    this.reload(window, cx);
                    return;
                }
            }
            cx.notify();
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SnapshotsSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.label_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SnapshotsLabelPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            client,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SnapshotsSchemaPlaceholder.get(locale))
                    .default_value(default_sc.clone())
            }),
            label_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SnapshotsLabelPlaceholder.get(locale))
            }),
            cron_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("0 3 * * *")
                    .default_value("0 3 * * *")
            }),
            tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Asia/Shanghai")
                    .default_value("Asia/Shanghai")
            }),
            keep_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("30")
                    .default_value("30")
            }),
            last_connection_id,
            last_auto_schema: default_sc,
            reload_revision: 0,
            snapshots: Vec::new(),
            targets: Vec::new(),
            compare_baseline_id: None,
            compare_target_id: None,
            drift: None,
            drift_target_id: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![app_state_sub, lang_sub],
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            self.snapshots.clear();
            self.targets.clear();
            cx.notify();
            return;
        };
        self.reload_revision = self.reload_revision.wrapping_add(1);
        let rev = self.reload_revision;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let snapshots = client
                .ops()
                .list_schema_snapshots(cid, None, 100)
                .await
                .unwrap_or_default();
            let targets = client
                .ops()
                .list_snapshot_targets(cid)
                .await
                .unwrap_or_default();
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_revision != rev {
                    return;
                }
                this.snapshots = snapshots;
                this.targets = targets;
                cx.notify();
            });
        })
        .detach();
    }

    fn capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let schema = self.schema_input.read(cx).value().trim().to_string();
        let label = {
            let v = self.label_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .ops()
                .capture_schema_snapshot(cid, schema, label)
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(outcome) => {
                        let cap = outcome.result;
                        this.status_msg = Some((
                            true,
                            if cap.deduplicated {
                                i18n::format_snapshot_deduplicated(cap.snapshot.id, locale)
                            } else {
                                i18n::format_snapshot_captured(
                                    cap.snapshot.id,
                                    cap.snapshot.table_count,
                                    locale,
                                )
                            },
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (cid_opt, locale) = {
            let st = self.app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let Some(cid) = cid_opt else {
            return;
        };
        let schema = self.schema_input.read(cx).value().trim().to_string();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = {
            let v = self.tz_input.read(cx).value().trim().to_string();
            if v.is_empty() {
                "Asia/Shanghai".to_string()
            } else {
                v
            }
        };
        let keep_raw = self.keep_input.read(cx).value().trim().to_string();
        let keep = match keep_raw.parse::<i32>() {
            Ok(v) if (1..=3650).contains(&v) => v,
            _ => {
                self.status_msg = Some((false, DataMsg::SnapshotsErrKeepCount.get(locale).into()));
                cx.notify();
                return;
            }
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        let schema_msg = schema.clone();
        let cron_msg = cron.clone();
        let tz_msg = tz.clone();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .ops()
                .save_snapshot_target(SnapshotTargetSaveRequest {
                    connection_id: cid,
                    schema_name: schema,
                    cron,
                    schedule_zone: tz,
                    enabled: true,
                    keep_snapshots: keep,
                })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_snapshot_target_saved(
                                &schema_msg,
                                &cron_msg,
                                &tz_msg,
                                loc,
                            ),
                        ));
                        this.reload(window, cx);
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

    fn toggle_target_enabled(
        &mut self,
        target: SchemaSnapshotTargetRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .ops()
                .save_snapshot_target(SnapshotTargetSaveRequest {
                    connection_id: target.connection_id,
                    schema_name: target.schema_name,
                    cron: target.cron,
                    schedule_zone: target.schedule_zone,
                    enabled: !target.enabled,
                    keep_snapshots: target.keep_snapshots,
                })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(updated) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_snapshot_target_toggled(
                                updated.enabled,
                                &updated.schema_name,
                                loc,
                            ),
                        ));
                        this.reload(window, cx);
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

    fn edit_target(
        &mut self,
        target: &SchemaSnapshotTargetRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        self.schema_input.update(cx, |i, cx| {
            i.set_value(target.schema_name.clone(), window, cx);
        });
        self.cron_input
            .update(cx, |i, cx| i.set_value(target.cron.clone(), window, cx));
        self.tz_input.update(cx, |i, cx| {
            i.set_value(target.schedule_zone.clone(), window, cx);
        });
        self.keep_input.update(cx, |i, cx| {
            i.set_value(target.keep_snapshots.to_string(), window, cx);
        });
        self.status_msg = Some((
            true,
            i18n::format_snapshot_target_loaded(&target.schema_name, locale),
        ));
        cx.notify();
    }

    fn delete_target(
        &mut self,
        target_id: i64,
        schema_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: DataMsg::SnapshotsConfirmDeleteTargetTitle
                        .get(locale)
                        .into(),
                    description: DataMsg::SnapshotsConfirmDeleteTargetDesc.get(locale).into(),
                    confirm_label: DataMsg::BtnDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_snapshot_target(target_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_snapshot_target_deleted(&schema_name, loc),
                        ));
                        this.reload(window, cx);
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

    fn delete_snapshot(&mut self, sid: i64, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: DataMsg::SnapshotsConfirmDeleteSnapshotTitle
                        .get(locale)
                        .into(),
                    description: DataMsg::SnapshotsConfirmDeleteSnapshotDesc
                        .get(locale)
                        .into(),
                    confirm_label: DataMsg::BtnDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_schema_snapshot(sid).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        if this.compare_baseline_id == Some(sid) {
                            this.compare_baseline_id = None;
                        }
                        if this.compare_target_id == Some(sid) {
                            this.compare_target_id = None;
                        }
                        this.status_msg = Some((true, i18n::format_snapshot_deleted(sid, loc)));
                        this.reload(window, cx);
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

    fn compare_drift(
        &mut self,
        baseline_id: i64,
        target_id: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        self.busy = true;
        self.drift = None;
        self.drift_target_id = target_id;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .ops()
                .check_schema_drift(cid, baseline_id, target_id)
                .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(dr) => this.drift = Some(dr),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaSnapshotsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };

        let entity = cx.entity().clone();
        let a_opt = self.compare_baseline_id;
        let b_opt = self.compare_target_id;
        let ab_pair = a_opt.zip(b_opt).filter(|(a, b)| a != b);

        div()
            .id("snap-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped capture & comparison sub-category card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .min_w_0()
                                            .flex_wrap()
                                            .child(neutral_badge(
                                                i18n::format_snapshot_count_pill(
                                                    self.snapshots.len(),
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                            .child(neutral_badge(
                                                i18n::format_snapshot_target_count_pill(
                                                    self.targets.len(),
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                            .when_some(a_opt, |d, aid| {
                                                d.child(tinted_badge(
                                                    i18n::format_snapshot_baseline_a_pill(
                                                        aid, locale,
                                                    ),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                            })
                                            .when_some(b_opt, |d, bid| {
                                                d.child(tinted_badge(
                                                    i18n::format_snapshot_target_b_pill(
                                                        bid, locale,
                                                    ),
                                                    tokens.warning,
                                                    &tokens,
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when_some(ab_pair, |d, (aid, bid)| {
                                                d.child(
                                                    Button::new("snap-compare-ab")
                                                        .secondary()
                                                        .small()
                                                        .label(
                                                            DataMsg::SnapshotsBtnCompareAb
                                                                .get(locale),
                                                        )
                                                        .loading(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.compare_drift(
                                                                    aid,
                                                                    Some(bid),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("snap-refresh")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::RefreshCw)
                                                    .label(DataMsg::BtnRefresh.get(locale))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.reload(window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("snap-capture-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Save)
                                                    .label(
                                                        DataMsg::SnapshotsBtnCapture.get(locale),
                                                    )
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.capture(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::SnapshotsLabelSchemaRequired.get(locale),
                                        Input::new(&self.schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SnapshotsLabelNoteOptional.get(locale),
                                        Input::new(&self.label_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    // Scheduled baseline strategy section
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                DataMsg::SnapshotsScheduleHeading.get(locale),
                                Some(DataMsg::SnapshotsScheduleSubtitle.get(locale).into()),
                                Some(
                                    Button::new("snap-save-target")
                                        .secondary()
                                        .small()
                                        .icon(IconName::Clock)
                                        .label(DataMsg::SnapshotsBtnSaveTarget.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_target(window, cx);
                                        }))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::SnapshotsLabelCron.get(locale),
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTimezone.get(locale),
                                        Input::new(&self.tz_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(
                                        div().w(px(140.0)).flex_shrink_0().child(labeled_field(
                                            DataMsg::SnapshotsLabelKeepCount.get(locale),
                                            Input::new(&self.keep_input).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                    ),
                            )
                            .when(!self.targets.is_empty(), |d| {
                                d.child(div().flex().flex_col().children(
                                    self.targets.iter().map(|t| {
                                        let tid = t.id;
                                        let t_edit = t.clone();
                                        let t_toggle = t.clone();
                                        let enabled = t.enabled;
                                        let ent_menu = entity.clone();
                                        list_row(("snap-tgt-row", tid as usize), false, &tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(if enabled {
                                                        tinted_badge(
                                                            DataMsg::StatusEnabled.get(locale),
                                                            tokens.success,
                                                            &tokens,
                                                        )
                                                    } else {
                                                        neutral_badge(
                                                            DataMsg::StatusDisabled.get(locale),
                                                            &tokens,
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(t.schema_name.clone()),
                                                    )
                                                    .child(mono_code_badge(
                                                        format!(
                                                            "{} ({})",
                                                            t.cron, t.schedule_zone
                                                        ),
                                                        &tokens,
                                                    ))
                                                    .child(neutral_badge(
                                                        i18n::format_snapshot_keep_pill(
                                                            t.keep_snapshots,
                                                            locale,
                                                        ),
                                                        &tokens,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("snap-tedit", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label(DataMsg::BtnEdit.get(locale))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.edit_target(
                                                                        &t_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("snap-tmore", tid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip(
                                                            DataMsg::SnapshotsTooltipTargetMore
                                                                .get(locale),
                                                        )
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let t1 = t_toggle.clone();
                                                                    let schema_del = t_toggle.schema_name.clone();
                                                                    menu.min_w(px(196.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    DataMsg::SnapshotsMenuDisableTarget
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuEnableTarget
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let t_toggle = t1.clone();
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.toggle_target_enabled(t_toggle, window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                DataMsg::SnapshotsMenuDeleteTarget
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let schema_del = schema_del.clone();
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.delete_target(tid, schema_del, window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }),
                                ))
                            }),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .when_some(self.drift.clone(), |d, dr| {
                        let cmp_title = match self.drift_target_id {
                            Some(tid) => i18n::format_snapshot_pair_diff_title(
                                dr.baseline_id,
                                tid,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables,
                                locale,
                            ),
                            None => i18n::format_snapshot_live_drift_title(
                                dr.baseline_id,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables,
                                locale,
                            ),
                        };
                        let changed_tables: Vec<_> = dr
                            .diff
                            .items
                            .iter()
                            .filter(|t| t.status != "IDENTICAL")
                            .cloned()
                            .collect();
                        d.child(
                            callout_box(tokens.primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(cmp_title),
                                        )
                                        .child(
                                            Button::new("snap-close-drift")
                                                .ghost()
                                                .small()
                                                .label(DataMsg::BtnCollapse.get(locale))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.drift = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .children(changed_tables.into_iter().take(20).map(|t| {
                                    let (status_lbl, c, row_bg) = match t.status.as_str() {
                                        "ADDED" => (
                                            DataMsg::DriftStatusAdded.get(locale).to_string(),
                                            tokens.success,
                                            tokens.diff_add_bg,
                                        ),
                                        "REMOVED" => (
                                            DataMsg::DriftStatusRemoved.get(locale).to_string(),
                                            tokens.danger,
                                            tokens.diff_del_bg,
                                        ),
                                        "MODIFIED" => (
                                            DataMsg::DriftStatusModified.get(locale).to_string(),
                                            tokens.warning,
                                            tokens.row_update_bg,
                                        ),
                                        _ => (t.status, tokens.warning, tokens.row_update_bg),
                                    };
                                    div()
                                        .px(px(SPACE_MD))
                                        .py(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color(row_bg))
                                        .border_l_2()
                                        .border_color(ThemeTokens::color(c))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .text_size(px(FONT_SM))
                                        .child(tinted_badge(status_lbl, c, &tokens))
                                        .child(
                                            div()
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(t.table_name),
                                        )
                                }))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(dr.audit_notice),
                                )
                                .children(dr.audit_events.into_iter().take(5).map(|ev| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "[{}] {} — {}",
                                            ev.created_at, ev.action, ev.actor
                                        ))
                                })),
                        )
                    })
                    // Snapshot timeline list (hairline list_row, restrained destructive delete in `...` menu)
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                i18n::format_snapshot_timeline_heading(
                                    self.snapshots.len(),
                                    locale,
                                ),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.snapshots.is_empty() {
                                PanelEmpty::render(
                                    IconName::Clock,
                                    DataMsg::SnapshotsEmptyTitle.get(locale),
                                    Some(DataMsg::SnapshotsEmptySubtitle.get(locale).into()),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(self.snapshots.iter().map(|s| {
                                        let sid = s.id;
                                        let is_a = self.compare_baseline_id == Some(sid);
                                        let is_b = self.compare_target_id == Some(sid);
                                        let ent_menu = entity.clone();
                                        list_row(("snap-row", sid as usize), is_a || is_b, &tokens)
                                            .min_h(px(ROW_LIST_TWO_LINE))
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
                                                            .flex_wrap()
                                                            .child(tinted_badge(
                                                                format!("#{sid}"),
                                                                tokens.primary,
                                                                &tokens,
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
                                                                    .child(s.schema_name.clone()),
                                                            )
                                                            .child(neutral_badge(
                                                                i18n::format_table_count_pill(
                                                                    s.table_count,
                                                                    locale,
                                                                ),
                                                                &tokens,
                                                            ))
                                                            .when_some(
                                                                s.label.clone().filter(|l| !l.is_empty()),
                                                                |d, lbl| {
                                                                    d.child(tinted_badge(
                                                                        lbl,
                                                                        tokens.success,
                                                                        &tokens,
                                                                    ))
                                                                },
                                                            )
                                                            .when(is_a, |d| {
                                                                d.child(tinted_badge(
                                                                    DataMsg::SnapshotsBadgeBaselineA
                                                                        .get(locale),
                                                                    tokens.primary,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .when(is_b, |d| {
                                                                d.child(tinted_badge(
                                                                    DataMsg::SnapshotsBadgeTargetB
                                                                        .get(locale),
                                                                    tokens.warning,
                                                                    &tokens,
                                                                ))
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .truncate()
                                                            .child(i18n::format_snapshot_meta_line(
                                                                &s.captured_at,
                                                                &s.last_seen_at,
                                                                &s.checksum_sha256[..s
                                                                    .checksum_sha256
                                                                    .len()
                                                                    .min(12)],
                                                                locale,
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
                                                        Button::new(("snap-drift", sid as usize))
                                                            .secondary()
                                                            .small()
                                                            .label(
                                                                DataMsg::SnapshotsBtnDriftLive
                                                                    .get(locale),
                                                            )
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.compare_drift(
                                                                        sid, None, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("snap-more", sid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip(
                                                            DataMsg::SnapshotsTooltipMore
                                                                .get(locale),
                                                        )
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let e3 = ent_menu.clone();
                                                                    menu.min_w(px(200.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if is_a {
                                                                                    DataMsg::SnapshotsMenuClearA
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuSetA
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .checked(is_a)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.compare_baseline_id = if is_a { None } else { Some(sid) };
                                                                                            cx.notify();
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if is_b {
                                                                                    DataMsg::SnapshotsMenuClearB
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuSetB
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .checked(is_b)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.compare_target_id = if is_b { None } else { Some(sid) };
                                                                                            cx.notify();
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                DataMsg::SnapshotsMenuDeleteSnapshot
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    e3.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.delete_snapshot(sid, window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// 3. Data Diff Panel (`ManagementSection::DataDiff`)
// ---------------------------------------------------------------------------

pub struct DataDiffPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    include_delete: bool,
    kind_filter: Option<&'static str>,
    filtered_indices: Vec<usize>,
    changes_scroll_handle: UniformListScrollHandle,
    sync_script_expanded: bool,
    result: Option<DataDiffResponse>,
    sync_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DataDiffPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.src_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.src_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        Self {
            client,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            src_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffSchemaPlaceholder.get(locale))
            }),
            src_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffTablePlaceholder.get(locale))
            }),
            dst_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffSchemaPlaceholder.get(locale))
            }),
            dst_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffTablePlaceholder.get(locale))
            }),
            include_delete: false,
            kind_filter: None,
            filtered_indices: Vec::new(),
            changes_scroll_handle: UniformListScrollHandle::new(),
            sync_script_expanded: true,
            result: None,
            sync_editor: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub],
        }
    }

    fn rebuild_filtered_indices(&mut self) {
        self.filtered_indices.clear();
        if let Some(res) = &self.result {
            self.filtered_indices.extend(
                res.changes
                    .iter()
                    .enumerate()
                    .filter(|(_, ch)| {
                        self.kind_filter
                            .is_none_or(|f| ch.kind.eq_ignore_ascii_case(f))
                    })
                    .map(|(ix, _)| ix),
            );
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
            cx.notify();
            return;
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let st = self.src_table.read(cx).value().trim().to_string();
        let dt = self.dst_table.read(cx).value().trim().to_string();
        if st.is_empty() || dt.is_empty() {
            self.error = Some(DataMsg::ErrDataDiffTablesRequired.get(locale).into());
            cx.notify();
            return;
        }
        let req = DataDiffRequest {
            source_connection_id: src,
            source_schema: opt(&self.src_schema),
            source_table: st,
            target_connection_id: dst,
            target_schema: opt(&self.dst_schema),
            target_table: dt,
            include_delete: self.include_delete,
            max_rows: Some(50_000),
            actor: Some("desktop".into()),
        };
        self.busy = true;
        self.error = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().compare_data_diff(req).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let sql = resp.sync_script.clone();
                        this.sync_editor = if sql.trim().is_empty() {
                            None
                        } else {
                            let db_type = this.target_conn_id.and_then(|id| {
                                this.app_state
                                    .read(cx)
                                    .connection_by_id(id)
                                    .map(|c| c.db_type)
                            });
                            Some(cx.new(|cx| {
                                zql_ui_shell::configure_sql_editor(
                                    EditorState::new(window, cx),
                                    db_type,
                                )
                                .line_number(true)
                                .default_value(sql)
                            }))
                        };
                        this.result = Some(resp);
                        this.rebuild_filtered_indices();
                        this.changes_scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, connections, favorites) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "dd-src-conn",
            ConnectionSelectOptions::new_for(self.source_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let ent_dst = entity.clone();
        let dst_picker = connection_select_trigger(
            "dd-dst-conn",
            ConnectionSelectOptions::new_for(self.target_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_dst.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let sync_script_opt = self
            .result
            .as_ref()
            .map(|r| r.sync_script.clone())
            .filter(|s| !s.trim().is_empty());
        let dst_cid = self.target_conn_id.unwrap_or(0);

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            // Grouped Source vs Target data diff configuration card
            .child(
                settings_card(&tokens)
                    .flex_shrink_0()
                    .child(
                        panel_toolbar()
                            .child(
                                Checkbox::new("dd-inc-del")
                                    .checked(self.include_delete)
                                    .label(DataMsg::DataDiffIncludeDelete.get(locale))
                                    .on_change(cx.listener(
                                        |this, checked: &bool, _, cx| {
                                            this.include_delete = *checked;
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_shrink_0()
                                    .when_some(sync_script_opt, |d, script| {
                                        d.child(
                                            Button::new("dd-send-sql")
                                                .secondary()
                                                .small()
                                                .icon(IconName::FileCode)
                                                .label(
                                                    DataMsg::BtnSendToSqlWorkbench.get(locale),
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        let loc = this.app_state.read(cx).locale();
                                                        let dst_sc = trimmed_opt_schema(
                                                            &this.dst_schema.read(cx).value(),
                                                        );
                                                        send_sql_to_workbench(
                                                            &this.app_state,
                                                            dst_cid,
                                                            dst_sc,
                                                            DataMsg::DataDiffSyncTabTitle
                                                                .get(loc)
                                                                .to_string(),
                                                            script.clone(),
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    })
                                    .child(
                                        Button::new("dd-go")
                                            .primary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label(DataMsg::DataDiffBtnCompare.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(
                                                |this, _, window, cx| {
                                                    this.compare(window, cx);
                                                },
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        form_row()
                            .child(labeled_field(
                                DataMsg::LabelSourceConnRequired.get(locale),
                                src_picker,
                                None,
                                &tokens,
                            ))
                            .child(labeled_field(
                                DataMsg::LabelTargetConnRequired.get(locale),
                                dst_picker,
                                None,
                                &tokens,
                            )),
                    )
                    .child(
                        form_row()
                            .child(
                                form_cell().child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div().w(px(196.0)).flex_shrink_0().child(
                                                labeled_field(
                                                    DataMsg::DataDiffSourceSchemaLabel.get(locale),
                                                    Input::new(&self.src_schema)
                                                        .into_any_element(),
                                                    None,
                                                    &tokens,
                                                ),
                                            ),
                                        )
                                        .child(labeled_field(
                                            DataMsg::LabelSourceTableRequired.get(locale),
                                            Input::new(&self.src_table).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            )
                            .child(
                                form_cell().child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div().w(px(196.0)).flex_shrink_0().child(
                                                labeled_field(
                                                    DataMsg::DataDiffTargetSchemaLabel.get(locale),
                                                    Input::new(&self.dst_schema)
                                                        .into_any_element(),
                                                    None,
                                                    &tokens,
                                                ),
                                            ),
                                        )
                                        .child(labeled_field(
                                            DataMsg::LabelTargetTableRequired.get(locale),
                                            Input::new(&self.dst_table).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().flex_shrink_0().child(inline_feedback_banner(false, e, &tokens)))
            })
            .child(if let Some(res) = &self.result {
                let total_filtered = self.filtered_indices.len();
                let filter_options = [
                    (
                        "dd-flt-all",
                        None,
                        i18n::format_filter_all(res.changes.len(), locale),
                        DropdownTone::Normal,
                    ),
                    (
                        "dd-flt-src",
                        Some("SOURCE_ONLY"),
                        i18n::format_data_diff_source_only_tab(res.source_only_count, locale),
                        DropdownTone::SemanticDot(tokens.success),
                    ),
                    (
                        "dd-flt-mod",
                        Some("MODIFIED"),
                        i18n::format_data_diff_modified_tab(res.modified_count, locale),
                        DropdownTone::SemanticDot(tokens.warning),
                    ),
                    (
                        "dd-flt-dst",
                        Some("TARGET_ONLY"),
                        i18n::format_data_diff_target_only_tab(res.target_only_count, locale),
                        DropdownTone::SemanticDot(tokens.danger),
                    ),
                ]
                .into_iter()
                .map(|(opt_id, f_val, lbl, tone)| {
                    let ent = entity.clone();
                    DropdownOption::new(opt_id, lbl)
                        .selected(self.kind_filter == f_val)
                        .tone(tone)
                        .on_select(move |_, cx| {
                            ent.update(cx, |this, cx| {
                                this.kind_filter = f_val;
                                this.rebuild_filtered_indices();
                                this.changes_scroll_handle
                                    .scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            });
                        })
                });
                let filter_dropdown = DropdownSelect::new("dd-flt-select")
                    .sm()
                    .locale(locale)
                    .menu_min_width(184.0)
                    .items(filter_options);

                let diff_summary_badges = div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_wrap()
                    .child(tinted_badge(
                        i18n::format_data_diff_source_only_tab(res.source_only_count, locale),
                        tokens.success,
                        &tokens,
                    ))
                    .child(tinted_badge(
                        i18n::format_data_diff_modified_tab(res.modified_count, locale),
                        tokens.warning,
                        &tokens,
                    ))
                    .child(tinted_badge(
                        i18n::format_data_diff_target_only_tab(res.target_only_count, locale),
                        tokens.danger,
                        &tokens,
                    ));

                let key_cols_label =
                    i18n::format_data_diff_pk_header(&res.key_columns.join(", "), locale);
                let truncated = res.truncated;
                let total_changes = res.changes.len();
                let warnings = res.warnings.clone();
                let skipped_columns = res.skipped_columns.clone();
                let identical_count = res.identical_count;

                section_card(&tokens)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .flex_wrap()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(filter_dropdown)
                                    .child(diff_summary_badges),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(neutral_badge(
                                        i18n::format_data_diff_view_count_pill(
                                            total_filtered,
                                            locale,
                                        ),
                                        &tokens,
                                    ))
                                    .child(neutral_badge(
                                        i18n::format_data_diff_identical_pill(
                                            identical_count,
                                            locale,
                                        ),
                                        &tokens,
                                    )),
                            ),
                    )
                    .when(truncated, |d2| {
                        d2.child(div().flex_shrink_0().child(callout_row(
                            IconName::TriangleAlert,
                            tokens.warning,
                            i18n::format_data_diff_truncated_notice(total_changes, locale),
                        )))
                    })
                    .when(!warnings.is_empty(), |d2| {
                        d2.child(
                            callout_box(tokens.warning)
                                .flex_shrink_0()
                                .gap(px(SPACE_XS))
                                .children(warnings.iter().map(|w| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(format!("• {w}"))
                                })),
                        )
                    })
                    .when(!skipped_columns.is_empty(), |d2| {
                        d2.child(div().flex_shrink_0().child(callout_row(
                            IconName::Info,
                            tokens.warning,
                            i18n::format_data_diff_skipped_lob(
                                &skipped_columns.join(", "),
                                locale,
                            ),
                        )))
                    })
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                table_head_strip(&tokens)
                                    .flex_shrink_0()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        div()
                                            .w(px(108.0))
                                            .flex_shrink_0()
                                            .child(DataMsg::DataDiffColDiffType.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .w(px(180.0))
                                            .flex_shrink_0()
                                            .truncate()
                                            .child(key_cols_label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(DataMsg::DataDiffColValuesCompare.get(locale)),
                                    ),
                            )
                            .child(if total_filtered == 0 {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(PanelEmpty::render(
                                        IconName::CircleCheck,
                                        DataMsg::DataDiffFilteredEmptyTitle.get(locale),
                                        Some(
                                            DataMsg::DataDiffFilteredEmptySubtitle
                                                .get(locale)
                                                .into(),
                                        ),
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                let row_tokens = tokens.clone();
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(
                                        uniform_list(
                                            "dd-changes-list",
                                            total_filtered,
                                            cx.processor(move |this, range: std::ops::Range<usize>, _window, _cx| {
                                                let Some(res) = &this.result else {
                                                    return Vec::new();
                                                };
                                                let mut items = Vec::with_capacity(range.len());
                                                for row_ix in range {
                                                    let Some(&change_ix) =
                                                        this.filtered_indices.get(row_ix)
                                                    else {
                                                        continue;
                                                    };
                                                    let Some(ch) = res.changes.get(change_ix) else {
                                                        continue;
                                                    };
                                                    let (badge_txt, badge_color, row_bg) =
                                                        match ch.kind.as_str() {
                                                            "SOURCE_ONLY" => (
                                                                DataMsg::DataDiffKindSourceOnly
                                                                    .get(locale),
                                                                row_tokens.success,
                                                                row_tokens.diff_add_bg,
                                                            ),
                                                            "TARGET_ONLY" => (
                                                                DataMsg::DataDiffKindTargetOnly
                                                                    .get(locale),
                                                                row_tokens.danger,
                                                                row_tokens.diff_del_bg,
                                                            ),
                                                            _ => (
                                                                DataMsg::DataDiffKindModified
                                                                    .get(locale),
                                                                row_tokens.warning,
                                                                row_tokens.row_update_bg,
                                                            ),
                                                        };
                                                    let pk_text = ch
                                                        .key
                                                        .iter()
                                                        .map(|(k, v)| format!("{k}={v}"))
                                                        .collect::<Vec<_>>()
                                                        .join(", ");
                                                    let changed_set: HashSet<String> = ch
                                                        .changed_columns
                                                        .iter()
                                                        .map(|c| c.to_ascii_lowercase())
                                                        .collect();
                                                    let all_cols: &[String] =
                                                        if ch.kind == "MODIFIED"
                                                            && !ch.changed_columns.is_empty()
                                                        {
                                                            &ch.changed_columns
                                                        } else {
                                                            &res.compared_columns
                                                        };
                                                    let max_inline_cols = 5;
                                                    let extra_cols = all_cols
                                                        .len()
                                                        .saturating_sub(max_inline_cols);

                                                    items.push(
                                                        div()
                                                            .id(("dd-chg-row", row_ix))
                                                            .relative()
                                                            .w_full()
                                                            .h(px(ROW_LIST + SPACE_XS))
                                                            .overflow_hidden()
                                                            .px(px(SPACE_LG))
                                                            .bg(ThemeTokens::color(row_bg))
                                                            .border_b_1()
                                                            .border_color(ThemeTokens::color(
                                                                row_tokens.border_subtle,
                                                            ))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_LG))
                                                            .child(
                                                                div()
                                                                    .absolute()
                                                                    .left_0()
                                                                    .top_0()
                                                                    .bottom_0()
                                                                    .w(px(2.5))
                                                                    .bg(ThemeTokens::color(
                                                                        badge_color,
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(108.0))
                                                                    .flex_shrink_0()
                                                                    .child(tinted_badge(
                                                                        badge_txt,
                                                                        badge_color,
                                                                        &row_tokens,
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(180.0))
                                                                    .flex_shrink_0()
                                                                    .text_size(px(FONT_SM))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        row_tokens.text,
                                                                    ))
                                                                    .truncate()
                                                                    .child(pk_text),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(SPACE_SM))
                                                                    .children(
                                                                        all_cols
                                                                            .iter()
                                                                            .take(max_inline_cols)
                                                                            .map(|col| {
                                                                                let is_changed =
                                                                                    changed_set
                                                                                        .contains(
                                                                                            &col.to_ascii_lowercase(),
                                                                                        );
                                                                                let src_v = ch
                                                                                    .source_values
                                                                                    .as_ref()
                                                                                    .and_then(|m| {
                                                                                        m.get(col)
                                                                                    })
                                                                                    .map(|v| {
                                                                                        truncate_diff_value(
                                                                                            &v.to_string(),
                                                                                            28,
                                                                                        )
                                                                                    });
                                                                                let dst_v = ch
                                                                                    .target_values
                                                                                    .as_ref()
                                                                                    .and_then(|m| {
                                                                                        m.get(col)
                                                                                    })
                                                                                    .map(|v| {
                                                                                        truncate_diff_value(
                                                                                            &v.to_string(),
                                                                                            28,
                                                                                        )
                                                                                    });
                                                                                let chip_base = div()
                                                                                    .flex_shrink_0()
                                                                                    .px(px(SPACE_SM))
                                                                                    .py(px(SPACE_2XS))
                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                    .bg(control_well_bg(&row_tokens))
                                                                                    .border_1()
                                                                                    .border_color(ThemeTokens::color(
                                                                                        if is_changed {
                                                                                            row_tokens.border
                                                                                        } else {
                                                                                            row_tokens.border_subtle
                                                                                        },
                                                                                    ))
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap(px(SPACE_XS))
                                                                                    .whitespace_nowrap()
                                                                                    .text_size(px(FONT_SM));

                                                                                match (src_v, dst_v) {
                                                                                    (Some(s), Some(t)) if is_changed => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_del_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.danger))
                                                                                                    .child(s),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_muted))
                                                                                                    .child("→"),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_add_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.success))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (Some(s), None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_add_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.success))
                                                                                                    .child(s),
                                                                                            )
                                                                                    }
                                                                                    (None, Some(t)) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_del_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.danger))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (None, None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(null_pill(false, &row_tokens))
                                                                                    }
                                                                                    (Some(s), Some(_)) => {
                                                                                        chip_base
                                                                                            .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                            .child(format!("{col}: {s}"))
                                                                                    }
                                                                                }
                                                                            }),
                                                                    )
                                                                    .when(extra_cols > 0, |d2| {
                                                                        d2.child(neutral_badge(
                                                                            i18n::format_data_diff_extra_cols_pill(
                                                                                extra_cols,
                                                                                locale,
                                                                            ),
                                                                            &row_tokens,
                                                                        ))
                                                                    }),
                                                            )
                                                            .into_any_element(),
                                                    );
                                                }
                                                items
                                            }),
                                        )
                                        .size_full()
                                        .track_scroll(&self.changes_scroll_handle),
                                    )
                                    .vertical_scrollbar(&self.changes_scroll_handle)
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(PanelEmpty::render(
                        IconName::Table2,
                        DataMsg::DataDiffEmptyTitle.get(locale),
                        Some(DataMsg::DataDiffEmptySubtitle.get(locale).into()),
                        &tokens,
                    ))
                    .into_any_element()
            })
            .when_some(self.sync_editor.clone(), |d, ed| {
                let expanded = self.sync_script_expanded;
                d.child(
                    section_card(&tokens)
                        .flex_shrink_0()
                        .child(group_header(
                            DataMsg::DataDiffSyncPreviewHeading.get(locale),
                            None,
                            Some(
                                Button::new("dd-toggle-sync-script")
                                    .ghost()
                                    .small()
                                    .label(if expanded {
                                        DataMsg::DataDiffBtnCollapseScript.get(locale)
                                    } else {
                                        DataMsg::DataDiffBtnExpandScript.get(locale)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_script_expanded = !this.sync_script_expanded;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            ),
                            &tokens,
                        ))
                        .when(expanded, |card| {
                            card.child(
                                div().h(px(164.0)).child(
                                    Editor::new(&ed).h_full().bordered(true).readonly(true),
                                ),
                            )
                        }),
                )
            })
    }
}

// ---------------------------------------------------------------------------
// 4. Schema Export Panel (`ManagementSection::SchemaExport`)
// ---------------------------------------------------------------------------

const STANDARD_EXPORT_OBJECT_TYPES: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "FUNCTION",
    "PROCEDURE",
    "TRIGGER",
    "SEQUENCE",
];

pub struct SchemaExportPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    search_input: Entity<InputState>,
    type_filter: Option<String>,
    type_filter_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    candidates: Vec<(String, String)>, // (name, object_type)
    filtered_indices: Vec<usize>,
    candidates_scroll_handle: UniformListScrollHandle,
    candidates_revision: u64,
    search_backend_active: bool,
    search_truncated: bool,
    search_total_matched: usize,
    selected: HashSet<String>,
    result: Option<SchemaExportResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaExportPanelView {
    fn type_filter_items(
        candidates: &[(String, String)],
        locale: Locale,
    ) -> Vec<PlainSelectItem<Option<String>>> {
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for (_, ty) in candidates {
            *counts.entry(ty.to_ascii_uppercase()).or_insert(0) += 1;
        }
        let mut items = Vec::with_capacity(STANDARD_EXPORT_OBJECT_TYPES.len() + counts.len() + 1);
        items.push(PlainSelectItem::new(
            None,
            i18n::format_all_types_count(candidates.len(), locale),
        ));
        for &std_ty in STANDARD_EXPORT_OBJECT_TYPES {
            let cnt = counts.remove(std_ty).unwrap_or(0);
            items.push(PlainSelectItem::new(
                Some(std_ty.to_string()),
                format!("{std_ty} ({cnt})"),
            ));
        }
        for (extra_ty, cnt) in counts {
            items.push(PlainSelectItem::new(
                Some(extra_ty.clone()),
                format!("{extra_ty} ({cnt})"),
            ));
        }
        items
    }

    fn sync_type_filter_select_for(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = Self::type_filter_items(&self.candidates, locale);
        let cur = self.type_filter.clone();
        self.type_filter_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&cur, window, cx);
        });
    }

    fn sync_type_filter_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.sync_type_filter_select_for(locale, window, cx);
    }

    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (default_sc, locale) = {
            let st = app_state.read(cx);
            (st.explorer_schema.clone().unwrap_or_default(), st.locale())
        };
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DataMsg::SchemaExportFilterPlaceholder.get(locale))
                .clean_on_escape()
        });
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    if this.search_backend_active
                        && this.search_input.read(cx).value().trim().is_empty()
                    {
                        this.load_candidates(window, cx);
                    } else {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.search_candidates_backend(window, cx);
                }
                _ => {}
            },
        );
        let type_filter_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Self::type_filter_items(&[], locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let type_filter_sub = cx.subscribe_in(
            &type_filter_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(val)) = ev {
                    this.type_filter = val.clone();
                    cx.notify();
                }
            },
        );
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.search_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaExportFilterPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.sync_type_filter_select_for(loc, window, cx);
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            client,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderDefaultSchema.get(locale))
                    .default_value(default_sc)
            }),
            search_input,
            type_filter: None,
            type_filter_select,
            candidates: Vec::new(),
            filtered_indices: Vec::new(),
            candidates_scroll_handle: UniformListScrollHandle::new(),
            candidates_revision: 0,
            search_backend_active: false,
            search_truncated: false,
            search_total_matched: 0,
            selected: HashSet::new(),
            result: None,
            ddl_editor: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![search_sub, type_filter_sub, app_state_sub, lang_sub],
        };
        view.load_candidates(window, cx);
        view
    }

    fn load_candidates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = trimmed_opt_schema(&self.schema_input.read(cx).value());
        self.candidates_revision = self.candidates_revision.wrapping_add(1);
        let rev = self.candidates_revision;
        self.search_backend_active = false;
        self.search_truncated = false;
        self.search_total_matched = 0;

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .objects_page(
                    cid,
                    ObjectPageQuery {
                        schema_name: sc,
                        object_type: None,
                        keyword: None,
                        page: 0,
                        page_size: 5000,
                    },
                )
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.candidates_revision != rev {
                    return;
                }
                match res {
                    Ok(page) => {
                        this.candidates = page
                            .items
                            .into_iter()
                            .map(|o| (o.name, o.object_type.to_ascii_uppercase()))
                            .collect();
                        this.sync_type_filter_select(window, cx);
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

    fn search_candidates_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kw = self.search_input.read(cx).value().trim().to_string();
        if kw.is_empty() {
            self.load_candidates(window, cx);
            return;
        }
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = trimmed_opt_schema(&self.schema_input.read(cx).value());
        self.candidates_revision = self.candidates_revision.wrapping_add(1);
        let rev = self.candidates_revision;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .search_objects(
                    cid,
                    ObjectSearchQuery {
                        schema_name: sc,
                        keyword: kw,
                        limit: 200,
                    },
                )
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.candidates_revision != rev {
                    return;
                }
                match res {
                    Ok(found) => {
                        this.search_backend_active = true;
                        this.search_truncated = found.truncated;
                        this.search_total_matched = found.total_matched;
                        this.candidates = found
                            .items
                            .into_iter()
                            .map(|h| (h.name, h.kind.to_ascii_uppercase()))
                            .collect();
                        this.sync_type_filter_select(window, cx);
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

    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = trimmed_opt_schema(&self.schema_input.read(cx).value());
        let sel: Option<Vec<String>> = if self.selected.is_empty() {
            None
        } else {
            Some(self.selected.iter().cloned().collect())
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.metadata().export_schema_ddl(cid, sc, sel).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        let script = resp.script.clone();
                        this.status_msg = Some((
                            true,
                            i18n::format_schema_export_done(
                                resp.items.len(),
                                resp.cycles.len(),
                                locale,
                            ),
                        ));
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(cid)
                            .map(|c| c.db_type);
                        this.ddl_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
                            .line_number(true)
                            .default_value(script)
                        }));
                        this.result = Some(resp);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaExportPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, cid) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
                st.active_connection_id.unwrap_or(0),
            )
        };
        let export_script_opt = self.result.as_ref().map(|r| r.script.clone());

        let kw = self
            .search_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();

        self.filtered_indices.clear();
        for (ix, (name, ty)) in self.candidates.iter().enumerate() {
            let kw_ok = kw.is_empty() || name.to_ascii_lowercase().contains(&kw);
            let ty_ok = self
                .type_filter
                .as_ref()
                .is_none_or(|f| ty.eq_ignore_ascii_case(f));
            if kw_ok && ty_ok {
                self.filtered_indices.push(ix);
            }
        }
        let filtered_count = self.filtered_indices.len();
        let sel_count = self.selected.len();

        div()
            .id("se-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Row 1: grouped CONTROL_SM panel_toolbar card
                    .child(
                        settings_card(&tokens).py(px(SPACE_MD)).child(
                            panel_toolbar()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .flex_wrap()
                                        .child(inline_field(
                                            DataMsg::LabelSchema.get(locale),
                                            div()
                                                .w(px(148.0))
                                                .child(Input::new(&self.schema_input).small())
                                                .into_any_element(),
                                            &tokens,
                                        ))
                                    .child(
                                        Button::new("se-load-cands")
                                            .secondary()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(
                                                DataMsg::SchemaExportBtnRefreshObjects.get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.load_candidates(window, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .w(px(176.0))
                                            .child(
                                                Input::new(&self.search_input)
                                                    .small()
                                                    .cleanable(true),
                                            ),
                                    )
                                    .child(
                                        Button::new("se-backend-search")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Search)
                                            .label(
                                                DataMsg::SchemaExportBtnBackendSearch.get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.search_candidates_backend(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_shrink_0()
                                    .when_some(export_script_opt, |d, script| {
                                        let script_save = script.clone();
                                        d.child(
                                            Button::new("se-save-file")
                                                .secondary()
                                                .small()
                                                .icon(IconName::Download)
                                                .label(
                                                    DataMsg::SchemaExportBtnSaveSql.get(locale),
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let data = script_save.clone();
                                                        let sc_name = this
                                                            .schema_input
                                                            .read(cx)
                                                            .value()
                                                            .trim()
                                                            .to_string();
                                                        let suggested = if sc_name.is_empty() {
                                                            "schema-export.sql".to_string()
                                                        } else {
                                                            format!("{sc_name}-schema.sql")
                                                        };
                                                        let platform = this
                                                            .app_state
                                                            .read(cx)
                                                            .platform()
                                                            .clone();
                                                        let weak = cx.entity().downgrade();
                                                        cx.spawn_in(window, async move |_, cx| {
                                                            let res = platform
                                                                .save_bytes(
                                                                    &suggested,
                                                                    "application/sql",
                                                                    data.into_bytes(),
                                                                )
                                                                .await;
                                                            update_weak(
                                                                &weak,
                                                                cx,
                                                                |this, _, cx| {
                                                                    let loc = this
                                                                        .app_state
                                                                        .read(cx)
                                                                        .locale();
                                                                    match res {
                                                                        Ok(SaveOutcome::SavedToPath(p)) => {
                                                                            let ps = p.display().to_string();
                                                                            let msg = i18n::format_saved_to_path(&ps, loc);
                                                                            this.status_msg = Some((true, msg.clone()));
                                                                            this.app_state.update(cx, |s, cx| {
                                                                                s.remember_export_dir(&p, cx);
                                                                                s.push_notification(
                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                    DataMsg::SchemaExportNotifTitle.get(loc),
                                                                                    msg,
                                                                                    Some(ps),
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        }
                                                                        Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                                                                            let msg = i18n::format_saved_to_path(&file_name, loc);
                                                                            this.status_msg = Some((true, msg.clone()));
                                                                            this.app_state.update(cx, |s, cx| {
                                                                                s.push_notification(
                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                    DataMsg::SchemaExportNotifTitle.get(loc),
                                                                                    msg,
                                                                                    None,
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        }
                                                                        Ok(SaveOutcome::Cancelled) => {}
                                                                        Err(e) => {
                                                                            this.status_msg = Some((
                                                                                false,
                                                                                e.message,
                                                                            ))
                                                                        }
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            );
                                                        })
                                                        .detach();
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new("se-open-sql")
                                                .secondary()
                                                .small()
                                                .icon(IconName::FileCode)
                                                .label(
                                                    DataMsg::SchemaExportBtnOpenSql.get(locale),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let loc = this.app_state.read(cx).locale();
                                                    let sc = trimmed_opt_schema(
                                                        &this.schema_input.read(cx).value(),
                                                    );
                                                    send_sql_to_workbench(
                                                        &this.app_state,
                                                        cid,
                                                        sc,
                                                        DataMsg::SchemaExportTabTitle
                                                            .get(loc)
                                                            .to_string(),
                                                        script.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("se-export-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Download)
                                            .label(DataMsg::SchemaExportBtnGenerate.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_export(window, cx);
                                            })),
                                    ),
                            ),
                        ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .when(self.search_truncated, |d| {
                        d.child(callout_row(
                            IconName::TriangleAlert,
                            tokens.warning,
                            i18n::format_schema_export_search_truncated(
                                self.candidates.len(),
                                self.search_total_matched,
                                locale,
                            ),
                        ))
                    })
                    // Candidate list section (hairline rows, NO nested subtle_card!)
                    .child(if self.candidates.is_empty() {
                        PanelEmpty::render(
                            IconName::Database,
                            DataMsg::SchemaExportEmptyTitle.get(locale),
                            Some(DataMsg::SchemaExportEmptySubtitle.get(locale).into()),
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        let type_selector: AnyElement = div()
                            .w(px(212.0))
                            .child(
                                styled_form_select(&self.type_filter_select, &tokens, false)
                                    .id("se-ty-select")
                                    .small()
                                    .menu_width(px(240.0)),
                            )
                            .into_any_element();

                        section_card(&tokens)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(type_selector)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child(
                                                        i18n::format_schema_export_selection_summary(
                                                            sel_count,
                                                            filtered_count,
                                                            locale,
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                Button::new("se-sel-all")
                                                    .ghost()
                                                    .small()
                                                    .label(
                                                        DataMsg::SchemaExportBtnSelectAll
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        for &idx in &this.filtered_indices {
                                                            if let Some((name, _)) =
                                                                this.candidates.get(idx)
                                                            {
                                                                this.selected.insert(name.clone());
                                                            }
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("se-sel-clear")
                                                    .ghost()
                                                    .small()
                                                    .label(
                                                        DataMsg::SchemaExportBtnClearSelection
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected.clear();
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child({
                                let list_h =
                                    ((filtered_count as f32) * ROW_LIST).clamp(ROW_LIST, 230.0);
                                let list = uniform_list(
                                    "se-candidates-scroll",
                                    filtered_count,
                                    cx.processor(
                                        move |this, range: std::ops::Range<usize>, _window, cx| {
                                            let tokens = this.app_state.read(cx).tokens();
                                            range
                                                .filter_map(|vis_ix| {
                                                    let cand_ix =
                                                        *this.filtered_indices.get(vis_ix)?;
                                                    let (name, ty) =
                                                        this.candidates.get(cand_ix)?;
                                                    Some((vis_ix, name, ty))
                                                })
                                                .map(|(i, name, ty)| {
                                                    let nm_row = name.clone();
                                                    let nm_chk = name.clone();
                                                    let sel = this.selected.contains(name);
                                                    list_row(("se-obj-row", i), sel, &tokens)
                                                        .h(px(ROW_LIST))
                                                        .child(
                                                            Checkbox::new(("se-obj-chk", i))
                                                                .checked(sel)
                                                                .on_change(cx.listener(
                                                                    move |this,
                                                                          checked: &bool,
                                                                          _,
                                                                          cx| {
                                                                        if *checked {
                                                                            this.selected.insert(
                                                                                nm_chk.clone(),
                                                                            );
                                                                        } else {
                                                                            this.selected
                                                                                .remove(&nm_chk);
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(("se-obj-label", i))
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap(px(SPACE_SM))
                                                                .min_w_0()
                                                                .flex_1()
                                                                .overflow_hidden()
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if !this
                                                                            .selected
                                                                            .remove(&nm_row)
                                                                        {
                                                                            this.selected.insert(
                                                                                nm_row.clone(),
                                                                            );
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .flex_1()
                                                                        .truncate()
                                                                        .text_size(px(FONT_MD))
                                                                        .text_color(
                                                                            ThemeTokens::color(
                                                                                tokens.text,
                                                                            ),
                                                                        )
                                                                        .child(name.clone()),
                                                                )
                                                                .child(type_chip(
                                                                    ty.clone(),
                                                                    &tokens,
                                                                )),
                                                        )
                                                })
                                                .collect::<Vec<_>>()
                                        },
                                    ),
                                )
                                .track_scroll(&self.candidates_scroll_handle)
                                .size_full();
                                div()
                                    .w_full()
                                    .h(px(list_h))
                                    .overflow_hidden()
                                    .child(list)
                            })
                            .into_any_element()
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    DataMsg::SchemaExportDdlPreviewHeading.get(locale),
                                    None,
                                    None,
                                    &tokens,
                                ))
                                .child(
                                    div().h(px(240.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 5. Scheduled Exports Panel (`ManagementSection::ScheduledExports`)
// ---------------------------------------------------------------------------

pub struct ScheduledExportsPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    last_connection_id: Option<i64>,
    reload_revision: u64,
    editing_task_id: Option<i64>,
    task_enabled: bool,
    name_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    format_select: Entity<SelectState<SearchableVec<PlainSelectItem<ExportFormat>>>>,
    tz_preset_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    cron_preview: Vec<String>,
    sql_editor: Entity<EditorState>,
    format: ExportFormat,
    tasks: Vec<ScheduledQueryRecord>,
    runs: Vec<ScheduledQueryRunRecord>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl ScheduledExportsPanelView {
    fn format_select_items(locale: Locale) -> Vec<PlainSelectItem<ExportFormat>> {
        EXPORT_FORMAT_OPTIONS
            .iter()
            .map(|&(fmt, msg)| PlainSelectItem::new(fmt, msg.get(locale)))
            .collect()
    }

    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (initial_conn_id, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe_in(&app_state, window, |this, state, window, cx| {
            let cid = state.read(cx).active_connection_id;
            if cid != this.last_connection_id {
                this.last_connection_id = cid;
                this.reload(window, cx);
            } else {
                cx.notify();
            }
        });
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Self::format_select_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let format_sub = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<ExportFormat>>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.format = *fmt;
                    cx.notify();
                }
            },
        );

        let tz_items: Vec<PlainSelectItem<String>> = TZ_PRESET_OPTIONS
            .iter()
            .map(|&tz| PlainSelectItem::new(tz.to_string(), tz))
            .collect();
        let tz_preset_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(tz_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let tz_sub = cx.subscribe_in(
            &tz_preset_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, window, cx| {
                if let SelectEvent::Confirm(Some(tz)) = ev {
                    let val = tz.clone();
                    this.tz_input.update(cx, |inp, cx| {
                        inp.set_value(val, window, cx);
                    });
                    cx.notify();
                }
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::ScheduledNamePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let fmt = this.format;
                    this.format_select.update(cx, |s, cx| {
                        s.set_items(
                            SearchableVec::new(Self::format_select_items(loc)),
                            window,
                            cx,
                        );
                        s.set_selected_value(&fmt, window, cx);
                    });
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            client,
            app_state,
            last_connection_id: initial_conn_id,
            reload_revision: 0,
            editing_task_id: None,
            task_enabled: true,
            name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::ScheduledNamePlaceholder.get(locale))
            }),
            cron_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("0 8 * * *")
                    .default_value("0 8 * * *")
            }),
            tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Asia/Shanghai")
                    .default_value("Asia/Shanghai")
            }),
            format_select,
            tz_preset_select,
            cron_preview: Vec::new(),
            sql_editor: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(true)
                    .default_value("SELECT * FROM orders LIMIT 1000")
            }),
            format: ExportFormat::Csv,
            tasks: Vec::new(),
            runs: Vec::new(),
            busy: false,
            status_msg: None,
            _subscriptions: vec![app_state_sub, lang_sub, format_sub, tz_sub],
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cid = self.app_state.read(cx).active_connection_id;
        self.reload_revision = self.reload_revision.wrapping_add(1);
        let rev = self.reload_revision;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let tasks = client
                .ops()
                .list_scheduled_queries(cid)
                .await
                .unwrap_or_default();
            let runs = client
                .ops()
                .list_scheduled_query_runs(cid, None, 50)
                .await
                .unwrap_or_default();
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_revision != rev {
                    return;
                }
                this.tasks = tasks;
                this.runs = runs;
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_cron(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = self.tz_input.read(cx).value().trim().to_string();
        let zone = (!tz.is_empty()).then_some(tz);
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().preview_cron(cron, zone, 5).await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        this.cron_preview = resp.next_runs;
                        this.status_msg =
                            Some((true, DataMsg::ScheduledCronValidMsg.get(locale).into()));
                    }
                    Err(e) => {
                        this.cron_preview.clear();
                        this.status_msg = Some((false, e.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_edit_task(
        &mut self,
        task: &ScheduledQueryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.format = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        let fmt = self.format;
        self.format_select
            .update(cx, |s, cx| s.set_selected_value(&fmt, window, cx));
        self.tz_preset_select.update(cx, |s, cx| {
            s.set_selected_value(&task.schedule_zone, window, cx)
        });
        self.name_input
            .update(cx, |i, cx| i.set_value(task.name.clone(), window, cx));
        self.cron_input
            .update(cx, |i, cx| i.set_value(task.cron.clone(), window, cx));
        self.tz_input.update(cx, |i, cx| {
            i.set_value(task.schedule_zone.clone(), window, cx);
        });
        self.sql_editor
            .update(cx, |e, cx| e.set_value(task.sql_text.clone(), window, cx));
        self.status_msg = Some((
            true,
            i18n::format_scheduled_editing_status(&task.name, locale),
        ));
        cx.notify();
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_task_id = None;
        self.task_enabled = true;
        self.format = ExportFormat::Csv;
        self.format_select.update(cx, |s, cx| {
            s.set_selected_value(&ExportFormat::Csv, window, cx)
        });
        self.name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn toggle_task_enabled(
        &mut self,
        task: ScheduledQueryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (profile, locale) = {
            let st = self.app_state.read(cx);
            (
                st.connection_by_id(task.connection_id).cloned(),
                st.locale(),
            )
        };
        let next_enabled = !task.enabled;
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                i18n::format_scheduled_export_toggle_action(next_enabled, &task.name, locale),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };
            let res = client
                .ops()
                .toggle_scheduled_query(task.id, next_enabled, prod_confirm)
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_scheduled_export_toggled(rec.enabled, &rec.name, loc),
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (cid_opt, locale) = {
            let st = self.app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let Some(cid) = cid_opt else {
            return;
        };
        let name = self.name_input.read(cx).value().trim().to_string();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = {
            let v = self.tz_input.read(cx).value().trim().to_string();
            if v.is_empty() { "UTC".to_string() } else { v }
        };
        let sql_text = self.sql_editor.read(cx).value().trim().to_string();
        if name.is_empty() || sql_text.is_empty() {
            self.status_msg = Some((
                false,
                DataMsg::ErrScheduledNameOrSqlEmpty.get(locale).into(),
            ));
            cx.notify();
            return;
        }
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();
        let format = self.format;
        let editing_id = self.editing_task_id;
        let enabled = self.task_enabled;
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            if let Err(e) = client
                .ops()
                .preview_cron(cron.clone(), Some(tz.clone()), 1)
                .await
            {
                update_weak(&weak, cx, |this, _, cx| {
                    this.status_msg = Some((false, e.message));
                    cx.notify();
                });
                return;
            }
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                i18n::format_scheduled_export_save_action(editing_id.is_some(), &name, locale),
                Some(DataMsg::ScheduledProdSaveDetail.get(locale).to_string()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };

            let req = ScheduledQueryCreateRequest {
                connection_id: cid,
                name,
                sql_text,
                export_format: format,
                cron,
                schedule_zone: Some(tz),
                enabled,
                production_confirmation: prod_confirm,
                actor: None,
            };
            let res = if let Some(id) = editing_id {
                client.ops().update_scheduled_query(id, req).await
            } else {
                client.ops().create_scheduled_query(req).await
            };

            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_scheduled_export_saved(
                                editing_id.is_some(),
                                &rec.name,
                                loc,
                            ),
                        ));
                        this.reset_form(window, cx);
                        this.reload(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_task(
        &mut self,
        task_id: i64,
        task_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: DataMsg::ScheduledConfirmDeleteTitle.get(locale).into(),
                    description: DataMsg::ScheduledConfirmDeleteDesc.get(locale).into(),
                    confirm_label: DataMsg::BtnDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.ops().delete_scheduled_query(task_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        if this.editing_task_id == Some(task_id) {
                            this.reset_form(window, cx);
                        }
                        this.status_msg =
                            Some((true, i18n::format_scheduled_deleted(&task_name, loc)));
                        this.reload(window, cx);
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

    fn run_now(&mut self, task: ScheduledQueryRecord, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.ops().run_scheduled_query(task.id, None).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(run) => {
                        this.status_msg = Some((
                            run.status == "SUCCESS",
                            i18n::format_scheduled_run_done(
                                run.file_path.as_deref().unwrap_or("-"),
                                &run.status,
                                loc,
                            ),
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ScheduledExportsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let entity = cx.entity().clone();

        let fmt_dropdown =
            styled_form_select(&self.format_select, &tokens, false).id("sq-fmt-select");

        let tz_dropdown = div().w(px(148.0)).flex_shrink_0().child(
            styled_form_select(&self.tz_preset_select, &tokens, false)
                .id("sq-tz-preset")
                .placeholder(DataMsg::ScheduledBtnCommonTimezones.get(locale))
                .menu_width(px(196.0)),
        );

        div()
            .id("sq-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped scheduled query export configuration card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(if self.editing_task_id.is_some() {
                                                DataMsg::ScheduledToolbarEditingHint
                                                    .get(locale)
                                                    .to_string()
                                            } else {
                                                i18n::format_scheduled_toolbar_summary(
                                                    self.tasks.len(),
                                                    locale,
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when(self.editing_task_id.is_some(), |d| {
                                                d.child(
                                                    Button::new("sq-cancel-edit")
                                                        .ghost()
                                                        .small()
                                                        .label(
                                                            DataMsg::ScheduledBtnCancelEdit
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.reset_form(window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("sq-cron-preview")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Clock)
                                                    .label(
                                                        DataMsg::ScheduledBtnCronPreview
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.preview_cron(window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("sq-create")
                                                    .primary()
                                                    .small()
                                                    .icon(if self.editing_task_id.is_some() {
                                                        IconName::Save
                                                    } else {
                                                        IconName::Plus
                                                    })
                                                    .label(if self.editing_task_id.is_some() {
                                                        DataMsg::ScheduledBtnUpdate.get(locale)
                                                    } else {
                                                        DataMsg::ScheduledBtnCreate.get(locale)
                                                    })
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.save_task(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::ScheduledLabelTaskNameRequired.get(locale),
                                        Input::new(&self.name_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::ScheduledLabelExportFormat.get(locale),
                                        fmt_dropdown.into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::ScheduledLabelCronRequired.get(locale),
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTimezone.get(locale),
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(Input::new(&self.tz_input)),
                                            )
                                            .child(tz_dropdown)
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .when(!self.cron_preview.is_empty(), |d| {
                                d.child(callout_row(
                                    IconName::Clock,
                                    tokens.primary,
                                    i18n::format_scheduled_cron_next_runs(
                                        &self.cron_preview.join("  ·  "),
                                        locale,
                                    ),
                                ))
                            })
                            .child(labeled_field(
                                DataMsg::ScheduledLabelReadonlySqlRequired.get(locale),
                                div()
                                    .h(px(108.0))
                                    .child(Editor::new(&self.sql_editor).h_full().bordered(true))
                                    .into_any_element(),
                                None,
                                &tokens,
                            )),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    // Tasks list
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                i18n::format_scheduled_tasks_heading(self.tasks.len(), locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.tasks.is_empty() {
                                PanelEmpty::render(
                                    IconName::Clock,
                                    DataMsg::ScheduledEmptyTitle.get(locale),
                                    Some(DataMsg::ScheduledEmptySubtitle.get(locale).into()),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(self.tasks.iter().map(|t| {
                                        let tid = t.id;
                                        let task_run = t.clone();
                                        let task_edit = t.clone();
                                        let task_toggle = t.clone();
                                        let enabled = t.enabled;
                                        let ent_menu = entity.clone();
                                        list_row(("sq-task-row", tid as usize), false, &tokens)
                                            .min_h(px(ROW_LIST_TWO_LINE))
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
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(t.name.clone()),
                                                            )
                                                            .child(if enabled {
                                                                tinted_badge(
                                                                    DataMsg::StatusEnabled
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    &tokens,
                                                                )
                                                            } else {
                                                                neutral_badge(
                                                                    DataMsg::StatusDisabled
                                                                        .get(locale),
                                                                    &tokens,
                                                                )
                                                            })
                                                            .child(tinted_badge(
                                                                t.export_format.to_uppercase(),
                                                                export_format_accent(
                                                                    &t.export_format,
                                                                    &tokens,
                                                                ),
                                                                &tokens,
                                                            ))
                                                            .child(export_run_status_pill(
                                                                t.last_status.as_deref(),
                                                                locale,
                                                                &tokens,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .min_w_0()
                                                            .child(mono_code_badge(
                                                                format!(
                                                                    "{} ({})",
                                                                    t.cron, t.schedule_zone
                                                                ),
                                                                &tokens,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .font_family(active_mono_font())
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_secondary,
                                                                    ))
                                                                    .child(t.sql_text.clone()),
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
                                                        Button::new(("sq-run", tid as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::Play)
                                                            .label(
                                                                DataMsg::ScheduledBtnRunNow
                                                                    .get(locale),
                                                            )
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.run_now(
                                                                        task_run.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("sq-edit", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label(DataMsg::BtnEdit.get(locale))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.begin_edit_task(
                                                                        &task_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("sq-more", tid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip(
                                                            DataMsg::ScheduledTooltipTaskMore
                                                                .get(locale),
                                                        )
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let t1 = task_toggle.clone();
                                                                    let del_name = task_toggle.name.clone();
                                                                    menu.min_w(px(204.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    DataMsg::ScheduledMenuDisableTask
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::ScheduledMenuEnableTask
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.toggle_task_enabled(t1.clone(), window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                DataMsg::ScheduledMenuDeleteTask
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    let del_name = del_name.clone();
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.delete_task(tid, del_name, window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .when(!self.runs.is_empty(), |d| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    i18n::format_scheduled_artifacts_heading(
                                        self.runs.len(),
                                        locale,
                                    ),
                                    None,
                                    None,
                                    &tokens,
                                ))
                                .children(self.runs.iter().take(15).map(|r| {
                                    let run_id = r.id;
                                    let fp = r.file_path.clone().unwrap_or_default();
                                    let has_file = !fp.is_empty()
                                        || r.file_name.as_deref().is_some_and(|n| !n.is_empty());
                                    let can_local_fs = self
                                        .app_state
                                        .read(cx)
                                        .platform()
                                        .capabilities()
                                        .local_filesystem;
                                    let fp_copy = fp.clone();
                                    let fp_open = fp.clone();
                                    let has_local_open = can_local_fs && !fp.is_empty();
                                    flat_row(&tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(r.task_name.clone()),
                                                )
                                                .child(export_run_status_pill(
                                                    Some(&r.status),
                                                    locale,
                                                    &tokens,
                                                ))
                                                .child(neutral_badge(
                                                    format_byte_size(
                                                        r.file_size.unwrap_or(0).max(0) as u64,
                                                    ),
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .truncate()
                                                        .font_family(active_mono_font())
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(fp),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .flex_shrink_0()
                                                .when(has_local_open, |d2| {
                                                    d2.child(
                                                        Button::new(("sqr-open", run_id as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::ExternalLink)
                                                            .label(
                                                                DataMsg::ScheduledBtnOpenFile
                                                                    .get(locale),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.app_state
                                                                        .read(cx)
                                                                        .platform()
                                                                        .open_with_system(&fp_open);
                                                                },
                                                            )),
                                                    )
                                                })
                                                .when(has_file, |d2| {
                                                    d2.child(
                                                        Button::new(("sqr-save", run_id as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Download)
                                                            .label(
                                                                DataMsg::ScheduledBtnDownloadSave
                                                                    .get(locale),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    let client =
                                                                        this.client.clone();
                                                                    let platform = this
                                                                        .app_state
                                                                        .read(cx)
                                                                        .platform()
                                                                        .clone();
                                                                    let weak =
                                                                        cx.entity().downgrade();
                                                                    cx.spawn_in(
                                                                        window,
                                                                        async move |_, cx| {
                                                                            let downloaded = client
                                                                                .ops()
                                                                                .download_scheduled_query_run(run_id)
                                                                                .await;
                                                                            let res = match downloaded
                                                                            {
                                                                                Ok(file) => platform
                                                                                    .save_bytes(
                                                                                        &file.file_name,
                                                                                        &file.content_type,
                                                                                        file.bytes,
                                                                                    )
                                                                                    .await,
                                                                                Err(e) => Err(e),
                                                                            };
                                                                            update_weak(
                                                                                &weak,
                                                                                cx,
                                                                                |this, _, cx| {
                                                                                    let loc = this
                                                                                        .app_state
                                                                                        .read(cx)
                                                                                        .locale();
                                                                                    match res {
                                                                                        Ok(SaveOutcome::SavedToPath(p)) => {
                                                                                            let ps = p.display().to_string();
                                                                                            let msg = i18n::format_downloaded_to_path(&ps, loc);
                                                                                            this.status_msg = Some((true, msg.clone()));
                                                                                            this.app_state.update(cx, |s, cx| {
                                                                                                s.remember_export_dir(&p, cx);
                                                                                                s.push_notification(
                                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                                    DataMsg::ScheduledDownloadNotifTitle.get(loc),
                                                                                                    msg,
                                                                                                    Some(ps),
                                                                                                    cx,
                                                                                                );
                                                                                            });
                                                                                        }
                                                                                        Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                                                                                            let msg = i18n::format_downloaded_to_path(&file_name, loc);
                                                                                            this.status_msg = Some((true, msg.clone()));
                                                                                            this.app_state.update(cx, |s, cx| {
                                                                                                s.push_notification(
                                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                                    DataMsg::ScheduledDownloadNotifTitle.get(loc),
                                                                                                    msg,
                                                                                                    None,
                                                                                                    cx,
                                                                                                );
                                                                                            });
                                                                                        }
                                                                                        Ok(SaveOutcome::Cancelled) => {}
                                                                                        Err(e) => {
                                                                                            this.status_msg = Some((
                                                                                                false,
                                                                                                i18n::format_save_failed(
                                                                                                    &e.message,
                                                                                                    loc,
                                                                                                ),
                                                                                            ))
                                                                                        }
                                                                                    }
                                                                                    cx.notify();
                                                                                },
                                                                            );
                                                                        },
                                                                    )
                                                                    .detach();
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    zql_icon_button(
                                                        ("sqr-cp", r.id as usize),
                                                        IconName::Copy,
                                                    )
                                                    .tooltip(
                                                        DataMsg::ScheduledTooltipCopyArtifactPath
                                                            .get(locale),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                fp_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                                ),
                                        )
                                })),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 6. Data Transfer Panel (`ManagementSection::DataTransfer`)
// ---------------------------------------------------------------------------

pub struct DataTransferPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    use_sql_source: bool,
    source_mode_select: Entity<SelectState<SearchableVec<PlainSelectItem<bool>>>>,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    src_sql: Entity<EditorState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    src_schemas: Vec<String>,
    src_tables: Vec<String>,
    src_meta_revision: u64,
    dst_schemas: Vec<String>,
    dst_tables: Vec<String>,
    dst_meta_revision: u64,
    conflict_mode: ImportConflictMode,
    conflict_mode_select: Entity<SelectState<SearchableVec<PlainSelectItem<ImportConflictMode>>>>,
    prepared_task: Option<DataTransferPreparedTask>,
    execution_result: Option<SqlFileExecutionRecord>,
    result: Option<DataTransferResult>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DataTransferPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.src_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderLeaveBlankDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.src_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::TransferTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderLeaveBlankDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::TransferTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let cur_sql_mode = this.use_sql_source;
                    this.source_mode_select.update(cx, |s, cx| {
                        s.set_items(
                            SearchableVec::new(build_transfer_source_mode_items(loc)),
                            window,
                            cx,
                        );
                        s.set_selected_value(&cur_sql_mode, window, cx);
                    });
                    cx.notify();
                }
            },
        );
        let source_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_transfer_source_mode_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let source_mode_sub = cx.subscribe_in(
            &source_mode_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<bool>>>, _, cx| {
                if let SelectEvent::Confirm(Some(use_sql)) = ev
                    && this.use_sql_source != *use_sql
                {
                    this.use_sql_source = *use_sql;
                    cx.notify();
                }
            },
        );
        let conflict_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_transfer_conflict_items()),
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
             ev: &SelectEvent<SearchableVec<PlainSelectItem<ImportConflictMode>>>,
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
        let mut view = Self {
            client,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            use_sql_source: false,
            source_mode_select,
            src_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderLeaveBlankDefaultSchema.get(locale))
            }),
            src_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::TransferTablePlaceholder.get(locale))
            }),
            src_sql: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(true)
                    .default_value("SELECT * FROM orders")
            }),
            dst_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderLeaveBlankDefaultSchema.get(locale))
            }),
            dst_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::TransferTablePlaceholder.get(locale))
            }),
            src_schemas: Vec::new(),
            src_tables: Vec::new(),
            src_meta_revision: 0,
            dst_schemas: Vec::new(),
            dst_tables: Vec::new(),
            dst_meta_revision: 0,
            conflict_mode: ImportConflictMode::Insert,
            conflict_mode_select,
            prepared_task: None,
            execution_result: None,
            result: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub, source_mode_sub, conflict_mode_sub],
        };
        if let Some(cid) = active {
            view.load_metadata(true, cid, None, window, cx);
            view.load_metadata(false, cid, None, window, cx);
        }
        view
    }

    fn load_metadata(
        &mut self,
        is_source: bool,
        conn_id: i64,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rev = if is_source {
            self.src_meta_revision = self.src_meta_revision.wrapping_add(1);
            self.src_meta_revision
        } else {
            self.dst_meta_revision = self.dst_meta_revision.wrapping_add(1);
            self.dst_meta_revision
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let schemas = client
                .metadata()
                .namespaces(conn_id)
                .await
                .unwrap_or_default();
            let eff_sc = schema
                .filter(|s| !s.trim().is_empty())
                .or_else(|| schemas.first().cloned());
            let objs = client
                .metadata()
                .objects_page(
                    conn_id,
                    ObjectPageQuery {
                        schema_name: eff_sc,
                        object_type: None,
                        keyword: None,
                        page: 0,
                        page_size: 5000,
                    },
                )
                .await
                .map(|p| p.items)
                .unwrap_or_default();
            let tables = objs
                .into_iter()
                .filter(|o| {
                    o.object_type.eq_ignore_ascii_case("TABLE")
                        || o.object_type.eq_ignore_ascii_case("VIEW")
                })
                .map(|o| o.name)
                .collect::<Vec<_>>();
            update_weak(&weak, cx, |this, _, cx| {
                if is_source
                    && this.source_conn_id == Some(conn_id)
                    && this.src_meta_revision == rev
                {
                    this.src_schemas = schemas;
                    this.src_tables = tables;
                } else if !is_source
                    && this.target_conn_id == Some(conn_id)
                    && this.dst_meta_revision == rev
                {
                    this.dst_schemas = schemas;
                    this.dst_tables = tables;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_request(&self, cx: &Context<Self>) -> Result<DataTransferRequest, String> {
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            return Err(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let dst_table = self.dst_table.read(cx).value().trim().to_string();
        if dst_table.is_empty() {
            return Err(DataMsg::ErrTransferTargetTableEmpty.get(locale).into());
        }
        let source_table = if self.use_sql_source {
            None
        } else {
            opt(&self.src_table)
        };
        let source_sql = if self.use_sql_source {
            let s = self.src_sql.read(cx).value().trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };
        Ok(DataTransferRequest {
            source_connection_id: src,
            source_schema: opt(&self.src_schema),
            source_table,
            source_sql,
            target_connection_id: dst,
            target_schema: opt(&self.dst_schema),
            target_table: dst_table,
            conflict_mode: self.conflict_mode,
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: Some("desktop".into()),
        })
    }

    fn prepare_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let (src_profile, dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (
                st.connection_by_id(req.source_connection_id).cloned(),
                st.connection_by_id(req.target_connection_id).cloned(),
                st.locale(),
            )
        };

        self.busy = true;
        self.error = None;
        self.prepared_task = None;
        self.execution_result = None;
        self.result = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        let dst_table = req.target_table.clone();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                DataMsg::TransferProdPrepareReadAction.get(locale),
                None,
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
            let dst_prod_confirm = match ensure_production_confirmation(
                app_state,
                dst_profile,
                i18n::format_transfer_prod_prepare_write_action(&dst_table, locale),
                None,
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
            req.source_production_confirmation = src_prod_confirm;
            req.target_production_confirmation = dst_prod_confirm;

            let res = client.ops().prepare_data_transfer(req).await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(prep) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: i18n::format_transfer_prepared_status(
                                        prep.execution.id,
                                        prep.rows_staged,
                                        loc,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.prepared_task = Some(prep);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_prepared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(prep) = self.prepared_task.clone() else {
            return;
        };
        let exec_id = prep.execution.id;
        let dst_conn_id = prep.execution.connection_id;
        let (dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (st.connection_by_id(dst_conn_id).cloned(), st.locale())
        };
        let dst_name = dst_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("conn#{dst_conn_id}"));

        self.busy = true;
        self.error = None;
        self.execution_result = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                dst_profile,
                i18n::format_transfer_exec_prod_action(exec_id, locale),
                Some(i18n::format_transfer_exec_prod_detail(
                    &prep.execution.file_name,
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

            let first_res = client
                .sql()
                .start_file_execution(exec_id, prod_confirm.clone(), false)
                .await;

            let res = match first_res {
                Err(err) if err.code == ErrorCode::UnscopedMutationConfirmationRequired => {
                    let confirmed = request_confirmation(
                        app_state.clone(),
                        ConfirmationPrompt::UnscopedMutation {
                            connection_name: dst_name,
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
                            .sql()
                            .start_file_execution(exec_id, prod_confirm, true)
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

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(rec) => {
                        let ok = rec.status == "SUCCESS";
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: if ok {
                                        StatusKind::Success
                                    } else {
                                        StatusKind::Error
                                    },
                                    text: i18n::format_transfer_two_stage_done(
                                        rec.id,
                                        &rec.status,
                                        rec.statement_done,
                                        loc,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.execution_result = Some(rec);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let (src_profile, dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (
                st.connection_by_id(req.source_connection_id).cloned(),
                st.connection_by_id(req.target_connection_id).cloned(),
                st.locale(),
            )
        };
        let dst_table = req.target_table.clone();

        self.busy = true;
        self.error = None;
        self.result = None;
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                DataMsg::TransferProdDirectReadAction.get(locale),
                None,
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
            let dst_prod_confirm = match ensure_production_confirmation(
                app_state,
                dst_profile,
                i18n::format_transfer_prod_direct_write_action(&dst_table, locale),
                None,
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
            req.source_production_confirmation = src_prod_confirm;
            req.target_production_confirmation = dst_prod_confirm;

            let res = client.ops().execute_data_transfer(req).await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(r) => this.result = Some(r),
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataTransferPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prepared_op_id = self
            .prepared_task
            .as_ref()
            .map(|p| format!("sqlfile:{}", p.execution.id));
        let (tokens, locale, connections, favorites, active_transfer) = {
            let st = self.app_state.read(cx);
            let active_op = st
                .active_operations
                .tasks
                .iter()
                .find(|t| {
                    t.kind == "DATA_TRANSFER"
                        || prepared_op_id.as_deref().is_some_and(|op| t.task_id == op)
                })
                .cloned();
            (
                st.tokens(),
                st.locale(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
                active_op,
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "dt-src-conn",
            ConnectionSelectOptions::new_for(self.source_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, window, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    this.load_metadata(true, id, None, window, cx);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let ent_dst = entity.clone();
        let dst_picker = connection_select_trigger(
            "dt-dst-conn",
            ConnectionSelectOptions::new_for(self.target_conn_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |id, window, cx| {
                ent_dst.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    this.load_metadata(false, id, None, window, cx);
                    cx.notify();
                });
            }),
        )
        .into_any_element();

        let src_schemas_menu = self.src_schemas.clone();
        let src_tables_menu = self.src_tables.clone();
        let dst_schemas_menu = self.dst_schemas.clone();
        let dst_tables_menu = self.dst_tables.clone();
        let cur_src_sc = self.src_schema.read(cx).value().trim().to_string();
        let cur_src_tbl = self.src_table.read(cx).value().trim().to_string();
        let cur_dst_sc = self.dst_schema.read(cx).value().trim().to_string();
        let cur_dst_tbl = self.dst_table.read(cx).value().trim().to_string();
        let ent_src_sc = entity.clone();
        let ent_src_tbl = entity.clone();
        let ent_dst_sc = entity.clone();
        let ent_dst_tbl = entity.clone();
        let src_cid_opt = self.source_conn_id;
        let dst_cid_opt = self.target_conn_id;

        // Ensure strictly single `.primary()` across the view: when Stage 1 prepared task is ready
        // and waiting for Stage 2 execution, Stage 2 becomes the sole `.primary()`.
        let stage2_pending = self.prepared_task.as_ref().is_some_and(|prep| {
            !self
                .execution_result
                .as_ref()
                .is_some_and(|r| r.id == prep.execution.id)
        });

        let source_object_cell = if self.use_sql_source {
            form_cell().child(labeled_field(
                DataMsg::TransferLabelCustomSqlRequired.get(locale),
                div()
                    .h(px(136.0))
                    .child(Editor::new(&self.src_sql).h_full().bordered(true))
                    .into_any_element(),
                None,
                &tokens,
            ))
        } else {
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    DataMsg::LabelSourceSchemaOptional.get(locale),
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.src_schema)))
                        .child(
                            Button::new("dt-src-sc-pick")
                                .secondary()
                                .icon(IconName::ChevronDown)
                                .tooltip(DataMsg::TransferTooltipPickSourceSchema.get(locale))
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(204.0)).max_h(px(260.0)).scrollable(true);
                                    if src_schemas_menu.is_empty() {
                                        menu = menu.item(
                                            PopupMenuItem::new(
                                                DataMsg::TransferNoSchemasAvailable.get(locale),
                                            )
                                            .disabled(true),
                                        );
                                    } else {
                                        for sc in &src_schemas_menu {
                                            let sc_v = sc.clone();
                                            let checked = cur_src_sc.eq_ignore_ascii_case(sc);
                                            let ent = ent_src_sc.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(sc.clone())
                                                    .checked(checked)
                                                    .on_click(move |_, window, cx| {
                                                        ent.update(cx, |this, cx| {
                                                            this.src_schema.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    sc_v.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                            if let Some(cid) = src_cid_opt {
                                                                this.load_metadata(
                                                                    true,
                                                                    cid,
                                                                    Some(sc_v.clone()),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }
                                                        });
                                                    }),
                                            );
                                        }
                                    }
                                    menu
                                }),
                        )
                        .into_any_element(),
                    None,
                    &tokens,
                ))
                .child(labeled_field(
                    DataMsg::LabelSourceTableRequired.get(locale),
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.src_table)))
                        .child(
                            Button::new("dt-src-tbl-pick")
                                .secondary()
                                .label(DataMsg::TransferBtnPickTable.get(locale))
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                    if src_tables_menu.is_empty() {
                                        menu = menu.item(
                                            PopupMenuItem::new(
                                                DataMsg::TransferNoTablesAvailable.get(locale),
                                            )
                                            .disabled(true),
                                        );
                                    } else {
                                        for tbl in &src_tables_menu {
                                            let tbl_v = tbl.clone();
                                            let checked = cur_src_tbl.eq_ignore_ascii_case(tbl);
                                            let ent = ent_src_tbl.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(tbl.clone())
                                                    .checked(checked)
                                                    .on_click(move |_, window, cx| {
                                                        ent.update(cx, |this, cx| {
                                                            this.src_table.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    tbl_v.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                        });
                                                    }),
                                            );
                                        }
                                    }
                                    menu
                                }),
                        )
                        .into_any_element(),
                    None,
                    &tokens,
                ))
        };

        let target_object_cell = form_cell()
            .gap(px(SPACE_LG))
            .child(labeled_field(
                DataMsg::LabelTargetSchemaOptional.get(locale),
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.dst_schema)))
                    .child(
                        Button::new("dt-dst-sc-pick")
                            .secondary()
                            .icon(IconName::ChevronDown)
                            .tooltip(DataMsg::TransferTooltipPickTargetSchema.get(locale))
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(204.0)).max_h(px(260.0)).scrollable(true);
                                if dst_schemas_menu.is_empty() {
                                    menu = menu.item(
                                        PopupMenuItem::new(
                                            DataMsg::TransferNoSchemasAvailable.get(locale),
                                        )
                                        .disabled(true),
                                    );
                                } else {
                                    for sc in &dst_schemas_menu {
                                        let sc_v = sc.clone();
                                        let checked = cur_dst_sc.eq_ignore_ascii_case(sc);
                                        let ent = ent_dst_sc.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(sc.clone())
                                                .checked(checked)
                                                .on_click(move |_, window, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.dst_schema.update(cx, |i, cx| {
                                                            i.set_value(sc_v.clone(), window, cx)
                                                        });
                                                        if let Some(cid) = dst_cid_opt {
                                                            this.load_metadata(
                                                                false,
                                                                cid,
                                                                Some(sc_v.clone()),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                }),
                                        );
                                    }
                                }
                                menu
                            }),
                    )
                    .into_any_element(),
                None,
                &tokens,
            ))
            .child(labeled_field(
                DataMsg::LabelTargetTableRequired.get(locale),
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.dst_table)))
                    .child(
                        Button::new("dt-dst-tbl-pick")
                            .secondary()
                            .label(DataMsg::TransferBtnPickTable.get(locale))
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                if dst_tables_menu.is_empty() {
                                    menu = menu.item(
                                        PopupMenuItem::new(
                                            DataMsg::TransferNoTablesAvailable.get(locale),
                                        )
                                        .disabled(true),
                                    );
                                } else {
                                    for tbl in &dst_tables_menu {
                                        let tbl_v = tbl.clone();
                                        let checked = cur_dst_tbl.eq_ignore_ascii_case(tbl);
                                        let ent = ent_dst_tbl.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(tbl.clone())
                                                .checked(checked)
                                                .on_click(move |_, window, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.dst_table.update(cx, |i, cx| {
                                                            i.set_value(tbl_v.clone(), window, cx)
                                                        });
                                                    });
                                                }),
                                        );
                                    }
                                }
                                menu
                            }),
                    )
                    .into_any_element(),
                None,
                &tokens,
            ));

        div()
            .id("dt-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped 2-stage streaming data transfer configuration card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(DataMsg::TransferToolbarHint.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .child(
                                                Button::new("dt-go")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Play)
                                                    .label(DataMsg::TransferBtnDirect.get(locale))
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.execute(window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("dt-prepare")
                                                    .small()
                                                    .when(!stage2_pending, |b| b.primary())
                                                    .when(stage2_pending, |b| b.secondary())
                                                    .icon(IconName::FileCode)
                                                    .label(if stage2_pending {
                                                        DataMsg::TransferBtnRegenerateScript
                                                            .get(locale)
                                                    } else {
                                                        DataMsg::TransferBtnPrepareStage1
                                                            .get(locale)
                                                    })
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.prepare_transfer(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::LabelSourceConnRequired.get(locale),
                                        src_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetConnRequired.get(locale),
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::TransferLabelSourceMode.get(locale),
                                        styled_form_select(&self.source_mode_select, &tokens, false)
                                            .id("dt-mode-select")
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::TransferLabelConflictMode.get(locale),
                                        styled_form_select(
                                            &self.conflict_mode_select,
                                            &tokens,
                                            false,
                                        )
                                        .id("dt-cm-select")
                                        .into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(form_row().child(source_object_cell).child(target_object_cell)),
                    )
                    .when_some(self.prepared_task.clone(), |d, prep| {
                        let already_done = self
                            .execution_result
                            .as_ref()
                            .is_some_and(|r| r.id == prep.execution.id);
                        let path_copy = prep.file_path.clone();
                        d.child(
                            callout_box(tokens.primary)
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
                                                .child(tinted_badge(
                                                    i18n::format_transfer_task_pill(
                                                        prep.execution.id,
                                                        locale,
                                                    ),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(
                                                            i18n::format_transfer_stage1_ready_title(
                                                                prep.rows_staged,
                                                                &format_byte_size(
                                                                    prep.file_size.max(0) as u64,
                                                                ),
                                                                prep.elapsed_ms,
                                                                locale,
                                                            ),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    Button::new("dt-copy-script-path")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label(
                                                            DataMsg::TransferBtnCopyScriptPath
                                                                .get(locale),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    path_copy.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("dt-exec-prepared")
                                                        .small()
                                                        .when(!already_done, |b| b.primary())
                                                        .when(already_done, |b| b.secondary())
                                                        .icon(IconName::Play)
                                                        .label(if already_done {
                                                            DataMsg::TransferBtnExecuted
                                                                .get(locale)
                                                        } else {
                                                            DataMsg::TransferBtnExecuteStage2
                                                                .get(locale)
                                                        })
                                                        .disabled(self.busy || already_done)
                                                        .loading(self.busy)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.execute_prepared(window, cx);
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(i18n::format_transfer_script_file_line(
                                            &prep.file_path,
                                            locale,
                                        )),
                                )
                                .child({
                                    let extra_matched = prep.matched_columns.len().saturating_sub(14);
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(
                                                    DataMsg::TransferColumnMappingLabel.get(locale),
                                                ),
                                        )
                                        .children(
                                            prep.matched_columns
                                                .iter()
                                                .take(14)
                                                .map(|c| {
                                                    tinted_badge(c.clone(), tokens.success, &tokens)
                                                }),
                                        )
                                        .when(extra_matched > 0, |d2| {
                                            d2.child(neutral_badge(
                                                i18n::format_transfer_more_matched_cols(
                                                    extra_matched,
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                        })
                                        .children(prep.skipped_source_columns.iter().take(8).map(
                                            |c| {
                                                tinted_badge(
                                                    i18n::format_transfer_skipped_col_pill(
                                                        c, locale,
                                                    ),
                                                    tokens.warning,
                                                    &tokens,
                                                )
                                            },
                                        ))
                                }),
                        )
                    })
                    .when_some(self.execution_result.clone(), |d, rec| {
                        let ok = rec.status == "SUCCESS";
                        d.child(inline_feedback_banner(
                            ok,
                            i18n::format_transfer_bg_finished(
                                rec.id,
                                &rec.status,
                                rec.statement_done,
                                &rec.file_name,
                                rec.message.as_deref(),
                                locale,
                            ),
                            &tokens,
                        ))
                    })
                    .when_some(active_transfer, |d, op| {
                        let pct_opt = op.progress_pct.map(|p| (p as f32).clamp(0.0, 100.0));
                        let pct_lbl = op
                            .progress_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| {
                                DataMsg::TransferProgressRunning.get(locale).to_string()
                            });
                        let tid = op.task_id.clone();
                        d.child(
                            callout_box(tokens.primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .child(task_kind_badge_for(
                                                    &op.kind, locale, &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!(
                                                            "{} — {} ({pct_lbl})",
                                                            op.title, op.status_text
                                                        )),
                                                ),
                                        )
                                        .child(
                                            Button::new("dt-cancel-active")
                                                .danger()
                                                .small()
                                                .icon(IconName::Square)
                                                .label(DataMsg::TransferBtnCancel.get(locale))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.app_state.update(cx, |_, cx| {
                                                        cx.emit(
                                                            WorkbenchEvent::CancelBackgroundTask(
                                                                tid.clone(),
                                                            ),
                                                        );
                                                    });
                                                })),
                                        ),
                                )
                                .child(progress_bar("dt-active-prog", pct_opt, tokens.primary, 6.0)),
                        )
                    })
                    .when_some(self.error.clone(), |d, e| {
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .when_some(self.result.clone(), |d, r| {
                        d.child(inline_feedback_banner(
                            true,
                            i18n::format_transfer_completed(
                                r.rows_transferred,
                                r.elapsed_ms,
                                &r.matched_columns,
                                &r.skipped_source_columns,
                                locale,
                            ),
                            &tokens,
                        ))
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 7. Full-Schema Data Search Panel (`ManagementSection::DataSearch`)
// ---------------------------------------------------------------------------

pub struct DataSearchPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    selected_connection_id: Option<i64>,
    selected_schema: Option<String>,
    available_schemas: Vec<String>,
    schema_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    schemas_loading: bool,
    schema_load_revision: u64,
    last_search_connection_id: Option<i64>,
    last_search_schema: Option<String>,
    keyword_input: Entity<InputState>,
    max_tables_input: Entity<InputState>,
    max_rows_input: Entity<InputState>,
    time_budget_input: Entity<InputState>,
    search_task: Option<Task<()>>,
    search_generation: u64,
    response: Option<DataSearchResponse>,
    hits_scroll_handle: UniformListScrollHandle,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn parse_optional_positive_usize(
    raw: &str,
    label: &str,
    locale: Locale,
) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<usize>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| i18n::format_positive_int_required(label, locale))
}

fn parse_optional_positive_u64(
    raw: &str,
    label: &str,
    locale: Locale,
) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<u64>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| i18n::format_positive_int_required(label, locale))
}

impl DataSearchPanelView {
    fn schema_select_items(
        schemas: &[String],
        locale: Locale,
    ) -> Vec<PlainSelectItem<Option<String>>> {
        let mut items = Vec::with_capacity(schemas.len() + 1);
        items.push(PlainSelectItem::new(
            None,
            DataMsg::SearchDefaultSchemaUnbounded.get(locale),
        ));
        for sc in schemas {
            items.push(PlainSelectItem::new(Some(sc.clone()), sc.clone()));
        }
        items
    }

    fn sync_schema_select_for(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = Self::schema_select_items(&self.available_schemas, locale);
        let cur = self.selected_schema.as_ref().and_then(|s| {
            self.available_schemas
                .iter()
                .find(|cand| cand.eq_ignore_ascii_case(s))
                .cloned()
                .or_else(|| Some(s.clone()))
        });
        self.schema_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&cur, window, cx);
        });
    }

    fn sync_schema_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.sync_schema_select_for(locale, window, cx);
    }

    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pending_target = app_state.update(cx, |s, _| s.pending_data_search_target.take());
        let (initial_cid, initial_schema, locale) = {
            let s = app_state.read(cx);
            let loc = s.locale();
            if let Some((cid, sc)) = pending_target {
                (Some(cid), sc.filter(|v| !v.trim().is_empty()), loc)
            } else {
                let cid = s
                    .active_connection_id
                    .or_else(|| s.connections.first().map(|c| c.id));
                let sc = if cid == s.active_connection_id {
                    s.explorer_schema.clone().filter(|v| !v.trim().is_empty())
                } else {
                    None
                };
                (cid, sc, loc)
            }
        };

        let app_state_sub = cx.observe_in(&app_state, window, |this, app_state, window, cx| {
            let pending = app_state.update(cx, |s, _| s.pending_data_search_target.take());
            if let Some((cid, sc)) = pending {
                this.apply_target(cid, sc.filter(|v| !v.trim().is_empty()), window, cx);
                return;
            }
            if this.selected_connection_id.is_none() {
                let fallback = {
                    let s = app_state.read(cx);
                    s.active_connection_id
                        .or_else(|| s.connections.first().map(|c| c.id))
                };
                if let Some(cid) = fallback {
                    this.select_connection(cid, window, cx);
                    return;
                }
            }
            cx.notify();
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.keyword_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SearchKeywordPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.max_tables_input.update(cx, |input, cx| {
                        input.set_placeholder(DataMsg::PlaceholderUnlimited.get(loc), window, cx);
                    });
                    this.max_rows_input.update(cx, |input, cx| {
                        input.set_placeholder(DataMsg::PlaceholderUnlimited.get(loc), window, cx);
                    });
                    this.time_budget_input.update(cx, |input, cx| {
                        input.set_placeholder(DataMsg::PlaceholderUnlimited.get(loc), window, cx);
                    });
                    this.sync_schema_select_for(loc, window, cx);
                    cx.notify();
                }
            },
        );

        let schema_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Self::schema_select_items(&[], locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let schema_sub = cx.subscribe_in(
            &schema_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(val)) = ev {
                    this.selected_schema = val.clone();
                    cx.notify();
                }
            },
        );

        let keyword_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(DataMsg::SearchKeywordPlaceholder.get(locale))
        });
        let keyword_sub = cx.subscribe_in(
            &keyword_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.run_search(window, cx);
                }
            },
        );

        let mut view = Self {
            client,
            app_state,
            selected_connection_id: initial_cid,
            selected_schema: initial_schema,
            available_schemas: Vec::new(),
            schema_select,
            schemas_loading: false,
            schema_load_revision: 0,
            last_search_connection_id: initial_cid,
            last_search_schema: None,
            keyword_input,
            max_tables_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            max_rows_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            time_budget_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            search_task: None,
            search_generation: 0,
            response: None,
            hits_scroll_handle: UniformListScrollHandle::new(),
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub, schema_sub, keyword_sub],
        };
        if let Some(cid) = initial_cid {
            view.load_schemas(cid, window, cx);
        }
        view
    }

    fn apply_target(
        &mut self,
        cid: i64,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn_changed = self.selected_connection_id != Some(cid);
        self.selected_connection_id = Some(cid);
        self.selected_schema = schema;
        self.error = None;
        if conn_changed || self.available_schemas.is_empty() {
            self.available_schemas.clear();
            self.sync_schema_select(window, cx);
            self.load_schemas(cid, window, cx);
        } else {
            self.sync_schema_select(window, cx);
        }
        cx.notify();
    }

    fn select_connection(&mut self, cid: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_connection_id == Some(cid) {
            return;
        }
        self.selected_connection_id = Some(cid);
        self.selected_schema = None;
        self.available_schemas.clear();
        self.sync_schema_select(window, cx);
        self.error = None;
        self.load_schemas(cid, window, cx);
        cx.notify();
    }

    fn load_schemas(&mut self, cid: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.schema_load_revision = self.schema_load_revision.wrapping_add(1);
        let rev = self.schema_load_revision;
        self.schemas_loading = true;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.metadata().namespaces(cid).await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.selected_connection_id == Some(cid) && this.schema_load_revision == rev {
                    this.schemas_loading = false;
                    if let Ok(schemas) = res {
                        this.available_schemas = schemas;
                        if let Some(cur) = &this.selected_schema
                            && !this.available_schemas.is_empty()
                            && !this
                                .available_schemas
                                .iter()
                                .any(|s| s.eq_ignore_ascii_case(cur))
                        {
                            this.selected_schema = None;
                        }
                        this.sync_schema_select(window, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn stop_search(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.search_task.is_some() {
            self.search_generation = self.search_generation.wrapping_add(1);
            self.search_task.take();
            self.busy = false;
            let locale = self.app_state.read(cx).locale();
            self.app_state.update(cx, |s, cx| {
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: DataMsg::SearchStoppingStatus.get(locale).into(),
                        detail: None,
                    },
                    cx,
                );
            });
            cx.notify();
        }
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let Some(cid) = self.selected_connection_id else {
            self.error = Some(DataMsg::ErrSearchSelectConn.get(locale).into());
            cx.notify();
            return;
        };
        let keyword = self.keyword_input.read(cx).value().trim().to_string();
        if keyword.is_empty() {
            self.error = Some(DataMsg::ErrSearchKeywordEmpty.get(locale).into());
            cx.notify();
            return;
        }
        let max_tables = match parse_optional_positive_usize(
            &self.max_tables_input.read(cx).value(),
            DataMsg::SearchLabelMaxTables.get(locale),
            locale,
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let max_rows = match parse_optional_positive_usize(
            &self.max_rows_input.read(cx).value(),
            DataMsg::SearchLabelMaxRows.get(locale),
            locale,
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let time_budget = match parse_optional_positive_u64(
            &self.time_budget_input.read(cx).value(),
            DataMsg::SearchLabelTimeBudget.get(locale),
            locale,
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };

        let schema = self
            .selected_schema
            .clone()
            .filter(|v| !v.trim().is_empty());
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();
        self.search_generation = self.search_generation.wrapping_add(1);
        let search_gen = self.search_generation;

        self.busy = true;
        self.error = None;
        self.response = None;
        self.last_search_connection_id = Some(cid);
        self.last_search_schema = schema.clone();
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        let task = cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                i18n::format_search_prod_action(&keyword, locale),
                Some(DataMsg::SearchProdDetail.get(locale).to_string()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if this.search_generation == search_gen {
                            this.busy = false;
                            this.search_task = None;
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            let res = client
                .ops()
                .search_data(
                    DataSearchRequest {
                        connection_id: cid,
                        schema_name: schema,
                        keyword,
                        max_tables,
                        max_rows_per_table: max_rows,
                        time_budget_secs: time_budget,
                        production_confirmation: prod_confirm,
                        actor: None,
                    },
                    false,
                )
                .await;

            update_weak(&weak, cx, |this, _, cx| {
                if this.search_generation != search_gen {
                    return;
                }
                this.busy = false;
                this.search_task = None;
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: i18n::format_search_done_status(
                                        resp.scanned_tables,
                                        resp.total_tables,
                                        resp.hits.len(),
                                        resp.elapsed_ms,
                                        loc,
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.response = Some(resp);
                        this.hits_scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        });
        self.search_task = Some(task);
    }
}

impl Render for DataSearchPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, connections, favorites) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.locale(),
                s.connections.clone(),
                s.favorite_connection_ids.clone(),
            )
        };
        let drill_cid = self
            .last_search_connection_id
            .or(self.selected_connection_id)
            .unwrap_or(0);
        let drill_schema = self.last_search_schema.clone();
        let summary_txt = match &self.response {
            Some(resp) => i18n::format_search_toolbar_summary(
                resp.scanned_tables,
                resp.total_tables,
                resp.hits.len(),
                resp.elapsed_ms,
                locale,
            ),
            None => DataMsg::SearchToolbarDefaultHint.get(locale).to_string(),
        };

        let entity = cx.entity().clone();
        let ent_conn = entity.clone();
        let conn_picker = connection_select_trigger(
            "ds-conn-pick",
            ConnectionSelectOptions::new_for(self.selected_connection_id, &connections, locale)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |cid, window, cx| {
                ent_conn.update(cx, |this, cx| this.select_connection(cid, window, cx));
            }),
        )
        .into_any_element();

        let schema_picker = styled_form_select(&self.schema_select, &tokens, false)
            .id("ds-schema-pick")
            .placeholder(if self.schemas_loading {
                DataMsg::SearchLoadingSchemas.get(locale)
            } else {
                DataMsg::SearchDefaultSchemaUnbounded.get(locale)
            })
            .search_placeholder(DataMsg::SearchSchemaPlaceholder.get(locale))
            .disabled(self.selected_connection_id.is_none() || self.schemas_loading)
            .into_any_element();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    // Grouped full-schema search configuration card
                    .child(
                        settings_card(&tokens)
                            .flex_shrink_0()
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(summary_txt),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when(self.busy, |d| {
                                                d.child(
                                                    Button::new("ds-stop")
                                                        .danger()
                                                        .small()
                                                        .icon(IconName::Square)
                                                        .label(DataMsg::SearchBtnStop.get(locale))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.stop_search(cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("ds-go")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Search)
                                                    .label(DataMsg::SearchBtnStart.get(locale))
                                                    .loading(self.busy)
                                                    .disabled(self.selected_connection_id.is_none())
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.run_search(window, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::SearchLabelConnectionRequired.get(locale),
                                        conn_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelScopeSchemaOptional.get(locale),
                                        schema_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row().child(labeled_field(
                                    DataMsg::SearchLabelKeywordRequired.get(locale),
                                    Input::new(&self.keyword_input)
                                        .cleanable(true)
                                        .into_any_element(),
                                    None,
                                    &tokens,
                                )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::SearchLabelMaxTables.get(locale),
                                        Input::new(&self.max_tables_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelMaxRows.get(locale),
                                        Input::new(&self.max_rows_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelTimeBudget.get(locale),
                                        Input::new(&self.time_budget_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().flex_shrink_0().child(inline_feedback_banner(false, e, &tokens)))
                    })
                    .child(if let Some(resp) = &self.response {
                        let complete = resp.complete;
                        let stop_reason = resp.stop_reason.clone();
                        let hit_count = resp.hits.len();
                        let scanned_tables = resp.scanned_tables;
                        let total_tables = resp.total_tables;
                        let elapsed_ms = resp.elapsed_ms;
                        section_card(&tokens)
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .when(!complete, |d2| {
                                d2.child(div().flex_shrink_0().child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.warning,
                                    stop_reason.unwrap_or_else(|| {
                                        DataMsg::SearchIncompleteDefaultNotice
                                            .get(locale)
                                            .into()
                                    }),
                                )))
                            })
                            .child(div().flex_shrink_0().child(group_header(
                                i18n::format_search_results_heading(hit_count, locale),
                                None,
                                None,
                                &tokens,
                            )))
                            .child(if hit_count == 0 {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(PanelEmpty::render(
                                        IconName::Search,
                                        DataMsg::SearchNoHitsTitle.get(locale),
                                        Some(
                                            i18n::format_search_no_hits_subtitle(
                                                scanned_tables,
                                                total_tables,
                                                elapsed_ms,
                                                locale,
                                            )
                                            .into(),
                                        ),
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                let row_tokens = tokens.clone();
                                let drill_schema_base = drill_schema.clone();
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(
                                        uniform_list(
                                            "ds-hits-list",
                                            hit_count,
                                            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                                                let Some(resp) = &this.response else {
                                                    return Vec::new();
                                                };
                                                let mut items = Vec::with_capacity(range.len());
                                                for i in range {
                                                    let Some(hit) = resp.hits.get(i) else {
                                                        continue;
                                                    };
                                                    let sql = hit.drill_down_sql.clone();
                                                    let tbl_name_for_title = hit.table_name.clone();
                                                    let drill_schema_row =
                                                        drill_schema_base.clone();
                                                    let extra_cols = hit
                                                        .matched_columns
                                                        .len()
                                                        .saturating_sub(6);

                                                    items.push(
                                                        list_row(("ds-hit-row", i), false, &row_tokens)
                                                            .h(px(ROW_LIST_TWO_LINE + SPACE_SM))
                                                            .overflow_hidden()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .justify_center()
                                                                    .gap(px(SPACE_2XS))
                                                                    .min_w_0()
                                                                    .flex_1()
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(SPACE_SM))
                                                                            .min_w_0()
                                                                            .child(
                                                                                div()
                                                                                    .truncate()
                                                                                    .text_size(px(
                                                                                        FONT_MD,
                                                                                    ))
                                                                                    .font_weight(
                                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                                    )
                                                                                    .text_color(
                                                                                        ThemeTokens::color(
                                                                                            row_tokens.text,
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        hit.table_name
                                                                                            .clone(),
                                                                                    ),
                                                                            )
                                                                            .child(tinted_badge(
                                                                                i18n::format_search_hit_rows_pill(
                                                                                    hit.sample_rows
                                                                                        .len(),
                                                                                    locale,
                                                                                ),
                                                                                row_tokens.primary,
                                                                                &row_tokens,
                                                                            )),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(SPACE_XS))
                                                                            .overflow_hidden()
                                                                            .child(
                                                                                div()
                                                                                    .flex_shrink_0()
                                                                                    .text_size(px(
                                                                                        FONT_SM,
                                                                                    ))
                                                                                    .text_color(
                                                                                        ThemeTokens::color(
                                                                                            row_tokens
                                                                                                .text_secondary,
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        DataMsg::SearchMatchedColumnsLabel
                                                                                            .get(locale),
                                                                                    ),
                                                                            )
                                                                            .children(
                                                                                hit.matched_columns
                                                                                    .iter()
                                                                                    .take(6)
                                                                                    .map(|c| {
                                                                                        tinted_badge(
                                                                                            c.clone(),
                                                                                            row_tokens
                                                                                                .primary,
                                                                                            &row_tokens,
                                                                                        )
                                                                                    }),
                                                                            )
                                                                            .when(
                                                                                extra_cols > 0,
                                                                                |d2| {
                                                                                    d2.child(
                                                                                        neutral_badge(
                                                                                            format!(
                                                                                                "+{extra_cols}"
                                                                                            ),
                                                                                            &row_tokens,
                                                                                        ),
                                                                                    )
                                                                                },
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                Button::new(("ds-open-sql", i))
                                                                    .secondary()
                                                                    .small()
                                                                    .icon(IconName::FileCode)
                                                                    .label(
                                                                        DataMsg::SearchBtnDrillDown
                                                                            .get(locale),
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let loc = this
                                                                                .app_state
                                                                                .read(cx)
                                                                                .locale();
                                                                            send_sql_to_workbench(
                                                                                &this.app_state,
                                                                                drill_cid,
                                                                                drill_schema_row
                                                                                    .clone(),
                                                                                i18n::format_search_drill_tab_title(
                                                                                    &tbl_name_for_title,
                                                                                    loc,
                                                                                ),
                                                                                sql.clone(),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                            .into_any_element(),
                                                    );
                                                }
                                                items
                                            }),
                                        )
                                        .size_full()
                                        .track_scroll(&self.hits_scroll_handle),
                                    )
                                    .vertical_scrollbar(&self.hits_scroll_handle)
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(PanelEmpty::render(
                                IconName::Search,
                                DataMsg::SearchEmptyTitle.get(locale),
                                Some(DataMsg::SearchEmptySubtitle.get(locale).into()),
                                &tokens,
                            ))
                            .into_any_element()
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ConnectionProfile, Environment, SshTunnelSummary};

    fn conn(id: i64, db_type: DbType, default_schema: Option<&str>) -> ConnectionProfile {
        ConnectionProfile {
            id,
            name: format!("c-{id}"),
            db_type,
            jdbc_url: "jdbc:sqlite::memory:".into(),
            username: String::new(),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: vec![],
            default_schema: default_schema.map(Into::into),
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn f12_infers_default_snapshot_schema_without_hardcoding_public() {
        let mut state = AppState::new_noop();
        state.connections = vec![
            conn(1, DbType::Sqlite, None),
            conn(2, DbType::SqlServer, None),
            conn(3, DbType::MySql, Some("shop")),
            conn(4, DbType::PostgreSql, None),
        ];

        // SQLite with unloaded explorer catalog -> "main", not "public"
        state.active_connection_id = Some(1);
        assert_eq!(infer_default_snapshot_schema(&state), "main");

        // SQL Server with unloaded catalog -> "dbo"
        state.active_connection_id = Some(2);
        assert_eq!(infer_default_snapshot_schema(&state), "dbo");

        // Connection default_schema takes precedence over dialect fallback
        state.active_connection_id = Some(3);
        assert_eq!(infer_default_snapshot_schema(&state), "shop");

        // Explicit explorer_schema takes highest precedence
        state.active_connection_id = Some(4);
        assert_eq!(infer_default_snapshot_schema(&state), "public");
        state.explorer_schema = Some("analytics".into());
        assert_eq!(infer_default_snapshot_schema(&state), "analytics");
    }

    #[test]
    fn truncate_diff_value_preserves_short_text_and_caps_unicode_cleanly() {
        assert_eq!(truncate_diff_value("short", 10), "short");
        assert_eq!(truncate_diff_value("0123456789", 10), "0123456789");
        assert_eq!(
            truncate_diff_value("你好世界这是一段很长的字段值", 4),
            "你好世界…"
        );
    }

    #[test]
    fn schema_export_type_filter_items_dedupes_and_includes_all_and_zero_object_categories() {
        let cands = vec![
            ("orders".into(), "TABLE".into()),
            ("users".into(), "TABLE".into()),
            ("v_orders".into(), "VIEW".into()),
            ("trg_audit".into(), "TRIGGER".into()),
            ("pkg_billing".into(), "PACKAGE".into()),
        ];
        let items = SchemaExportPanelView::type_filter_items(&cands, Locale::ZhCn);
        // 1 (All) + 7 standard categories + 1 extra ("PACKAGE") = 9
        assert_eq!(items.len(), 9);
        assert_eq!(items[0].value, None);
        assert_eq!(items[0].label.as_ref(), "全部类型 (5)");
        assert_eq!(items[1].value.as_deref(), Some("TABLE"));
        assert_eq!(items[1].label.as_ref(), "TABLE (2)");
        assert_eq!(items[2].value.as_deref(), Some("VIEW"));
        assert_eq!(items[2].label.as_ref(), "VIEW (1)");
        // Zero-object standard categories remain visible with (0)
        assert_eq!(items[3].value.as_deref(), Some("MATERIALIZED VIEW"));
        assert_eq!(items[3].label.as_ref(), "MATERIALIZED VIEW (0)");
        assert_eq!(items[4].value.as_deref(), Some("FUNCTION"));
        assert_eq!(items[4].label.as_ref(), "FUNCTION (0)");
        assert_eq!(items[6].value.as_deref(), Some("TRIGGER"));
        assert_eq!(items[6].label.as_ref(), "TRIGGER (1)");
        assert_eq!(items[8].value.as_deref(), Some("PACKAGE"));
        assert_eq!(items[8].label.as_ref(), "PACKAGE (1)");

        let items_en = SchemaExportPanelView::type_filter_items(&cands, Locale::En);
        assert_eq!(items_en[0].label.as_ref(), "All Types (5)");
    }

    #[test]
    fn trimmed_opt_schema_normalizes_blank_and_preserves_target_schema() {
        assert_eq!(trimmed_opt_schema(""), None);
        assert_eq!(trimmed_opt_schema("   \t "), None);
        assert_eq!(
            trimmed_opt_schema("  analytics "),
            Some("analytics".to_string())
        );
    }

    #[test]
    fn data_search_schema_select_items_prepends_default_namespace() {
        let items = DataSearchPanelView::schema_select_items(
            &["public".into(), "sales".into()],
            Locale::ZhCn,
        );
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].value, None);
        assert_eq!(items[0].label.as_ref(), "默认 Schema（不限定）");
        assert_eq!(items[1].value.as_deref(), Some("public"));
        assert_eq!(items[2].value.as_deref(), Some("sales"));

        let items_en = DataSearchPanelView::schema_select_items(
            &["public".into(), "sales".into()],
            Locale::En,
        );
        assert_eq!(items_en[0].label.as_ref(), "Default schema (unscoped)");
    }

    #[test]
    fn scheduled_export_format_select_items_localize_across_all_locales() {
        for &loc in Locale::ALL {
            let items = ScheduledExportsPanelView::format_select_items(loc);
            assert_eq!(items.len(), EXPORT_FORMAT_OPTIONS.len());
            assert_eq!(items[0].value, ExportFormat::Csv);
            if loc == Locale::En {
                for item in &items {
                    assert!(
                        !zql_core::i18n::contains_cjk(item.label.as_ref()),
                        "English export format label contains CJK: {:?}",
                        item.label
                    );
                }
            }
        }
    }

    #[test]
    fn transfer_source_mode_and_conflict_select_items_are_trilingual_and_complete() {
        for &loc in Locale::ALL {
            let modes = build_transfer_source_mode_items(loc);
            assert_eq!(modes.len(), 2);
            assert!(!modes[0].value);
            assert!(modes[1].value);
            if loc == Locale::En {
                for m in &modes {
                    assert!(!zql_core::i18n::contains_cjk(m.label.as_ref()));
                }
            }
        }
        let conflicts = build_transfer_conflict_items();
        assert_eq!(conflicts.len(), 3);
        assert_eq!(conflicts[0].value, ImportConflictMode::Insert);
        assert_eq!(conflicts[1].value, ImportConflictMode::Skip);
        assert_eq!(conflicts[2].value, ImportConflictMode::Upsert);
    }
}
