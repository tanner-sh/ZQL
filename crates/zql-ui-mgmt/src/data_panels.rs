use crate::runtime::{
    delete_scheduled_query, delete_schema_snapshot, delete_snapshot_target,
    ensure_production_confirmation, list_scheduled_queries, list_scheduled_query_runs,
    list_snapshot_targets, request_confirmation, run_on_tokio, update_weak,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::str::FromStr;
use zql_core::{DbType, ErrorCode, ExportFormat, ImportConflictMode, StatusKind, WorkspaceStatus};
use zql_engine::TableRelationsView;
use zql_ops::{
    AppServices, DataDiffRequest, DataDiffResponse, DataSearchRequest, DataSearchResponse,
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult,
    ScheduledQueryCreateRequest, SchemaDiffOptions, SchemaDiffRequest, SchemaDiffResponse,
    SchemaDriftResponse, SchemaExportResponse, preview_cron_schedule,
};
use zql_store::{
    ScheduledQueryRecord, ScheduledQueryRunRecord, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SqlFileExecutionRecord,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, FONT_MD, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens,
    WorkbenchEvent, pill_badge,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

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

fn conn_picker_row<V: 'static>(
    id_prefix: &'static str,
    label: &'static str,
    selected_id: Option<i64>,
    connections: &[zql_core::ConnectionProfile],
    tokens: &ThemeTokens,
    on_pick: impl Fn(i64, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .flex_wrap()
        .child(
            div()
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(label),
        )
        .children(connections.iter().map(|c| {
            let cid = c.id;
            let active = selected_id == Some(cid);
            let cb = on_pick.clone();
            Button::new((id_prefix, cid as usize))
                .xsmall()
                .label(c.name.clone())
                .when(active, |b| b.secondary())
                .when(!active, |b| b.ghost())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cb(cid, this, window, cx);
                }))
        }))
}

// ---------------------------------------------------------------------------
// 1. Schema Diff Panel (`ManagementSection::SchemaDiff`)
// ---------------------------------------------------------------------------

pub struct SchemaDiffPanelView {
    services: Arc<AppServices>,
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
    _app_state_sub: Subscription,
}

impl SchemaDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            source_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("源 Schema（可选）")),
            target_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("目标 Schema（可选）")),
            include_drops: false,
            result: None,
            ddl_editor: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some("请选择源连接和目标连接。".into());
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

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .schema_diff
                    .compare_with_options(&req, &options)
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let script = resp.migration_script.clone();
                        this.ddl_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("sql")
                                .line_number(true)
                                .default_value(script)
                        }));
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
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let src_picker = conn_picker_row(
            "sd-src",
            "源连接：",
            self.source_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, _, cx| {
                this.source_conn_id = Some(id);
                cx.notify();
            },
            cx,
        );
        let dst_picker = conn_picker_row(
            "sd-dst",
            "目标连接：",
            self.target_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, _, cx| {
                this.target_conn_id = Some(id);
                cx.notify();
            },
            cx,
        );

        div()
            .id("sd-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(src_picker)
                            .child(dst_picker)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(Input::new(&self.source_schema_input).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.target_schema_input).xsmall())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .flex_wrap()
                                    .child(
                                        Button::new("sd-include-drops")
                                            .xsmall()
                                            .icon(if self.include_drops {
                                                IconName::CircleCheck
                                            } else {
                                                IconName::Square
                                            })
                                            .label("包含删表/删列语句 (include_drops，默认关闭)")
                                            .when(self.include_drops, |b| b.warning())
                                            .when(!self.include_drops, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.include_drops = !this.include_drops;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("sd-compare-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("开始结构对比")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.compare(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(tokens.danger, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(e),
                        )
                    })
                    .when_some(self.result.clone(), |d, res| {
                        let script = res.migration_script.clone();
                        let dst_cid = self.target_conn_id.unwrap_or(0);
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(pill_badge(format!("新增 {}", res.added_tables), tokens.success, tokens.surface_subtle))
                                        .child(pill_badge(format!("修改 {}", res.modified_tables), tokens.warning, tokens.surface_subtle))
                                        .child(pill_badge(format!("删除 {}", res.removed_tables), tokens.danger, tokens.surface_subtle))
                                        .child(pill_badge(format!("一致 {}", res.identical_tables), tokens.text_secondary, tokens.surface_subtle)),
                                )
                                .when(!script.trim().is_empty(), |d2| {
                                    d2.child(
                                        Button::new("sd-send-sql")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::FileCode)
                                            .label("发送到 SQL 工作台")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let sc = {
                                                    let v = this.target_schema_input.read(cx).value().trim().to_string();
                                                    if v.is_empty() { None } else { Some(v) }
                                                };
                                                send_sql_to_workbench(
                                                    &this.app_state,
                                                    dst_cid,
                                                    sc,
                                                    "结构差异迁移 DDL".into(),
                                                    script.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        )
                        .when(!res.warnings.is_empty(), |d2| {
                            d2.child(
                                div()
                                    .p(px(8.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.12))
                                    .border_1()
                                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.35))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(px(14.0))
                                                    .text_color(ThemeTokens::color(tokens.warning)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_XS))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child(format!(
                                                        "结构对比告警 ({})",
                                                        res.warnings.len()
                                                    )),
                                            ),
                                    )
                                    .children(res.warnings.iter().map(|w| {
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!("• {w}"))
                                    })),
                            )
                        })
                        .children(
                            res.items
                                .into_iter()
                                .filter(|i| i.status != "IDENTICAL")
                                .map(|item| {
                                    let (badge_fg, row_bg, rail_color) = match item.status.as_str() {
                                        "ADDED" | "ONLY_IN_SOURCE" => (
                                            tokens.success,
                                            tokens.diff_add_bg,
                                            tokens.success,
                                        ),
                                        "REMOVED" | "ONLY_IN_TARGET" => (
                                            tokens.danger,
                                            tokens.diff_del_bg,
                                            tokens.danger,
                                        ),
                                        _ => (
                                            tokens.warning,
                                            tokens.row_update_bg,
                                            tokens.warning,
                                        ),
                                    };
                                    div()
                                        .relative()
                                        .p(px(8.0))
                                        .pl(px(11.0))
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(ThemeTokens::color(row_bg))
                                        .border_1()
                                        .border_color(ThemeTokens::color_alpha(rail_color, 0.28))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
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
                                                .gap(px(6.0))
                                                .child(pill_badge(
                                                    item.status,
                                                    badge_fg,
                                                    tokens.surface,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(item.table_name),
                                                ),
                                        )
                                        .children(item.column_diffs.into_iter().chain(item.index_diffs).map(|diff| {
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                                .child(format!("• {diff}"))
                                        }))
                                }),
                        )
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(div().h(px(200.0)).child(Editor::new(&ed).h_full().bordered(true).readonly(true)))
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
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    label_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    keep_input: Entity<InputState>,
    last_connection_id: Option<i64>,
    last_auto_schema: String,
    snapshots: Vec<SchemaSnapshotRecord>,
    targets: Vec<SchemaSnapshotTargetRecord>,
    compare_baseline_id: Option<i64>,
    compare_target_id: Option<i64>,
    drift: Option<SchemaDriftResponse>,
    drift_target_id: Option<i64>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl SchemaSnapshotsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_connection_id, default_sc) = {
            let state = app_state.read(cx);
            (state.active_connection_id, infer_default_snapshot_schema(state))
        };
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Schema / 数据库名称")
                    .default_value(default_sc.clone())
            }),
            label_input: cx.new(|cx| InputState::new(window, cx).placeholder("快照标签（可选，如 v1.2 发布前）")),
            cron_input: cx.new(|cx| InputState::new(window, cx).placeholder("定时 Cron").default_value("0 3 * * *")),
            tz_input: cx.new(|cx| InputState::new(window, cx).placeholder("时区，如 Asia/Shanghai").default_value("Asia/Shanghai")),
            keep_input: cx.new(|cx| InputState::new(window, cx).placeholder("保留份数").default_value("30")),
            last_connection_id,
            last_auto_schema: default_sc,
            snapshots: Vec::new(),
            targets: Vec::new(),
            compare_baseline_id: None,
            compare_target_id: None,
            drift: None,
            drift_target_id: None,
            busy: false,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        self.snapshots = self
            .services
            .ops
            .snapshots
            .timeline(cid, None, 100)
            .unwrap_or_default();
        self.targets = list_snapshot_targets(&self.services.store, cid).unwrap_or_default();
        cx.notify();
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

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .snapshots
                    .capture(cid, &schema, label.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok((cap, _)) => {
                        this.status_msg = Some((
                            true,
                            if cap.deduplicated {
                                format!("结构未变化，已推进快照 #{} 最近观测时间 (last_seen_at)", cap.snapshot.id)
                            } else {
                                format!(
                                    "已捕获新快照 #{}（{} 张表）",
                                    cap.snapshot.id, cap.snapshot.table_count
                                )
                            },
                        ));
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_target(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let schema = self.schema_input.read(cx).value().trim().to_string();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = {
            let v = self.tz_input.read(cx).value().trim().to_string();
            if v.is_empty() { "Asia/Shanghai".to_string() } else { v }
        };
        let keep = self.keep_input.read(cx).value().trim().parse::<i32>().unwrap_or(30);
        match self.services.ops.snapshots.save_target(
            cid, &schema, &cron, &tz, true, keep, "desktop",
        ) {
            Ok(_) => {
                self.status_msg = Some((true, format!("已保存定时快照策略：{schema} ({cron} · {tz})")));
                self.reload(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn toggle_target_enabled(
        &mut self,
        target: &SchemaSnapshotTargetRecord,
        cx: &mut Context<Self>,
    ) {
        match self.services.ops.snapshots.save_target(
            target.connection_id,
            &target.schema_name,
            &target.cron,
            &target.schedule_zone,
            !target.enabled,
            target.keep_snapshots,
            "desktop",
        ) {
            Ok(updated) => {
                self.status_msg = Some((
                    true,
                    format!(
                        "已{}定时快照策略「{}」",
                        if updated.enabled { "启用" } else { "停用" },
                        updated.schema_name
                    ),
                ));
                self.reload(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn edit_target(
        &mut self,
        target: &SchemaSnapshotTargetRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.status_msg = Some((true, format!("已载入定时快照目标「{}」至上方表单，修改后保存即可更新", target.schema_name)));
        cx.notify();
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
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .snapshots
                    .drift_to(cid, baseline_id, target_id, "desktop")
                    .await
            })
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, cid, inferred) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.active_connection_id,
                infer_default_snapshot_schema(state),
            )
        };
        let conn_changed = cid != self.last_connection_id;
        if conn_changed || (!inferred.is_empty() && inferred != self.last_auto_schema) {
            let cur = self.schema_input.read(cx).value().trim().to_string();
            if conn_changed || cur.is_empty() || cur == self.last_auto_schema {
                let next_val = inferred.clone();
                self.schema_input
                    .update(cx, |st, cx| st.set_value(next_val, window, cx));
            }
            self.last_connection_id = cid;
            self.last_auto_schema = inferred;
            if conn_changed {
                self.reload(cx);
            }
        }
        div()
            .id("snap-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(150.0)).child(Input::new(&self.schema_input).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.label_input).xsmall()))
                                    .child(
                                        Button::new("snap-capture-btn")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Save)
                                            .label("手动捕获快照")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.capture(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(140.0)).child(Input::new(&self.cron_input).xsmall()))
                                    .child(div().w(px(140.0)).child(Input::new(&self.tz_input).xsmall()))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_XS))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                    .child("保留份数"),
                                            )
                                            .child(div().w(px(72.0)).child(Input::new(&self.keep_input).xsmall())),
                                    )
                                    .child(
                                        Button::new("snap-save-target")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Clock)
                                            .label("保存定时快照目标")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.save_target(cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    .when(!self.targets.is_empty(), |d| {
                        d.child(
                            div().flex().flex_wrap().gap(px(6.0)).children(self.targets.iter().map(|t| {
                                let tid = t.id;
                                let t_edit = t.clone();
                                let t_toggle = t.clone();
                                let enabled = t.enabled;
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color(tokens.surface_subtle))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_badge(
                                        if enabled { "启用" } else { "停用" },
                                        if enabled { tokens.success } else { tokens.text_muted },
                                        tokens.surface,
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!(
                                                "定时: {} ({} · {}) 保留{}",
                                                t.schema_name, t.cron, t.schedule_zone, t.keep_snapshots
                                            )),
                                    )
                                    .child(
                                        Button::new(("snap-ttoggle", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .label(if enabled { "停用" } else { "启用" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_target_enabled(&t_toggle, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("snap-tedit", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Pencil)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.edit_target(&t_edit, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("snap-tdel", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = delete_snapshot_target(&this.services.store, tid);
                                                this.reload(cx);
                                            })),
                                    )
                            })),
                        )
                    })
                    .when_some(self.drift.clone(), |d, dr| {
                        let cmp_title = match self.drift_target_id {
                            Some(tid) => format!(
                                "双快照对比（基线 #{} ↔ 目标 #{} · 新增 {} / 修改 {} / 删除 {} — 仅审计诊断）",
                                dr.baseline_id,
                                tid,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables
                            ),
                            None => format!(
                                "漂移对比（基线 #{} ↔ 实时库 · 新增 {} / 修改 {} / 删除 {} — 仅审计诊断，不生成回滚 DDL）",
                                dr.baseline_id,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables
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
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(tokens.primary, 0.08))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.35))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(cmp_title),
                                )
                                .children(changed_tables.into_iter().take(20).map(|t| {
                                    let (c, row_bg) = match t.status.as_str() {
                                        "ADDED" => (tokens.success, tokens.diff_add_bg),
                                        "REMOVED" => (tokens.danger, tokens.diff_del_bg),
                                        _ => (tokens.warning, tokens.row_update_bg),
                                    };
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color(row_bg))
                                        .border_l_2()
                                        .border_color(ThemeTokens::color(c))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(FONT_XS))
                                        .child(pill_badge(t.status, c, tokens.surface))
                                        .child(
                                            div()
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(t.table_name),
                                        )
                                }))
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(dr.audit_notice),
                                )
                                .children(dr.audit_events.into_iter().take(5).map(|ev| {
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!("[{}] {} — {}", ev.created_at, ev.action, ev.actor))
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(format!("去重快照时间线 ({})", self.snapshots.len())),
                            )
                            .when(self.compare_baseline_id.is_some() || self.compare_target_id.is_some(), |d| {
                                let a = self.compare_baseline_id;
                                let b = self.compare_target_id;
                                let ready = a.is_some() && b.is_some() && a != b;
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                                .child(format!(
                                                    "基线 A: {} · 目标 B: {}",
                                                    a.map(|id| format!("#{id}")).unwrap_or_else(|| "未选".into()),
                                                    b.map(|id| format!("#{id}")).unwrap_or_else(|| "未选".into()),
                                                )),
                                        )
                                        .when(ready, |d2| {
                                            let a_id = a.unwrap();
                                            let b_id = b.unwrap();
                                            d2.child(
                                                Button::new("snap-compare-ab")
                                                    .primary()
                                                    .xsmall()
                                                    .label("对比快照 A ↔ B")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.compare_drift(a_id, Some(b_id), window, cx);
                                                    })),
                                            )
                                        }),
                                )
                            }),
                    )
                    .children(self.snapshots.iter().map(|s| {
                        let sid = s.id;
                        let is_a = self.compare_baseline_id == Some(sid);
                        let is_b = self.compare_target_id == Some(sid);
                        div()
                            .p(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(if is_a || is_b {
                                tokens.primary
                            } else {
                                tokens.border_subtle
                            }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(pill_badge(format!("#{sid}"), tokens.primary, tokens.primary_soft))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!(
                                                        "{} · {} 张表 {}",
                                                        s.schema_name,
                                                        s.table_count,
                                                        s.label.as_deref().unwrap_or("")
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "首次捕获: {} · 最近观测: {} · SHA256: {}",
                                                s.captured_at,
                                                s.last_seen_at,
                                                &s.checksum_sha256[..s.checksum_sha256.len().min(12)]
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        Button::new(("snap-set-a", sid as usize))
                                            .xsmall()
                                            .label("基线 A")
                                            .when(is_a, |b| b.primary())
                                            .when(!is_a, |b| b.ghost())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.compare_baseline_id = if is_a { None } else { Some(sid) };
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("snap-set-b", sid as usize))
                                            .xsmall()
                                            .label("目标 B")
                                            .when(is_b, |b| b.primary())
                                            .when(!is_b, |b| b.ghost())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.compare_target_id = if is_b { None } else { Some(sid) };
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new(("snap-drift", sid as usize))
                                            .secondary()
                                            .xsmall()
                                            .label("与当前漂移")
                                            .loading(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.compare_drift(sid, None, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("snap-del", sid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .tooltip("删除此历史快照")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Err(e) = delete_schema_snapshot(&this.services.store, sid) {
                                                    this.status_msg = Some((false, e.message));
                                                } else {
                                                    if this.compare_baseline_id == Some(sid) {
                                                        this.compare_baseline_id = None;
                                                    }
                                                    if this.compare_target_id == Some(sid) {
                                                        this.compare_target_id = None;
                                                    }
                                                    this.status_msg = Some((true, format!("已删除历史快照 #{sid}")));
                                                }
                                                this.reload(cx);
                                            })),
                                    ),
                            )
                    })),
            )
    }
}

// ---------------------------------------------------------------------------
// 3. Data Diff Panel (`ManagementSection::DataDiff`)
// ---------------------------------------------------------------------------

pub struct DataDiffPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    include_delete: bool,
    kind_filter: Option<&'static str>,
    visible_limit: usize,
    result: Option<DataDiffResponse>,
    sync_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            src_schema: cx.new(|cx| InputState::new(window, cx).placeholder("源 Schema（可选）")),
            src_table: cx.new(|cx| InputState::new(window, cx).placeholder("源表名 *")),
            dst_schema: cx.new(|cx| InputState::new(window, cx).placeholder("目标 Schema（可选）")),
            dst_table: cx.new(|cx| InputState::new(window, cx).placeholder("目标表名 *")),
            include_delete: false,
            kind_filter: None,
            visible_limit: 150,
            result: None,
            sync_editor: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some("请选择源连接和目标连接。".into());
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
            self.error = Some("请填写源表名和目标表名。".into());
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

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.ops.data_diff.compare_data(&req).await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let sql = resp.sync_script.clone();
                        this.sync_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("sql")
                                .line_number(true)
                                .default_value(sql)
                        }));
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

impl Render for DataDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let src_picker = conn_picker_row(
            "dd-src",
            "源连接：",
            self.source_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, _, cx| {
                this.source_conn_id = Some(id);
                cx.notify();
            },
            cx,
        );
        let dst_picker = conn_picker_row(
            "dd-dst",
            "目标连接：",
            self.target_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, _, cx| {
                this.target_conn_id = Some(id);
                cx.notify();
            },
            cx,
        );

        div()
            .id("dd-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(src_picker)
                            .child(dst_picker)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(120.0)).child(Input::new(&self.src_schema).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.src_table).xsmall()))
                                    .child(div().w(px(120.0)).child(Input::new(&self.dst_schema).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.dst_table).xsmall())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        Button::new("dd-inc-del")
                                            .ghost()
                                            .xsmall()
                                            .icon(if self.include_delete {
                                                IconName::CircleCheck
                                            } else {
                                                IconName::Square
                                            })
                                            .label("同步脚本包含 DELETE 语句（默认关闭以防误删）")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.include_delete = !this.include_delete;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("dd-go")
                                            .primary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("执行主键哈希对比")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.compare(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(tokens.danger, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(e),
                        )
                    })
                    .when_some(self.result.clone(), |d, res| {
                        let script = res.sync_script.clone();
                        let dst_cid = self.target_conn_id.unwrap_or(0);
                        let filtered_changes: Vec<_> = res
                            .changes
                            .iter()
                            .filter(|ch| {
                                self.kind_filter
                                    .is_none_or(|f| ch.kind.eq_ignore_ascii_case(f))
                            })
                            .collect();
                        let total_filtered = filtered_changes.len();
                        let shown_changes: Vec<_> = filtered_changes
                            .into_iter()
                            .take(self.visible_limit)
                            .cloned()
                            .collect();
                        let compared_cols = res.compared_columns.clone();

                        let filter_pills = [
                            (None, format!("全部 ({})", res.changes.len())),
                            (Some("SOURCE_ONLY"), format!("仅源表 ({})", res.source_only_count)),
                            (Some("MODIFIED"), format!("差异行 ({})", res.modified_count)),
                            (Some("TARGET_ONLY"), format!("仅目标 ({})", res.target_only_count)),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (f_val, lbl))| {
                            let active = self.kind_filter == f_val;
                            Button::new(("dd-flt", ix))
                                .xsmall()
                                .label(lbl)
                                .when(active, |b| b.primary())
                                .when(!active, |b| b.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.kind_filter = f_val;
                                    this.visible_limit = 150;
                                    cx.notify();
                                }))
                        });

                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .flex_wrap()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .children(filter_pills)
                                        .child(pill_badge(
                                            format!("一致 {}", res.identical_count),
                                            tokens.text_secondary,
                                            tokens.surface_subtle,
                                        )),
                                )
                                .when(!script.trim().is_empty(), |d2| {
                                    d2.child(
                                        Button::new("dd-send-sql")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::FileCode)
                                            .label("发送同步脚本至 SQL 工作台")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                send_sql_to_workbench(
                                                    &this.app_state,
                                                    dst_cid,
                                                    None,
                                                    "数据差异同步脚本".into(),
                                                    script.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        )
                        .when(res.truncated, |d2| {
                            d2.child(
                                div()
                                    .p(px(10.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                                    .border_1()
                                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.45))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::TriangleAlert)
                                            .size(px(15.0))
                                            .text_color(ThemeTokens::color(tokens.warning)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(format!(
                                                "差异结果已截断 (truncated=true)：仅展示前 {} 条明细与同步语句，上方汇总计数仍为全量统计。",
                                                res.changes.len()
                                            )),
                                    ),
                            )
                        })
                        .when(!res.warnings.is_empty(), |d2| {
                            d2.child(
                                div()
                                    .p(px(8.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                                    .border_1()
                                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.30))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .children(res.warnings.iter().map(|w| {
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(format!("• {w}"))
                                    })),
                            )
                        })
                        .when(!res.skipped_columns.is_empty(), |d2| {
                            d2.child(
                                div()
                                    .p(px(8.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.12))
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child(format!("已跳过二进制/LOB 列：{}", res.skipped_columns.join(", "))),
                            )
                        })
                        .child(
                            // Row-by-row diff table
                            div()
                                .rounded(ThemeTokens::radius_md())
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border))
                                .bg(ThemeTokens::color(tokens.surface))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .bg(ThemeTokens::color(tokens.surface_subtle))
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border))
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .text_size(px(FONT_XS))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(div().w(px(96.0)).flex_shrink_0().child("差异状态"))
                                        .child(
                                            div()
                                                .w(px(180.0))
                                                .flex_shrink_0()
                                                .truncate()
                                                .child(format!("主键 ({})", res.key_columns.join(", "))),
                                        )
                                        .child(div().flex_1().min_w_0().child("逐列值对比（源值 → 目标值，变更列高亮）")),
                                )
                                .child(if shown_changes.is_empty() {
                                    div()
                                        .p(px(14.0))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child("当前筛选条件下无差异行")
                                        .into_any_element()
                                } else {
                                    div()
                                        .id("dd-changes-scroll")
                                        .max_h(px(300.0))
                                        .overflow_y_scrollbar()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .children(shown_changes.into_iter().map(|ch| {
                                                    let (badge_txt, badge_color) = match ch.kind.as_str() {
                                                        "SOURCE_ONLY" => ("仅源表", tokens.success),
                                                        "TARGET_ONLY" => ("仅目标", tokens.danger),
                                                        _ => ("已修改", tokens.warning),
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

                                                    let display_cols: Vec<String> = if ch.kind == "MODIFIED" && !ch.changed_columns.is_empty() {
                                                        ch.changed_columns.clone()
                                                    } else {
                                                        compared_cols.iter().take(12).cloned().collect()
                                                    };

                                                    div()
                                                        .px(px(10.0))
                                                        .py(px(6.0))
                                                        .border_b_1()
                                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                                        .flex()
                                                        .items_start()
                                                        .gap(px(10.0))
                                                        .child(
                                                            div()
                                                                .w(px(96.0))
                                                                .flex_shrink_0()
                                                                .child(pill_badge(
                                                                    badge_txt,
                                                                    badge_color,
                                                                    tokens.surface_subtle,
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .w(px(180.0))
                                                                .flex_shrink_0()
                                                                .text_size(px(FONT_XS))
                                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                                .text_color(ThemeTokens::color(tokens.text))
                                                                .truncate()
                                                                .child(pk_text),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .flex()
                                                                .flex_wrap()
                                                                .gap(px(6.0))
                                                                .children(display_cols.into_iter().map(|col| {
                                                                    let is_changed = changed_set.contains(&col.to_ascii_lowercase());
                                                                    let src_v = ch
                                                                        .source_values
                                                                        .as_ref()
                                                                        .and_then(|m| m.get(&col))
                                                                        .map(ToString::to_string);
                                                                    let dst_v = ch
                                                                        .target_values
                                                                        .as_ref()
                                                                        .and_then(|m| m.get(&col))
                                                                        .map(ToString::to_string);
                                                                    let val_summary = match (src_v, dst_v) {
                                                                        (Some(s), Some(t)) if is_changed => format!("{col}: {s} → {t}"),
                                                                        (Some(s), Some(_)) => format!("{col}: {s}"),
                                                                        (Some(s), None) => format!("{col}: {s} (仅源)"),
                                                                        (None, Some(t)) => format!("{col}: {t} (仅目标)"),
                                                                        (None, None) => format!("{col}: NULL"),
                                                                    };
                                                                    div()
                                                                        .px(px(6.0))
                                                                        .py(px(2.0))
                                                                        .rounded(ThemeTokens::radius_xs())
                                                                        .bg(if is_changed {
                                                                            ThemeTokens::color_alpha(tokens.warning, 0.16)
                                                                        } else {
                                                                            ThemeTokens::color(tokens.surface_subtle)
                                                                        })
                                                                        .border_1()
                                                                        .border_color(if is_changed {
                                                                            ThemeTokens::color_alpha(tokens.warning, 0.45)
                                                                        } else {
                                                                            ThemeTokens::color(tokens.border_subtle)
                                                                        })
                                                                        .text_size(px(FONT_XS))
                                                                        .text_color(ThemeTokens::color(if is_changed {
                                                                            tokens.warning
                                                                        } else {
                                                                            tokens.text_secondary
                                                                        }))
                                                                        .child(val_summary)
                                                                })),
                                                        )
                                                })),
                                        )
                                        .into_any_element()
                                })
                                .when(total_filtered > self.visible_limit, |d2| {
                                    d2.child(
                                        div()
                                            .p(px(6.0))
                                            .border_t_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .justify_center()
                                            .child(
                                                Button::new("dd-load-more-rows")
                                                    .ghost()
                                                    .xsmall()
                                                    .label(format!(
                                                        "显示更多差异行（当前 {} / {}）",
                                                        self.visible_limit, total_filtered
                                                    ))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.visible_limit += 150;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                }),
                        )
                    })
                    .when_some(self.sync_editor.clone(), |d, ed| {
                        d.child(div().h(px(210.0)).child(Editor::new(&ed).h_full().bordered(true).readonly(true)))
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 4. Schema Export Panel (`ManagementSection::SchemaExport`)
// ---------------------------------------------------------------------------

pub struct SchemaExportPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    search_input: Entity<InputState>,
    type_filter: Option<String>,
    candidates: Vec<(String, String)>, // (name, object_type)
    selected: HashSet<String>,
    result: Option<SchemaExportResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaExportPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_sc = app_state.read(cx).explorer_schema.clone().unwrap_or_default();
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤对象名...")
                .clean_on_escape()
        });
        let search_sub = cx.subscribe_in(&search_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("Schema 名称（留空默认）").default_value(default_sc)),
            search_input,
            type_filter: None,
            candidates: Vec::new(),
            selected: HashSet::new(),
            result: None,
            ddl_editor: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![search_sub, app_state_sub],
        };
        view.load_candidates(window, cx);
        view
    }

    fn load_candidates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let objs = run_on_tokio(async move {
                services
                    .engine
                    .metadata
                    .list_all_objects(cid, sc.as_deref())
                    .await
                    .unwrap_or_default()
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.candidates = objs
                    .into_iter()
                    .map(|o| (o.name, o.object_type.to_ascii_uppercase()))
                    .collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let sel: Option<Vec<String>> = if self.selected.is_empty() {
            None
        } else {
            Some(self.selected.iter().cloned().collect())
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .schema_export
                    .export_schema_ddl(cid, sc.as_deref(), sel.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let script = resp.script.clone();
                        this.status_msg = Some((
                            true,
                            format!(
                                "已按外键拓扑序导出 {} 个对象（循环依赖组 {}）",
                                resp.items.len(),
                                resp.cycles.len()
                            ),
                        ));
                        this.ddl_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("sql")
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
        let tokens = self.app_state.read(cx).tokens();
        div()
            .id("se-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(180.0)).child(Input::new(&self.schema_input).xsmall()))
                            .child(
                                Button::new("se-load-cands")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .label("加载对象")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_candidates(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("se-export-btn")
                                    .primary()
                                    .xsmall()
                                    .icon(IconName::Download)
                                    .label("生成拓扑序 DDL")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_export(window, cx);
                                    })),
                            ),
                    )
                    .when(!self.candidates.is_empty(), |d| {
                        let kw = self.search_input.read(cx).value().trim().to_ascii_lowercase();
                        let mut available_types: Vec<String> = self
                            .candidates
                            .iter()
                            .map(|(_, ty)| ty.clone())
                            .collect();
                        available_types.sort();
                        available_types.dedup();

                        let filtered: Vec<(String, String)> = self
                            .candidates
                            .iter()
                            .filter(|(name, ty)| {
                                let kw_ok = kw.is_empty() || name.to_ascii_lowercase().contains(&kw);
                                let ty_ok = self
                                    .type_filter
                                    .as_ref()
                                    .is_none_or(|f| ty.eq_ignore_ascii_case(f));
                                kw_ok && ty_ok
                            })
                            .cloned()
                            .collect();
                        let filtered_names_all: Vec<String> =
                            filtered.iter().map(|(n, _)| n.clone()).collect();
                        let filtered_count = filtered.len();
                        let total_count = self.candidates.len();
                        let sel_count = self.selected.len();

                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(div().w(px(180.0)).child(Input::new(&self.search_input).xsmall().cleanable(true)))
                                                .child(
                                                    Button::new("se-ty-all")
                                                        .xsmall()
                                                        .label(format!("全部 ({total_count})"))
                                                        .when(self.type_filter.is_none(), |b| b.secondary())
                                                        .when(self.type_filter.is_some(), |b| b.ghost())
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.type_filter = None;
                                                            cx.notify();
                                                        })),
                                                )
                                                .children(available_types.into_iter().enumerate().map(|(i, ty)| {
                                                    let active = self.type_filter.as_deref() == Some(ty.as_str());
                                                    let ty_click = ty.clone();
                                                    Button::new(("se-ty", i))
                                                        .xsmall()
                                                        .label(ty)
                                                        .when(active, |b| b.secondary())
                                                        .when(!active, |b| b.ghost())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.type_filter = Some(ty_click.clone());
                                                            cx.notify();
                                                        }))
                                                })),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                                        .child(format!("已选 {sel_count} / 匹配 {filtered_count}")),
                                                )
                                                .child(
                                                    Button::new("se-sel-all")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("全选当前")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            for n in &filtered_names_all {
                                                                this.selected.insert(n.clone());
                                                            }
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("se-sel-clear")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("清空选择")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected.clear();
                                                            cx.notify();
                                                        })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("se-candidates-scroll")
                                        .max_h(px(180.0))
                                        .overflow_y_scrollbar()
                                        .child(div().flex().flex_wrap().gap(px(4.0)).children(
                                            filtered.into_iter().enumerate().map(|(i, (name, ty))| {
                                                let nm = name.clone();
                                                let sel = self.selected.contains(&name);
                                                Button::new(("se-obj", i))
                                                    .xsmall()
                                                    .label(format!("{name} ({ty})"))
                                                    .when(sel, |b| b.secondary())
                                                    .when(!sel, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if !this.selected.remove(&nm) {
                                                            this.selected.insert(nm.clone());
                                                        }
                                                        cx.notify();
                                                    }))
                                            }),
                                        )),
                                ),
                        )
                    })
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    .when_some(self.result.clone(), |d, res| {
                        let script = res.script.clone();
                        let script_save = script.clone();
                        let cid = self.app_state.read(cx).active_connection_id.unwrap_or(0);
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    Button::new("se-open-sql")
                                        .secondary()
                                        .xsmall()
                                        .icon(IconName::FileCode)
                                        .label("在 SQL 工作台打开")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            send_sql_to_workbench(
                                                &this.app_state,
                                                cid,
                                                None,
                                                "Schema 批量导出 DDL".into(),
                                                script.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("se-save-file")
                                        .secondary()
                                        .xsmall()
                                        .icon(IconName::Download)
                                        .label("另存为 .sql 文件…")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let data = script_save.clone();
                                            let sc_name = this.schema_input.read(cx).value().trim().to_string();
                                            let suggested = if sc_name.is_empty() {
                                                "schema-export.sql".to_string()
                                            } else {
                                                format!("{sc_name}-schema.sql")
                                            };
                                            let default_dir = std::env::var("HOME")
                                                .map(|h| PathBuf::from(h).join("Downloads"))
                                                .unwrap_or_else(|_| std::env::temp_dir());
                                            let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
                                            let weak = cx.entity().downgrade();
                                            cx.spawn_in(window, async move |_, cx| {
                                                let Ok(Ok(Some(path))) = rx.await else {
                                                    return;
                                                };
                                                let res = run_on_tokio(async move {
                                                    if let Some(parent) = path.parent() {
                                                        let _ = tokio::fs::create_dir_all(parent).await;
                                                    }
                                                    tokio::fs::write(&path, data).await.map(|_| path)
                                                })
                                                .await;
                                                update_weak(&weak, cx, |this, _, cx| {
                                                    match res {
                                                        Ok(p) => this.status_msg = Some((true, format!("已保存至 {}", p.display()))),
                                                        Err(e) => this.status_msg = Some((false, e.to_string())),
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .detach();
                                        })),
                                ),
                        )
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(div().h(px(240.0)).child(Editor::new(&ed).h_full().bordered(true).readonly(true)))
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 5. Scheduled Exports Panel (`ManagementSection::ScheduledExports`)
// ---------------------------------------------------------------------------

pub struct ScheduledExportsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    editing_task_id: Option<i64>,
    task_enabled: bool,
    name_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    cron_preview: Vec<String>,
    sql_editor: Entity<EditorState>,
    format: ExportFormat,
    tasks: Vec<ScheduledQueryRecord>,
    runs: Vec<ScheduledQueryRunRecord>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl ScheduledExportsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            editing_task_id: None,
            task_enabled: true,
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("定时导出任务名称")),
            cron_input: cx.new(|cx| InputState::new(window, cx).placeholder("Cron 表达式").default_value("0 8 * * *")),
            tz_input: cx.new(|cx| InputState::new(window, cx).placeholder("时区，如 Asia/Shanghai / UTC").default_value("Asia/Shanghai")),
            cron_preview: Vec::new(),
            sql_editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
                    .default_value("SELECT * FROM users LIMIT 1000")
            }),
            format: ExportFormat::Csv,
            tasks: Vec::new(),
            runs: Vec::new(),
            busy: false,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let cid = self.app_state.read(cx).active_connection_id;
        self.tasks = list_scheduled_queries(&self.services.store, cid).unwrap_or_default();
        self.runs = list_scheduled_query_runs(&self.services.store, None, 50).unwrap_or_default();
        cx.notify();
    }

    fn preview_cron(&mut self, cx: &mut Context<Self>) {
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = self.tz_input.read(cx).value().trim().to_string();
        match preview_cron_schedule(&cron, (!tz.is_empty()).then_some(tz.as_str()), 5) {
            Ok(runs) => {
                self.cron_preview = runs;
                self.status_msg = Some((true, "Cron 表达式有效，已计算最近 5 次触发时间".into()));
            }
            Err(e) => {
                self.cron_preview.clear();
                self.status_msg = Some((false, e.message));
            }
        }
        cx.notify();
    }

    fn begin_edit_task(
        &mut self,
        task: &ScheduledQueryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.format = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        self.name_input
            .update(cx, |i, cx| i.set_value(task.name.clone(), window, cx));
        self.cron_input
            .update(cx, |i, cx| i.set_value(task.cron.clone(), window, cx));
        self.tz_input.update(cx, |i, cx| {
            i.set_value(task.schedule_zone.clone(), window, cx);
        });
        self.sql_editor
            .update(cx, |e, cx| e.set_value(task.sql_text.clone(), window, cx));
        self.status_msg = Some((true, format!("正在编辑定时导出「{}」", task.name)));
        cx.notify();
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_task_id = None;
        self.task_enabled = true;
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
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(task.connection_id)
            .cloned();
        let next_enabled = !task.enabled;
        let fmt = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("{}定时导出任务 ({})", if next_enabled { "启用" } else { "停用" }, task.name),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };
            let tid = task.id;
            let res = run_on_tokio(async move {
                services.ops.scheduled_query.save(
                    Some(tid),
                    &ScheduledQueryCreateRequest {
                        connection_id: task.connection_id,
                        name: task.name,
                        sql_text: task.sql_text,
                        export_format: fmt,
                        cron: task.cron,
                        schedule_zone: Some(task.schedule_zone),
                        enabled: next_enabled,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    },
                )
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            format!(
                                "已{}定时导出「{}」",
                                if rec.enabled { "启用" } else { "停用" },
                                rec.name
                            ),
                        ));
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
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
            self.status_msg = Some((false, "任务名称和只读 SELECT 语句不能为空。".into()));
            cx.notify();
            return;
        }
        if let Err(e) = preview_cron_schedule(&cron, Some(&tz), 1) {
            self.status_msg = Some((false, e.message));
            cx.notify();
            return;
        }
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();
        let format = self.format;
        let editing_id = self.editing_task_id;
        let enabled = self.task_enabled;
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!(
                    "{}定时导出任务 ({name})",
                    if editing_id.is_some() { "更新" } else { "创建" }
                ),
                Some("生产环境定时导出需在保存时完成名称确认。".into()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };

            let res = run_on_tokio(async move {
                services.ops.scheduled_query.save(
                    editing_id,
                    &ScheduledQueryCreateRequest {
                        connection_id: cid,
                        name,
                        sql_text,
                        export_format: format,
                        cron,
                        schedule_zone: Some(tz),
                        enabled,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    },
                )
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                match res {
                    Ok(rec) => {
                        let verb = if editing_id.is_some() { "已更新" } else { "已创建" };
                        this.status_msg = Some((true, format!("{verb}定时导出「{}」", rec.name)));
                        this.reset_form(window, cx);
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_now(&mut self, task: ScheduledQueryRecord, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services.ops.scheduled_query.run_now(&task, "desktop").await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(run) => {
                        this.status_msg = Some((
                            run.status == "SUCCESS",
                            format!(
                                "导出完成：{}（{}）",
                                run.file_path.as_deref().unwrap_or("-"),
                                run.status
                            ),
                        ));
                        this.reload(cx);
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
        let tokens = self.app_state.read(cx).tokens();
        let fmts = [
            ExportFormat::Csv,
            ExportFormat::Json,
            ExportFormat::Sql,
            ExportFormat::Xml,
            ExportFormat::Markdown,
            ExportFormat::Xlsx,
        ];
        div()
            .id("sq-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(Input::new(&self.name_input).xsmall()))
                                    .child(div().w(px(130.0)).child(Input::new(&self.cron_input).xsmall()))
                                    .child(div().w(px(140.0)).child(Input::new(&self.tz_input).xsmall()))
                                    .child(
                                        Button::new("sq-cron-preview")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Clock)
                                            .label("Cron 预览")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.preview_cron(cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("常用时区："),
                                    )
                                    .children(
                                        ["Asia/Shanghai", "UTC", "Asia/Tokyo", "America/New_York", "Europe/London"]
                                            .into_iter()
                                            .enumerate()
                                            .map(|(i, tz)| {
                                                let cur_tz = self.tz_input.read(cx).value().trim().to_string();
                                                let active = cur_tz == tz;
                                                Button::new(("sq-tz", i))
                                                    .xsmall()
                                                    .label(tz)
                                                    .when(active, |b| b.secondary())
                                                    .when(!active, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.tz_input.update(cx, |inp, cx| {
                                                            inp.set_value(tz, window, cx);
                                                        });
                                                        cx.notify();
                                                    }))
                                            }),
                                    ),
                            )
                            .when(!self.cron_preview.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!("最近触发：{}", self.cron_preview.join("  |  "))),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().flex().gap(px(4.0)).children(fmts.into_iter().enumerate().map(
                                        |(i, f)| {
                                            let active = self.format == f;
                                            Button::new(("sq-fmt", i))
                                                .xsmall()
                                                .label(f.extension().to_uppercase())
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.format = f;
                                                    cx.notify();
                                                }))
                                        },
                                    )))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when(self.editing_task_id.is_some(), |d| {
                                                d.child(
                                                    Button::new("sq-cancel-edit")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("取消编辑")
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.reset_form(window, cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("sq-create")
                                                    .primary()
                                                    .xsmall()
                                                    .icon(if self.editing_task_id.is_some() {
                                                        IconName::Save
                                                    } else {
                                                        IconName::Plus
                                                    })
                                                    .label(if self.editing_task_id.is_some() {
                                                        "更新定时导出"
                                                    } else {
                                                        "创建定时导出"
                                                    })
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.save_task(window, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(div().h(px(90.0)).child(Editor::new(&self.sql_editor).h_full().bordered(true))),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    .children(self.tasks.iter().map(|t| {
                        let tid = t.id;
                        let task_run = t.clone();
                        let task_edit = t.clone();
                        let task_toggle = t.clone();
                        let enabled = t.enabled;
                        div()
                            .p(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(t.name.clone()),
                                            )
                                            .child(pill_badge(
                                                if enabled { "已启用" } else { "已停用" },
                                                if enabled { tokens.success } else { tokens.text_muted },
                                                tokens.surface,
                                            ))
                                            .child(pill_badge(t.export_format.to_uppercase(), tokens.primary, tokens.primary_soft)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "Cron: {} ({}) · 上次: {}",
                                                t.cron,
                                                t.schedule_zone,
                                                t.last_status.as_deref().unwrap_or("未运行")
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        Button::new(("sq-toggle", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .label(if enabled { "停用" } else { "启用" })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.toggle_task_enabled(task_toggle.clone(), window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("sq-edit", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Pencil)
                                            .label("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.begin_edit_task(&task_edit, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("sq-run", tid as usize))
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Play)
                                            .label("立即执行")
                                            .loading(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.run_now(task_run.clone(), window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("sq-del", tid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = delete_scheduled_query(&this.services.store, tid);
                                                this.reload(cx);
                                            })),
                                    ),
                            )
                    }))
                    .when(!self.runs.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(format!("最近导出记录 ({}，单任务自动保留最近 30 份)", self.runs.len())),
                        )
                        .children(self.runs.iter().take(15).map(|r| {
                            let fp = r.file_path.clone().unwrap_or_default();
                            let has_file = !fp.is_empty();
                            let fp_copy = fp.clone();
                            let fp_open = fp.clone();
                            let fp_save = fp.clone();
                            let fname_save = r
                                .file_name
                                .clone()
                                .unwrap_or_else(|| "scheduled-export.dat".into());
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "{} · {} · {} B · {}",
                                            r.task_name,
                                            r.status,
                                            r.file_size.unwrap_or(0),
                                            fp
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .flex_shrink_0()
                                        .when(has_file, |d2| {
                                            d2.child(
                                                Button::new(("sqr-open", r.id as usize))
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::ExternalLink)
                                                    .label("打开文件")
                                                    .on_click(move |_, _, cx| {
                                                        cx.open_with_system(&PathBuf::from(&fp_open));
                                                    }),
                                            )
                                            .child(
                                                Button::new(("sqr-save", r.id as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Download)
                                                    .label("下载另存")
                                                    .on_click(cx.listener(move |_this, _, window, cx| {
                                                        let src = PathBuf::from(&fp_save);
                                                        let default_dir = std::env::var("HOME")
                                                            .map(|h| PathBuf::from(h).join("Downloads"))
                                                            .unwrap_or_else(|_| std::env::temp_dir());
                                                        let rx = cx.prompt_for_new_path(&default_dir, Some(&fname_save));
                                                        let weak = cx.entity().downgrade();
                                                        cx.spawn_in(window, async move |_, cx| {
                                                            let Ok(Ok(Some(dst))) = rx.await else {
                                                                return;
                                                            };
                                                            let res = run_on_tokio(async move {
                                                                tokio::fs::copy(&src, &dst).await.map(|_| dst)
                                                            })
                                                            .await;
                                                            update_weak(&weak, cx, |this, _, cx| {
                                                                match res {
                                                                    Ok(p) => this.status_msg = Some((true, format!("已下载保存至 {}", p.display()))),
                                                                    Err(e) => this.status_msg = Some((false, format!("保存失败：{e}"))),
                                                                }
                                                                cx.notify();
                                                            });
                                                        })
                                                        .detach();
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new(("sqr-cp", r.id as usize))
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Copy)
                                                .on_click(move |_, _, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(fp_copy.clone()));
                                                }),
                                        ),
                                )
                        }))
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 6. Data Transfer Panel (`ManagementSection::DataTransfer`)
// ---------------------------------------------------------------------------

pub struct DataTransferPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    use_sql_source: bool,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    src_sql: Entity<EditorState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    src_schemas: Vec<String>,
    src_tables: Vec<String>,
    dst_schemas: Vec<String>,
    dst_tables: Vec<String>,
    conflict_mode: ImportConflictMode,
    prepared_task: Option<DataTransferPreparedTask>,
    execution_result: Option<SqlFileExecutionRecord>,
    result: Option<DataTransferResult>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataTransferPanelView {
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
            source_conn_id: active,
            target_conn_id: active,
            use_sql_source: false,
            src_schema: cx.new(|cx| InputState::new(window, cx).placeholder("源 Schema（可选）")),
            src_table: cx.new(|cx| InputState::new(window, cx).placeholder("源表名")),
            src_sql: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
                    .default_value("SELECT * FROM source_table")
            }),
            dst_schema: cx.new(|cx| InputState::new(window, cx).placeholder("目标 Schema（可选）")),
            dst_table: cx.new(|cx| InputState::new(window, cx).placeholder("目标表名 *")),
            src_schemas: Vec::new(),
            src_tables: Vec::new(),
            dst_schemas: Vec::new(),
            dst_tables: Vec::new(),
            conflict_mode: ImportConflictMode::Insert,
            prepared_task: None,
            execution_result: None,
            result: None,
            busy: false,
            error: None,
            _app_state_sub,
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
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let (schemas, tables) = run_on_tokio(async move {
                let schemas = services
                    .engine
                    .metadata
                    .list_namespaces(conn_id)
                    .await
                    .unwrap_or_default();
                let eff_sc = schema
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| schemas.first().cloned());
                let objs = services
                    .engine
                    .metadata
                    .list_all_objects(conn_id, eff_sc.as_deref())
                    .await
                    .unwrap_or_default();
                let tables = objs
                    .into_iter()
                    .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE") || o.object_type.eq_ignore_ascii_case("VIEW"))
                    .map(|o| o.name)
                    .collect::<Vec<_>>();
                (schemas, tables)
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                if is_source && this.source_conn_id == Some(conn_id) {
                    this.src_schemas = schemas;
                    this.src_tables = tables;
                } else if !is_source && this.target_conn_id == Some(conn_id) {
                    this.dst_schemas = schemas;
                    this.dst_tables = tables;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_request(&self, cx: &Context<Self>) -> Result<DataTransferRequest, String> {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            return Err("请选择源连接和目标连接。".into());
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let dst_table = self.dst_table.read(cx).value().trim().to_string();
        if dst_table.is_empty() {
            return Err("目标表名不能为空。".into());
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

    /// Stage 1 of two-stage streaming transfer: stream source rows into a staged target `.sql`
    /// script on disk (`READY` `SqlFileExecution`) so user can inspect metadata before Stage 2.
    fn prepare_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let src_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.source_connection_id)
            .cloned();
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.target_connection_id)
            .cloned();

        self.busy = true;
        self.error = None;
        self.prepared_task = None;
        self.execution_result = None;
        self.result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        let dst_table = req.target_table.clone();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                "跨连接数据传输（准备脚本 — 读取生产源库）".to_string(),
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
                format!("跨连接数据传输（准备脚本 → {dst_table}）"),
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

            let res = run_on_tokio(async move {
                services.ops.data_transfer.prepare_transfer(&req).await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(prep) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: format!(
                                        "传输脚本已准备就绪（任务 #{}，暂存 {} 行），可确认后启动后台执行",
                                        prep.execution.id, prep.rows_staged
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

    /// Stage 2 of two-stage streaming transfer: execute the staged `READY` SQL file task via
    /// `SqlFileExecutionService::execute_existing`, reusing progress tracking and cancellation.
    fn execute_prepared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prep) = self.prepared_task.clone() else {
            return;
        };
        let exec_id = prep.execution.id;
        let dst_conn_id = prep.execution.connection_id;
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(dst_conn_id)
            .cloned();
        let dst_name = dst_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("conn#{dst_conn_id}"));

        self.busy = true;
        self.error = None;
        self.execution_result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                dst_profile,
                format!("执行跨连接传输脚本（任务 #{exec_id}）"),
                Some(format!("即将流式执行已落盘传输脚本 {}。", prep.execution.file_name)),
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

            let svc_first = services.clone();
            let prod_first = prod_confirm.clone();
            let first_res = run_on_tokio(async move {
                svc_first
                    .ops
                    .sql_file
                    .execute_existing(exec_id, prod_first.as_deref(), false, Some("desktop"))
                    .await
            })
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
                        run_on_tokio(async move {
                            services
                                .ops
                                .sql_file
                                .execute_existing(
                                    exec_id,
                                    prod_confirm.as_deref(),
                                    true,
                                    Some("desktop"),
                                )
                                .await
                        })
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
                                    text: format!(
                                        "两阶段传输任务 #{} 完成（{}）：已执行 {} 条语句",
                                        rec.id, rec.status, rec.statement_done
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
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let src_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.source_connection_id)
            .cloned();
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.target_connection_id)
            .cloned();
        let dst_table = req.target_table.clone();

        self.busy = true;
        self.error = None;
        self.result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                "跨连接数据传输（读取生产源库）".to_string(),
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
                format!("跨连接数据传输 → {dst_table}"),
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

            let res = run_on_tokio(async move {
                services.ops.data_transfer.transfer(&req).await
            })
            .await;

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
        let (tokens, connections, active_transfer) = {
            let st = self.app_state.read(cx);
            let active_op = st
                .active_operations
                .tasks
                .iter()
                .find(|t| {
                    t.kind == "DATA_TRANSFER"
                        || prepared_op_id
                            .as_deref()
                            .is_some_and(|op| t.task_id == op)
                })
                .cloned();
            (st.tokens(), st.connections.clone(), active_op)
        };
        let src_picker = conn_picker_row(
            "dt-src",
            "源连接：",
            self.source_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, window, cx| {
                this.source_conn_id = Some(id);
                this.load_metadata(true, id, None, window, cx);
                cx.notify();
            },
            cx,
        );
        let dst_picker = conn_picker_row(
            "dt-dst",
            "目标连接：",
            self.target_conn_id,
            &connections,
            &tokens,
            |id, this: &mut Self, window, cx| {
                this.target_conn_id = Some(id);
                this.load_metadata(false, id, None, window, cx);
                cx.notify();
            },
            cx,
        );

        let src_schemas_menu = self.src_schemas.clone();
        let src_tables_menu = self.src_tables.clone();
        let dst_schemas_menu = self.dst_schemas.clone();
        let dst_tables_menu = self.dst_tables.clone();
        let ent_src_sc = cx.entity().clone();
        let ent_src_tbl = cx.entity().clone();
        let ent_dst_sc = cx.entity().clone();
        let ent_dst_tbl = cx.entity().clone();
        let src_cid_opt = self.source_conn_id;
        let dst_cid_opt = self.target_conn_id;

        div()
            .id("dt-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(src_picker)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("dt-mode-tbl")
                                            .xsmall()
                                            .label("源表直传")
                                            .when(!self.use_sql_source, |b| b.secondary())
                                            .when(self.use_sql_source, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_sql_source = false;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("dt-mode-sql")
                                            .xsmall()
                                            .label("自定义 SELECT 查询")
                                            .when(self.use_sql_source, |b| b.secondary())
                                            .when(!self.use_sql_source, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.use_sql_source = true;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(!self.use_sql_source, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(div().w(px(120.0)).child(Input::new(&self.src_schema).xsmall()))
                                        .child(
                                            Button::new("dt-src-sc-pick")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::ChevronDown)
                                                .tooltip("选择源 Schema")
                                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                                    menu = menu.min_w(px(160.0)).max_h(px(260.0)).scrollable(true);
                                                    if src_schemas_menu.is_empty() {
                                                        menu = menu.item(PopupMenuItem::new("暂无 Schema").disabled(true));
                                                    } else {
                                                        for sc in &src_schemas_menu {
                                                            let sc_v = sc.clone();
                                                            let ent = ent_src_sc.clone();
                                                            menu = menu.item(PopupMenuItem::new(sc.clone()).on_click(move |_, window, cx| {
                                                                ent.update(cx, |this, cx| {
                                                                    this.src_schema.update(cx, |i, cx| i.set_value(sc_v.clone(), window, cx));
                                                                    if let Some(cid) = src_cid_opt {
                                                                        this.load_metadata(true, cid, Some(sc_v.clone()), window, cx);
                                                                    }
                                                                });
                                                            }));
                                                        }
                                                    }
                                                    menu
                                                }),
                                        )
                                        .child(div().flex_1().child(Input::new(&self.src_table).xsmall()))
                                        .child(
                                            Button::new("dt-src-tbl-pick")
                                                .secondary()
                                                .xsmall()
                                                .label("选表")
                                                .dropdown_caret(true)
                                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                                    menu = menu.min_w(px(200.0)).max_h(px(300.0)).scrollable(true);
                                                    if src_tables_menu.is_empty() {
                                                        menu = menu.item(PopupMenuItem::new("暂无可选表").disabled(true));
                                                    } else {
                                                        for tbl in &src_tables_menu {
                                                            let tbl_v = tbl.clone();
                                                            let ent = ent_src_tbl.clone();
                                                            menu = menu.item(PopupMenuItem::new(tbl.clone()).on_click(move |_, window, cx| {
                                                                ent.update(cx, |this, cx| {
                                                                    this.src_table.update(cx, |i, cx| i.set_value(tbl_v.clone(), window, cx));
                                                                });
                                                            }));
                                                        }
                                                    }
                                                    menu
                                                }),
                                        ),
                                )
                            })
                            .when(self.use_sql_source, |d| {
                                d.child(div().h(px(90.0)).child(Editor::new(&self.src_sql).h_full().bordered(true)))
                            })
                            .child(dst_picker)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_wrap()
                                    .child(div().w(px(120.0)).child(Input::new(&self.dst_schema).xsmall()))
                                    .child(
                                        Button::new("dt-dst-sc-pick")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::ChevronDown)
                                            .tooltip("选择目标 Schema")
                                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                                menu = menu.min_w(px(160.0)).max_h(px(260.0)).scrollable(true);
                                                if dst_schemas_menu.is_empty() {
                                                    menu = menu.item(PopupMenuItem::new("暂无 Schema").disabled(true));
                                                } else {
                                                    for sc in &dst_schemas_menu {
                                                        let sc_v = sc.clone();
                                                        let ent = ent_dst_sc.clone();
                                                        menu = menu.item(PopupMenuItem::new(sc.clone()).on_click(move |_, window, cx| {
                                                            ent.update(cx, |this, cx| {
                                                                this.dst_schema.update(cx, |i, cx| i.set_value(sc_v.clone(), window, cx));
                                                                if let Some(cid) = dst_cid_opt {
                                                                    this.load_metadata(false, cid, Some(sc_v.clone()), window, cx);
                                                                }
                                                            });
                                                        }));
                                                    }
                                                }
                                                menu
                                            }),
                                    )
                                    .child(div().flex_1().min_w(px(140.0)).child(Input::new(&self.dst_table).xsmall()))
                                    .child(
                                        Button::new("dt-dst-tbl-pick")
                                            .secondary()
                                            .xsmall()
                                            .label("选表")
                                            .dropdown_caret(true)
                                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                                menu = menu.min_w(px(200.0)).max_h(px(300.0)).scrollable(true);
                                                if dst_tables_menu.is_empty() {
                                                    menu = menu.item(PopupMenuItem::new("暂无可选表").disabled(true));
                                                } else {
                                                    for tbl in &dst_tables_menu {
                                                        let tbl_v = tbl.clone();
                                                        let ent = ent_dst_tbl.clone();
                                                        menu = menu.item(PopupMenuItem::new(tbl.clone()).on_click(move |_, window, cx| {
                                                            ent.update(cx, |this, cx| {
                                                                this.dst_table.update(cx, |i, cx| i.set_value(tbl_v.clone(), window, cx));
                                                            });
                                                        }));
                                                    }
                                                }
                                                menu
                                            }),
                                    )
                                    .children(
                                        [
                                            (ImportConflictMode::Insert, "INSERT"),
                                            (ImportConflictMode::Skip, "SKIP"),
                                            (ImportConflictMode::Upsert, "UPSERT"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (cm, lbl))| {
                                            let active = self.conflict_mode == cm;
                                            Button::new(("dt-cm", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.conflict_mode = cm;
                                                    cx.notify();
                                                }))
                                        }),
                                    )
                                    .child(
                                        Button::new("dt-prepare")
                                            .primary()
                                            .small()
                                            .icon(IconName::FileCode)
                                            .label("准备流式脚本 (阶段 1)")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.prepare_transfer(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("dt-go")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("直接传输")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.execute(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.prepared_task.clone(), |d, prep| {
                        let already_done = self
                            .execution_result
                            .as_ref()
                            .is_some_and(|r| r.id == prep.execution.id);
                        let path_copy = prep.file_path.clone();
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.40))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(pill_badge(
                                                    format!("任务 #{}", prep.execution.id),
                                                    tokens.primary,
                                                    tokens.primary_soft,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!(
                                                            "流式传输脚本已落盘（{} 行 · {} B · 耗时 {} ms）",
                                                            prep.rows_staged,
                                                            prep.file_size,
                                                            prep.elapsed_ms
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    Button::new("dt-copy-script-path")
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(IconName::Copy)
                                                        .label("复制脚本路径")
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
                                                        .primary()
                                                        .small()
                                                        .icon(IconName::Play)
                                                        .label(if already_done {
                                                            "已执行"
                                                        } else {
                                                            "启动后台执行 (阶段 2)"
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
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(format!("脚本文件：{}", prep.file_path)),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "匹配列：{} · 跳过列：{}",
                                            prep.matched_columns.join(", "),
                                            if prep.skipped_source_columns.is_empty() {
                                                "无".into()
                                            } else {
                                                prep.skipped_source_columns.join(", ")
                                            }
                                        )),
                                ),
                        )
                    })
                    .when_some(self.execution_result.clone(), |d, rec| {
                        let ok = rec.status == "SUCCESS";
                        let color = if ok { tokens.success } else { tokens.warning };
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(color, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(color))
                                .child(format!(
                                    "后台传输任务 #{} 结束（{}）：已执行 {} 条语句（{}）{}",
                                    rec.id,
                                    rec.status,
                                    rec.statement_done,
                                    rec.file_name,
                                    rec.message
                                        .as_deref()
                                        .map(|e| format!(" · {e}"))
                                        .unwrap_or_default()
                                )),
                        )
                    })
                    .when_some(active_transfer, |d, op| {
                        let pct = op.progress_pct.unwrap_or(15) as f32;
                        let pct_lbl = op
                            .progress_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| "传输中".into());
                        let tid = op.task_id.clone();
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.primary_soft))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.35))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!("{} — {} ({pct_lbl})", op.title, op.status_text)),
                                        )
                                        .child(
                                            Button::new("dt-cancel-active")
                                                .danger()
                                                .xsmall()
                                                .icon(IconName::Square)
                                                .label("取消传输")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.app_state.update(cx, |_, cx| {
                                                        cx.emit(WorkbenchEvent::CancelBackgroundTask(tid.clone()));
                                                    });
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(6.0))
                                        .rounded(px(3.0))
                                        .bg(ThemeTokens::color(tokens.border))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui_kit::relative(pct.clamp(5.0, 100.0) / 100.0))
                                                .bg(ThemeTokens::color(tokens.primary)),
                                        ),
                                ),
                        )
                    })
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(tokens.danger, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(e),
                        )
                    })
                    .when_some(self.result.clone(), |d, r| {
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(tokens.success, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.success))
                                .child(format!(
                                    "传输完成：共写入 {} 行（耗时 {} ms）· 匹配列: {} · 跳过列: {}",
                                    r.rows_transferred,
                                    r.elapsed_ms,
                                    r.matched_columns.join(", "),
                                    if r.skipped_source_columns.is_empty() {
                                        "无".into()
                                    } else {
                                        r.skipped_source_columns.join(", ")
                                    }
                                )),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 7. Table Relations Panel (`ManagementSection::TableRelations`)
// ---------------------------------------------------------------------------

pub struct TableRelationsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    left_table_input: Entity<InputState>,
    left_col_input: Entity<InputState>,
    right_table_input: Entity<InputState>,
    right_col_input: Entity<InputState>,
    view_data: Option<TableRelationsView>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl TableRelationsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            left_table_input: cx.new(|cx| InputState::new(window, cx).placeholder("源表名，如 orders")),
            left_col_input: cx.new(|cx| InputState::new(window, cx).placeholder("源列名，如 user_id")),
            right_table_input: cx.new(|cx| InputState::new(window, cx).placeholder("目标表名，如 users")),
            right_col_input: cx.new(|cx| InputState::new(window, cx).placeholder("目标列名，如 id")),
            view_data: None,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            self.view_data = None;
            cx.notify();
            return;
        };
        match self.services.engine.table_relations_view(cid) {
            Ok(v) => self.view_data = Some(v),
            Err(e) => self.status_msg = Some((false, e.message)),
        }
        cx.notify();
    }

    fn broadcast_relations_changed(&self, cid: i64, cx: &mut Context<Self>) {
        self.app_state.update(cx, |_, cx| {
            cx.emit(WorkbenchEvent::TableRelationsChanged { connection_id: cid });
        });
    }

    fn add_custom_relation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lt = self.left_table_input.read(cx).value().trim().to_string();
        let lc = self.left_col_input.read(cx).value().trim().to_string();
        let rt = self.right_table_input.read(cx).value().trim().to_string();
        let rc = self.right_col_input.read(cx).value().trim().to_string();
        if lt.is_empty() || lc.is_empty() || rt.is_empty() || rc.is_empty() {
            self.status_msg = Some((false, "请完整填写源表、源列、目标表与目标列。".into()));
            cx.notify();
            return;
        }
        self.decide(&lt, &lc, &rt, &rc, "CONFIRMED", cx);
        self.left_table_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.left_col_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.right_table_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.right_col_input.update(cx, |i, cx| i.set_value("", window, cx));
    }

    fn decide(
        &mut self,
        lt: &str,
        lc: &str,
        rt: &str,
        rc: &str,
        status: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        match self
            .services
            .engine
            .decide_table_relation(cid, lt, lc, rt, rc, status, "desktop")
        {
            Ok(_) => {
                self.status_msg = Some((true, format!("已标记关系 {lt}.{lc} = {rt}.{rc} 为 {status}，已同步刷新编辑器智能补全")));
                self.broadcast_relations_changed(cid, cx);
                self.reload(cx);
            }
            Err(e) => {
                self.status_msg = Some((false, e.message));
                cx.notify();
            }
        }
    }
}

impl Render for TableRelationsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let Some(data) = self.view_data.clone() else {
            return PanelEmpty::render(IconName::Link, "暂无表关系数据", None, &tokens)
                .into_any_element();
        };

        div()
            .id("tr-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(format!(
                                        "智能 JOIN 表关系（扫描 {} 条历史 SQL）",
                                        data.scanned_statements
                                    )),
                            )
                            .child(
                                Button::new("tr-refresh")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .label("重新挖掘")
                                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                            ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("手动新增自定义表关系（立即生效于 SQL 智能 JOIN 补全）"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().flex_1().child(Input::new(&self.left_table_input).xsmall()))
                                    .child(div().w(px(120.0)).child(Input::new(&self.left_col_input).xsmall()))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .child("="),
                                    )
                                    .child(div().flex_1().child(Input::new(&self.right_table_input).xsmall()))
                                    .child(div().w(px(120.0)).child(Input::new(&self.right_col_input).xsmall()))
                                    .child(
                                        Button::new("tr-add-custom")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("保存关系")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_custom_relation(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(format!("已决策关系 ({})", data.decided.len())),
                    )
                    .children(data.decided.into_iter().map(|r| {
                        let rid = r.id;
                        let cid = r.connection_id;
                        div()
                            .p(px(8.0))
                            .rounded(ThemeTokens::radius_sm())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_badge(
                                        r.status.clone(),
                                        if r.status == "CONFIRMED" {
                                            tokens.success
                                        } else {
                                            tokens.danger
                                        },
                                        tokens.surface,
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!(
                                                "{}.{}  =  {}.{}",
                                                r.left_table, r.left_column, r.right_table, r.right_column
                                            )),
                                    ),
                            )
                            .child(
                                Button::new(("tr-rm", rid as usize))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Trash)
                                    .label("移除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.services.engine.remove_table_relation(cid, rid, "desktop");
                                        this.broadcast_relations_changed(cid, cx);
                                        this.reload(cx);
                                    })),
                            )
                    }))
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(format!("从 SQL 历史挖掘的候选 JOIN ({})", data.mined.len())),
                    )
                    .children(data.mined.into_iter().enumerate().map(|(i, m)| {
                        let (lt, lc, rt, rc) = (
                            m.left_table.clone(),
                            m.left_column.clone(),
                            m.right_table.clone(),
                            m.right_column.clone(),
                        );
                        let (lt2, lc2, rt2, rc2) = (lt.clone(), lc.clone(), rt.clone(), rc.clone());
                        div()
                            .p(px(8.0))
                            .rounded(ThemeTokens::radius_sm())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_badge(format!("命中 {} 次", m.hits), tokens.primary, tokens.primary_soft))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!("{lt}.{lc}  =  {rt}.{rc}")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        Button::new(("tr-conf", i))
                                            .secondary()
                                            .xsmall()
                                            .label("确认")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.decide(&lt, &lc, &rt, &rc, "CONFIRMED", cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("tr-rej", i))
                                            .danger()
                                            .xsmall()
                                            .label("拒绝")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.decide(&lt2, &lc2, &rt2, &rc2, "REJECTED", cx);
                                            })),
                                    ),
                            )
                    })),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 8. Full-Schema Data Search Panel (`ManagementSection::DataSearch`)
// ---------------------------------------------------------------------------

pub struct DataSearchPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    keyword_input: Entity<InputState>,
    schema_input: Entity<InputState>,
    max_tables_input: Entity<InputState>,
    max_rows_input: Entity<InputState>,
    time_budget_input: Entity<InputState>,
    response: Option<DataSearchResponse>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataSearchPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_sc = app_state.read(cx).explorer_schema.clone().unwrap_or_default();
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            keyword_input: cx.new(|cx| InputState::new(window, cx).placeholder("输入要检索的字段值关键字...")),
            schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("Schema（可选）").default_value(default_sc)),
            max_tables_input: cx.new(|cx| InputState::new(window, cx).placeholder("表上限").default_value("100")),
            max_rows_input: cx.new(|cx| InputState::new(window, cx).placeholder("每表采样行数").default_value("20")),
            time_budget_input: cx.new(|cx| InputState::new(window, cx).placeholder("超时秒数").default_value("30")),
            response: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let keyword = self.keyword_input.read(cx).value().trim().to_string();
        if keyword.is_empty() {
            self.error = Some("检索关键字不能为空。".into());
            cx.notify();
            return;
        }
        let schema = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let max_tables = self.max_tables_input.read(cx).value().trim().parse().ok();
        let max_rows = self.max_rows_input.read(cx).value().trim().parse().ok();
        let time_budget = self.time_budget_input.read(cx).value().trim().parse().ok();
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();

        self.busy = true;
        self.error = None;
        self.response = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("全库数据检索 ({keyword})"),
                Some("将在目标 Schema 下扫描多张基础表以检索匹配值。".into()),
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

            let res = run_on_tokio(async move {
                services
                    .ops
                    .data_search
                    .search(&DataSearchRequest {
                        connection_id: cid,
                        schema_name: schema,
                        keyword,
                        max_tables,
                        max_rows_per_table: max_rows,
                        time_budget_secs: time_budget,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: format!(
                                        "数据检索完成：扫描 {}/{} 张表，命中 {} 张表（{} ms）",
                                        resp.scanned_tables,
                                        resp.total_tables,
                                        resp.hits.len(),
                                        resp.elapsed_ms
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.response = Some(resp);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataSearchPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let cid = self.app_state.read(cx).active_connection_id.unwrap_or(0);
        div()
            .id("ds-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(Input::new(&self.keyword_input).small()))
                                    .child(div().w(px(140.0)).child(Input::new(&self.schema_input).small()))
                                    .child(
                                        Button::new("ds-go")
                                            .primary()
                                            .small()
                                            .icon(IconName::Search)
                                            .label("开始检索")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_search(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(110.0)).child(Input::new(&self.max_tables_input).xsmall()))
                                    .child(div().w(px(110.0)).child(Input::new(&self.max_rows_input).xsmall()))
                                    .child(div().w(px(110.0)).child(Input::new(&self.time_budget_input).xsmall()))
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("（表数上限 / 每表采样行数 / 时间预算秒数；自动跳过视图与二进制列）"),
                                    ),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(tokens.danger, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(e),
                        )
                    })
                    .when_some(self.response.clone(), |d, resp| {
                        d.when(!resp.complete, |d2| {
                            d2.child(
                                div()
                                    .p(px(10.0))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                                    .border_1()
                                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.45))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::TriangleAlert)
                                            .size(px(15.0))
                                            .text_color(ThemeTokens::color(tokens.warning)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child(format!(
                                                "检索未覆盖全部数据 (complete=false)：{}",
                                                resp.stop_reason
                                                    .as_deref()
                                                    .unwrap_or("已达到保护阈值上限")
                                            )),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(format!(
                                    "命中 {} 张表（已扫描 {}/{} 张表，{} ms）",
                                    resp.hits.len(),
                                    resp.scanned_tables,
                                    resp.total_tables,
                                    resp.elapsed_ms
                                )),
                        )
                        .children(resp.hits.into_iter().enumerate().map(|(i, hit)| {
                            let sql = hit.drill_down_sql.clone();
                            let tbl_title = format!("检索命中: {}", hit.table_name);
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(hit.table_name),
                                                )
                                                .child(pill_badge(
                                                    format!("{} 样本行", hit.sample_rows.len()),
                                                    tokens.primary,
                                                    tokens.primary_soft,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                                .child(format!("命中列：{}", hit.matched_columns.join(", "))),
                                        ),
                                )
                                .child(
                                    Button::new(("ds-open-sql", i))
                                        .secondary()
                                        .xsmall()
                                        .icon(IconName::FileCode)
                                        .label("打开查询")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            send_sql_to_workbench(
                                                &this.app_state,
                                                cid,
                                                None,
                                                tbl_title.clone(),
                                                sql.clone(),
                                                cx,
                                            );
                                        })),
                                )
                        }))
                    }),
            )
    }
}

trait DataWhenExt: Sized {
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

impl DataWhenExt for gpui_kit::Div {}
impl DataWhenExt for Button {}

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
        let mut state = AppState::new(None);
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
}
