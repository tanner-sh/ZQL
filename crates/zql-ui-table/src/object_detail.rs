use crate::{
    i18n::{
        CommonMsg, ObjectDetailMsg,
        object_detail::{
            format_ddl_line_count, format_inbound_fk_heading, format_mysql_props_updated_status,
            format_oracle_partition_count, format_oracle_partition_list_heading,
            format_outbound_fk_heading, format_prod_mysql_props_action, format_structure_tab_title,
            format_summary_counts, format_tab_with_count,
        },
    },
    lifecycle::{TableLifecycleEvent, TableLifecycleMode, TableLifecyclePanel},
    runtime::{
        copy_text_to_clipboard, ensure_production_confirmation, request_confirmation, update_weak,
    },
    style::accent_sub_tab_pill,
    table_designer::{TableDefinitionEditor, TableDesignerEvent},
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::sync::Arc;
use zql_client::WorkbenchClient;
use zql_core::{
    DbType, ForeignKeyInfo, MySqlTableProperties, MySqlTablePropertiesChange, ObjectDetail,
    OracleTableStorage, StatusKind, WorkspaceStatus,
    i18n::{Locale, current_locale},
};
use zql_ui_shell::{
    AppState, CONTROL_SM, ConfirmationPrompt, DockBadgeTone, DocumentTab, DocumentTabId,
    ErrorBanner, FONT_MD, FONT_SM, FONT_XS, HeaderDockAction, HeaderDockState, ICON_SM, PanelEmpty,
    PanelLoading, ROW_GRID, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    WIDE_DOCK_BREAKPOINT, WorkbenchEvent, action_bar, active_mono_font, db_type_badge_for,
    form_row, group_header, hairline_v, inline_feedback_banner, key_badge, labeled_field,
    metadata_row, object_type_badge, pill_badge, sub_toolbar, table_head_strip, tinted_badge,
    type_chip, workspace_toolbar, zql_icon_button, zql_tool_button,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectDetailTab {
    Columns,
    Indexes,
    OracleStorage,
    MySqlProperties,
    Relations,
    Ddl,
    Designer,
}

impl ObjectDetailTab {
    pub fn label_for(self, designer_dirty: bool, locale: Locale) -> String {
        match self {
            Self::Columns => ObjectDetailMsg::TabColumnsShort.get(locale).into(),
            Self::Indexes => ObjectDetailMsg::TabIndexes.get(locale).into(),
            Self::OracleStorage => ObjectDetailMsg::TabOracleStorage.get(locale).into(),
            Self::MySqlProperties => ObjectDetailMsg::TabMySqlProperties.get(locale).into(),
            Self::Relations => ObjectDetailMsg::TabRelations.get(locale).into(),
            Self::Ddl => ObjectDetailMsg::TabDdl.get(locale).into(),
            Self::Designer => {
                if designer_dirty {
                    ObjectDetailMsg::TabDesignerDirty.get(locale).into()
                } else {
                    ObjectDetailMsg::TabDesigner.get(locale).into()
                }
            }
        }
    }

    pub fn label(self, designer_dirty: bool) -> String {
        self.label_for(designer_dirty, current_locale())
    }

    pub fn label_with_counts_for(
        self,
        col_count: Option<usize>,
        idx_count: Option<usize>,
        rel_count: Option<usize>,
        designer_dirty: bool,
        locale: Locale,
    ) -> String {
        match self {
            Self::Columns => match col_count {
                Some(n) => format_tab_with_count(ObjectDetailMsg::TabColumns.get(locale), n),
                None => ObjectDetailMsg::TabColumns.get(locale).into(),
            },
            Self::Indexes => match idx_count {
                Some(n) => format_tab_with_count(ObjectDetailMsg::TabIndexes.get(locale), n),
                None => ObjectDetailMsg::TabIndexes.get(locale).into(),
            },
            Self::Relations => match rel_count {
                Some(n) => format_tab_with_count(ObjectDetailMsg::TabRelations.get(locale), n),
                None => ObjectDetailMsg::TabRelations.get(locale).into(),
            },
            other => other.label_for(designer_dirty, locale),
        }
    }
}

/// Compute visible tabs for a given dialect.
pub fn visible_detail_tabs(db_type: DbType) -> Vec<ObjectDetailTab> {
    let mut tabs = vec![ObjectDetailTab::Columns, ObjectDetailTab::Indexes];
    if db_type.is_oracle_family() {
        tabs.push(ObjectDetailTab::OracleStorage);
    }
    if db_type.is_mysql_compatible() {
        tabs.push(ObjectDetailTab::MySqlProperties);
    }
    tabs.push(ObjectDetailTab::Relations);
    tabs.push(ObjectDetailTab::Ddl);
    tabs.push(ObjectDetailTab::Designer);
    tabs
}

struct MySqlPropsForm {
    baseline: MySqlTableProperties,
    loaded_ok: bool,
    load_error: Option<String>,
    engine: Entity<InputState>,
    charset: Entity<InputState>,
    collation: Entity<InputState>,
    auto_increment: Entity<InputState>,
    table_comment: Entity<InputState>,
    preview_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
}

/// Strictly validate & diff MySQL table properties against loaded baseline (P2-08):
/// - Rejects non-positive / malformed `AUTO_INCREMENT` instead of silently ignoring it.
/// - Emits only fields that changed from `baseline` so untouched comments/options are never overwritten.
#[allow(clippy::too_many_arguments)]
pub fn build_mysql_props_change_checked(
    schema_name: Option<String>,
    table_name: String,
    baseline: &MySqlTableProperties,
    engine_raw: &str,
    charset_raw: &str,
    collation_raw: &str,
    auto_inc_raw: &str,
    comment_raw: &str,
    locale: Locale,
) -> Result<MySqlTablePropertiesChange, String> {
    let diff_opt_str = |raw: &str, base: Option<&str>| -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let base_trimmed = base.map(str::trim).unwrap_or("");
        if trimmed == base_trimmed {
            None
        } else {
            Some(trimmed.to_string())
        }
    };

    let auto_inc_trimmed = auto_inc_raw.trim();
    let auto_increment = if auto_inc_trimmed.is_empty() {
        None
    } else {
        match auto_inc_trimmed.parse::<i64>() {
            Ok(n) if n >= 1 => {
                if baseline.auto_increment == Some(n) {
                    None
                } else {
                    Some(n)
                }
            }
            _ => {
                return Err(ObjectDetailMsg::MysqlAutoIncInvalidErr.get(locale).into());
            }
        }
    };

    let base_comment = baseline.table_comment.as_deref().unwrap_or("");
    let table_comment = if comment_raw == base_comment {
        None
    } else {
        Some(comment_raw.to_string())
    };

    Ok(MySqlTablePropertiesChange {
        schema_name,
        table_name,
        engine: diff_opt_str(engine_raw, baseline.engine.as_deref()),
        charset: diff_opt_str(charset_raw, baseline.charset.as_deref()),
        collation: diff_opt_str(collation_raw, baseline.collation.as_deref()),
        auto_increment,
        table_comment,
        production_confirmation: None,
    })
}

/// Object Detail Workspace with 7 ZQL tabs: Columns, Indexes, Oracle Storage,
/// MySQL Table Properties, Inbound/Outbound FK Relations, Syntax-highlighted DDL,
/// and Visual Table Designer (with dirty `*` marker) + Table Lifecycle drawer.
pub struct ObjectDetailWorkspaceView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,
    object_name: String,

    active_tab: ObjectDetailTab,
    loading: bool,
    reload_revision: u64,
    error: Option<String>,

    detail: Option<ObjectDetail>,
    incoming_fks: Vec<ForeignKeyInfo>,
    ddl_text: String,
    ddl_editor: Option<Entity<EditorState>>,
    oracle_storage: Option<OracleTableStorage>,
    mysql_props: Option<MySqlPropsForm>,

    designer: Option<Entity<TableDefinitionEditor>>,
    designer_dirty: bool,
    lifecycle_panel: Option<Entity<TableLifecyclePanel>>,

    _subs: Vec<Subscription>,
}

impl ObjectDetailWorkspaceView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        object_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());
        let sub_events = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if this.matches_tab_id(id) => {
                    this.sync_header_dock(cx);
                }
                WorkbenchEvent::CloseTab(id) if this.matches_tab_id(id) => {
                    if let Some(ref panel) = this.lifecycle_panel {
                        panel.update(cx, |p, cx| p.clear_local_modal_guard(cx));
                    }
                }
                WorkbenchEvent::LanguageChanged(locale) => {
                    if let Some(ref form) = this.mysql_props {
                        form.engine.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                ObjectDetailMsg::MysqlEnginePlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                        form.charset.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                ObjectDetailMsg::MysqlCharsetPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                        form.collation.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                ObjectDetailMsg::MysqlCollationPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                        form.auto_increment.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                ObjectDetailMsg::MysqlAutoIncPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                        form.table_comment.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                ObjectDetailMsg::MysqlCommentPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                    }
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id) if this.is_active_tab(cx) => {
                    match action_id.as_str() {
                        "obj.open_data" => {
                            let sc = this.schema_name.clone();
                            let name = this.object_name.clone();
                            this.open_table_data(sc, name, cx);
                        }
                        "obj.script" => this.open_ddl_in_sql(cx),
                        "obj.rename" => this.open_lifecycle(TableLifecycleMode::Rename, window, cx),
                        "obj.drop" => this.open_lifecycle(TableLifecycleMode::Drop, window, cx),
                        "obj.refresh" => this.reload(window, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );
        let mut view = Self {
            client,
            app_state,
            connection_id,
            schema_name,
            object_name,
            active_tab: ObjectDetailTab::Columns,
            loading: false,
            reload_revision: 0,
            error: None,
            detail: None,
            incoming_fks: Vec::new(),
            ddl_text: String::new(),
            ddl_editor: None,
            oracle_storage: None,
            mysql_props: None,
            designer: None,
            designer_dirty: false,
            lifecycle_panel: None,
            _subs: vec![sub_app_state, sub_events],
        };
        view.sync_header_dock(cx);
        view.reload(window, cx);
        view
    }

    fn matches_tab_id(&self, id: &DocumentTabId) -> bool {
        matches!(
            id,
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } if *connection_id == self.connection_id
                && *schema == self.schema_name
                && *name == self.object_name
        )
    }

    fn is_active_tab(&self, cx: &Context<Self>) -> bool {
        self.app_state
            .read(cx)
            .active_tab_id
            .as_ref()
            .is_some_and(|id| self.matches_tab_id(id))
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        if !self.is_active_tab(cx) {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        // Single-primary rule: Designer and MySqlProperties have their own primary Save/Execute button.
        let open_data_is_primary = !matches!(
            self.active_tab,
            ObjectDetailTab::Designer | ObjectDetailTab::MySqlProperties
        );
        let actions = vec![
            HeaderDockAction {
                id: "obj.open_data".into(),
                label: ObjectDetailMsg::DockOpenData.get(locale).into(),
                shortcut: None,
                primary: open_data_is_primary,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "obj.script".into(),
                label: ObjectDetailMsg::DockOpenDdl.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.ddl_text.is_empty(),
            },
            HeaderDockAction {
                id: "obj.rename".into(),
                label: ObjectDetailMsg::DockRename.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "obj.refresh".into(),
                label: CommonMsg::Refresh.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.loading,
            },
        ];
        self.app_state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(
                HeaderDockState {
                    actions,
                    badge_text: None,
                },
                DockBadgeTone::Default,
                cx,
            );
        });
    }

    fn db_type(&self, cx: &Context<Self>) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite)
    }

    fn tab_id(&self) -> DocumentTabId {
        DocumentTabId::ObjectDetail {
            connection_id: self.connection_id,
            schema: self.schema_name.clone(),
            name: self.object_name.clone(),
            object_type: "TABLE".into(),
        }
    }

    fn sync_tab_dirty(&self, dirty: bool, cx: &mut Context<Self>) {
        let id = self.tab_id();
        self.app_state
            .update(cx, |s, cx| s.set_tab_dirty(&id, dirty, cx));
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.designer_dirty {
            self.reload_force(window, cx);
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: ObjectDetailMsg::ReloadDesignerDirtyTitle.get(locale).into(),
            description: ObjectDetailMsg::ReloadDesignerDirtyDesc.get(locale).into(),
            confirm_label: ObjectDetailMsg::ReloadDesignerDirtyConfirm
                .get(locale)
                .into(),
            danger: false,
        };
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            if request_confirmation(app_state, prompt, cx).await.is_some() {
                update_weak(&weak, cx, |this, window, cx| {
                    this.reload_force(window, cx);
                });
            }
        })
        .detach();
    }

    fn reload_force(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_revision = self.reload_revision.wrapping_add(1);
        let rev = self.reload_revision;
        self.loading = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let client = self.client.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let name = self.object_name.clone();
        let db_type = self.db_type(cx);
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = async {
                let detail = client
                    .metadata()
                    .object_detail(conn_id, schema.clone(), name.clone())
                    .await?;
                let ddl = client
                    .metadata()
                    .object_ddl(conn_id, schema.clone(), name.clone())
                    .await
                    .unwrap_or_default();

                // Populate inbound physical foreign keys via lightweight schema-wide FK lookup if not directly provided
                let incoming_fks = if !detail.incoming_foreign_keys.is_empty() {
                    detail.incoming_foreign_keys.clone()
                } else {
                    client
                        .metadata()
                        .incoming_foreign_keys(conn_id, schema.clone(), name.clone())
                        .await
                        .unwrap_or_default()
                };

                let oracle_storage = if db_type.is_oracle_family() {
                    client
                        .metadata()
                        .oracle_table_storage(conn_id, schema.clone(), name.clone())
                        .await
                        .ok()
                } else {
                    None
                };

                let mysql_props = if db_type.is_mysql_compatible() {
                    Some(
                        client
                            .metadata()
                            .mysql_table_properties(conn_id, schema.clone(), name.clone())
                            .await
                            .map_err(|e| e.message),
                    )
                } else {
                    None
                };

                Ok::<_, zql_core::ZqlError>((
                    detail,
                    ddl,
                    incoming_fks,
                    oracle_storage,
                    mysql_props,
                ))
            }
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                if this.reload_revision != rev {
                    return;
                }
                this.loading = false;
                match res {
                    Ok((detail, ddl, incoming_fks, oracle_storage, mysql_props)) => {
                        // UI-15: Rekey tab when server returns canonical casing (e.g. Oracle "users" -> "USERS").
                        if !detail.name.trim().is_empty()
                            && detail.name != this.object_name
                            && detail.name.eq_ignore_ascii_case(&this.object_name)
                        {
                            let old_name = this.object_name.clone();
                            let canonical = detail.name.clone();
                            this.object_name = canonical.clone();
                            this.app_state.update(cx, |s, cx| {
                                s.rekey_object_detail_tab(
                                    this.connection_id,
                                    this.schema_name.as_deref(),
                                    &old_name,
                                    &canonical,
                                    cx,
                                );
                            });
                        }

                        this.ddl_text = ddl.clone();
                        this.ddl_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                Some(db_type),
                            )
                            .line_number(true)
                            .soft_wrap(false)
                            .default_value(ddl)
                        }));
                        this.incoming_fks = incoming_fks;
                        this.oracle_storage = oracle_storage;

                        match mysql_props {
                            Some(Ok(props)) => {
                                this.init_mysql_props_form(props, true, None, window, cx);
                            }
                            Some(Err(err_msg)) => {
                                // P2-08: Load failed -> keep Save disabled so existing comments/options are never wiped.
                                this.init_mysql_props_form(
                                    MySqlTableProperties {
                                        engine: None,
                                        charset: None,
                                        collation: None,
                                        auto_increment: None,
                                        table_comment: None,
                                    },
                                    false,
                                    Some(err_msg),
                                    window,
                                    cx,
                                );
                            }
                            None => {}
                        }

                        if let Some(ref designer) = this.designer {
                            designer.update(cx, |d, cx| {
                                d.reload_from_detail(db_type, &detail, window, cx);
                            });
                        } else {
                            let designer = cx.new(|cx| {
                                TableDefinitionEditor::new(
                                    this.client.clone(),
                                    this.app_state.clone(),
                                    this.connection_id,
                                    db_type,
                                    &detail,
                                    window,
                                    cx,
                                )
                            });
                            let sub = cx.subscribe_in(
                                &designer,
                                window,
                                |this, _, ev: &TableDesignerEvent, window, cx| match ev {
                                    TableDesignerEvent::DirtyChanged(dirty) => {
                                        this.designer_dirty = *dirty;
                                        this.sync_tab_dirty(*dirty, cx);
                                        cx.notify();
                                    }
                                    TableDesignerEvent::DesignExecuted => {
                                        this.designer_dirty = false;
                                        this.sync_tab_dirty(false, cx);
                                        this.reload_force(window, cx);
                                    }
                                    TableDesignerEvent::ReloadRequested => {
                                        this.reload(window, cx);
                                    }
                                },
                            );
                            this._subs.push(sub);
                            this.designer = Some(designer);
                        }

                        let cc = detail.columns.len();
                        let ic = detail.indexes.len();
                        let fkc = detail.foreign_keys.len() + this.incoming_fks.len();
                        let locale = this.app_state.read(cx).locale();
                        let summary = format!(
                            "{} · {}",
                            detail.name,
                            format_summary_counts(cc, ic, fkc, locale)
                        );
                        let tab_id = this.tab_id();
                        this.app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tab_id,
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: summary,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.detail = Some(detail);
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn init_mysql_props_form(
        &mut self,
        props: MySqlTableProperties,
        loaded_ok: bool,
        load_error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let baseline = props.clone();
        let engine = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ObjectDetailMsg::MysqlEnginePlaceholder.get(locale))
                .default_value(props.engine.unwrap_or_default())
        });
        let charset = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ObjectDetailMsg::MysqlCharsetPlaceholder.get(locale))
                .default_value(props.charset.unwrap_or_default())
        });
        let collation = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ObjectDetailMsg::MysqlCollationPlaceholder.get(locale))
                .default_value(props.collation.unwrap_or_default())
        });
        let auto_increment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ObjectDetailMsg::MysqlAutoIncPlaceholder.get(locale))
                .default_value(
                    props
                        .auto_increment
                        .map(|n| n.to_string())
                        .unwrap_or_default(),
                )
        });
        let table_comment = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ObjectDetailMsg::MysqlCommentPlaceholder.get(locale))
                .default_value(props.table_comment.unwrap_or_default())
        });
        self.mysql_props = Some(MySqlPropsForm {
            baseline,
            loaded_ok,
            load_error,
            engine,
            charset,
            collation,
            auto_increment,
            table_comment,
            preview_editor: None,
            busy: false,
            error: None,
        });
    }

    fn build_mysql_props_change(
        &self,
        cx: &Context<Self>,
    ) -> Option<Result<MySqlTablePropertiesChange, String>> {
        let form = self.mysql_props.as_ref()?;
        let locale = self.app_state.read(cx).locale();
        if !form.loaded_ok {
            return Some(Err(ObjectDetailMsg::MysqlPropsLoadFailedHint
                .get(locale)
                .into()));
        }
        Some(build_mysql_props_change_checked(
            self.schema_name.clone(),
            self.object_name.clone(),
            &form.baseline,
            form.engine.read(cx).value().as_ref(),
            form.charset.read(cx).value().as_ref(),
            form.collation.read(cx).value().as_ref(),
            form.auto_increment.read(cx).value().as_ref(),
            form.table_comment.read(cx).value().as_ref(),
            locale,
        ))
    }

    fn preview_mysql_props(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .mysql_props
            .as_ref()
            .is_none_or(|f| !f.loaded_ok || f.busy)
        {
            return;
        }
        let change = match self.build_mysql_props_change(cx) {
            Some(Ok(c)) => c,
            Some(Err(err_msg)) => {
                if let Some(ref mut form) = self.mysql_props {
                    form.error = Some(err_msg);
                }
                cx.notify();
                return;
            }
            None => return,
        };
        if let Some(ref mut form) = self.mysql_props {
            form.busy = true;
            form.error = None;
        }
        cx.notify();

        let client = self.client.clone();
        let conn_id = self.connection_id;
        let rev = self.reload_revision;
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .metadata()
                .preview_mysql_properties(conn_id, change)
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.reload_revision != rev {
                    return;
                }
                let locale = this.app_state.read(cx).locale();
                if let Some(ref mut form) = this.mysql_props {
                    form.busy = false;
                }
                match res {
                    Ok(resp) => {
                        let sql = if resp.statements.is_empty() {
                            ObjectDetailMsg::MysqlNoChangeComment
                                .get(locale)
                                .to_string()
                        } else {
                            resp.statements.join(";\n") + ";"
                        };
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(this.connection_id)
                            .map(|c| c.db_type);
                        if let Some(ref mut form) = this.mysql_props {
                            form.error = None;
                            form.preview_editor = Some(cx.new(|cx| {
                                zql_ui_shell::configure_sql_editor(
                                    EditorState::new(window, cx),
                                    db_type,
                                )
                                .line_number(true)
                                .default_value(sql)
                            }));
                        }
                    }
                    Err(err) => {
                        if let Some(ref mut form) = this.mysql_props {
                            form.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_mysql_props(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .mysql_props
            .as_ref()
            .is_none_or(|f| !f.loaded_ok || f.busy)
        {
            return;
        }
        let mut change = match self.build_mysql_props_change(cx) {
            Some(Ok(c)) => c,
            Some(Err(err_msg)) => {
                if let Some(ref mut form) = self.mysql_props {
                    form.error = Some(err_msg);
                }
                cx.notify();
                return;
            }
            None => return,
        };
        if let Some(ref mut form) = self.mysql_props {
            form.busy = true;
            form.error = None;
        }
        cx.notify();

        let locale = self.app_state.read(cx).locale();
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let table = self.object_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_mysql_props_action(&table, locale),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut f) = this.mysql_props {
                            f.busy = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            change.production_confirmation = prod_confirm;

            let res = client
                .metadata()
                .execute_mysql_properties(conn_id, change)
                .await;

            update_weak(&weak, cx, |this, window, cx| {
                if let Some(ref mut f) = this.mysql_props {
                    f.busy = false;
                }
                match res {
                    Ok(_) => {
                        let status_locale = this.app_state.read(cx).locale();
                        let tab_id = this.tab_id();
                        this.app_state.update(cx, |s, cx| {
                            s.set_tab_status(
                                &tab_id,
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: format_mysql_props_updated_status(&table, status_locale),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.reload_force(window, cx);
                    }
                    Err(err) => {
                        if let Some(ref mut f) = this.mysql_props {
                            f.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_lifecycle(
        &mut self,
        mode: TableLifecycleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded_ver = self
            .detail
            .as_ref()
            .map(|d| d.structure_version.clone())
            .filter(|v| !v.is_empty());
        if let Some(ref panel) = self.lifecycle_panel {
            let name = self.object_name.clone();
            panel.update(cx, |p, cx| {
                p.open_mode(mode, name, window, cx);
                if loaded_ver.is_some() {
                    p.set_expected_structure_version(loaded_ver);
                }
            });
        } else {
            let panel = cx.new(|cx| {
                let mut p = TableLifecyclePanel::new(
                    self.client.clone(),
                    self.app_state.clone(),
                    self.connection_id,
                    self.schema_name.clone(),
                    self.object_name.clone(),
                    mode,
                    window,
                    cx,
                );
                if loaded_ver.is_some() {
                    p.set_expected_structure_version(loaded_ver);
                }
                p
            });
            let sub = cx.subscribe_in(
                &panel,
                window,
                |this, _, ev: &TableLifecycleEvent, window, cx| match ev {
                    TableLifecycleEvent::Completed { mode, table_name } => {
                        if *mode == TableLifecycleMode::Rename {
                            // P1-04 / UI-15: Synchronize AppState tab key, title, active_tab_id,
                            // dirty flag, status summary, and running guards on table rename.
                            let old_name = this.object_name.clone();
                            this.object_name = table_name.clone();
                            this.app_state.update(cx, |s, cx| {
                                s.rename_object_detail_tab(
                                    this.connection_id,
                                    this.schema_name.as_deref(),
                                    &old_name,
                                    table_name,
                                    cx,
                                );
                            });
                            this.reload_force(window, cx);
                        } else if *mode == TableLifecycleMode::Drop {
                            let id = this.tab_id();
                            this.app_state.update(cx, |s, cx| s.close_tab(&id, cx));
                        }
                    }
                    TableLifecycleEvent::Closed => {
                        cx.notify();
                    }
                },
            );
            self._subs.push(sub);
            self.lifecycle_panel = Some(panel);
        }
        cx.notify();
    }

    fn open_table_data(&self, schema: Option<String>, table: String, cx: &mut Context<Self>) {
        let sc = schema.or_else(|| self.schema_name.clone());
        let tab = DocumentTab {
            id: DocumentTabId::TableData {
                connection_id: self.connection_id,
                schema: sc.clone(),
                table: table.clone(),
            },
            title: table,
            connection_id: self.connection_id,
            execution_schema: sc,
            dirty: false,
            initial_sql: None,
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn open_table_detail(&self, schema: Option<String>, table: String, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let sc = schema.or_else(|| self.schema_name.clone());
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: sc.clone(),
                name: table.clone(),
                object_type: "TABLE".into(),
            },
            title: format_structure_tab_title(&table, locale),
            connection_id: self.connection_id,
            execution_schema: sc,
            dirty: false,
            initial_sql: None,
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
    }

    fn open_ddl_in_sql(&self, cx: &mut Context<Self>) {
        // P2-07: Emit ONLY `OpenSqlWithScript` (workbench handles opening the single SQL tab).
        let sql = self.ddl_text.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let title = format!("{} DDL", self.object_name);
        self.app_state.update(cx, |_, cx| {
            cx.emit(WorkbenchEvent::OpenSqlWithScript {
                connection_id: conn_id,
                schema,
                title,
                sql,
            });
        });
    }

    fn render_columns_tab(
        &self,
        detail: &ObjectDetail,
        tokens: &ThemeTokens,
        locale: Locale,
    ) -> impl IntoElement {
        let rows = detail.columns.iter().map(|c| {
            let size_text = match (c.column_size, c.decimal_digits) {
                (Some(s), Some(d)) if d > 0 => format!("{s},{d}"),
                (Some(s), _) => format!("{s}"),
                _ => "-".into(),
            };
            let is_fk = detail
                .foreign_keys
                .iter()
                .any(|fk| fk.column.eq_ignore_ascii_case(&c.name));
            metadata_row(tokens)
                .child(
                    div()
                        .w(px(210.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .truncate()
                                .child(c.name.clone()),
                        )
                        .when(c.primary_key, |d| d.child(key_badge("PK", tokens)))
                        .when(is_fk, |d| d.child(key_badge("FK", tokens)))
                        .when(c.auto_increment, |d| d.child(key_badge("AI", tokens))),
                )
                .child(
                    div()
                        .w(px(140.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(type_chip(c.type_name.clone(), tokens)),
                )
                .child(
                    div()
                        .w(px(104.0))
                        .flex_shrink_0()
                        .truncate()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(size_text),
                )
                .child(
                    div()
                        .w(px(96.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(if c.nullable {
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child("NULL")
                                .into_any_element()
                        } else {
                            key_badge("NN", tokens).into_any_element()
                        }),
                )
                .child(
                    div()
                        .w(px(130.0))
                        .flex_shrink_0()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(if c.default_value.is_some() {
                            tokens.code_string
                        } else {
                            tokens.text_muted
                        }))
                        .truncate()
                        .child(c.default_value.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(c.remarks.clone().unwrap_or_default()),
                )
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                table_head_strip(tokens)
                    .child(
                        div()
                            .w(px(210.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderName.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderType.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(104.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderLengthPrec.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderConstraint.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(130.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderDefault.get(locale)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(ObjectDetailMsg::ColHeaderComment.get(locale)),
                    ),
            )
            .child(
                div()
                    .id("od-cols-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().children(rows)),
            )
    }

    fn render_indexes_tab(
        &self,
        detail: &ObjectDetail,
        tokens: &ThemeTokens,
        locale: Locale,
    ) -> impl IntoElement {
        if detail.indexes.is_empty() {
            return PanelEmpty::render(
                IconName::Key,
                ObjectDetailMsg::EmptyIndexes.get(locale),
                None,
                tokens,
            )
            .into_any_element();
        }
        let rows = detail.indexes.iter().map(|idx| {
            metadata_row(tokens)
                .child(
                    div()
                        .w(px(230.0))
                        .flex_shrink_0()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .truncate()
                        .child(idx.name.clone()),
                )
                .child(
                    div()
                        .w(px(110.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(idx.primary_key_backing, |d| {
                            d.child(tinted_badge("PRIMARY", tokens.warning, tokens))
                        })
                        .when(idx.unique && !idx.primary_key_backing, |d| {
                            d.child(tinted_badge("UNIQUE", tokens.object_routine, tokens))
                        })
                        .when(!idx.unique && !idx.primary_key_backing, |d| {
                            d.child(pill_badge(
                                "NORMAL",
                                tokens.text_secondary,
                                tokens.surface_inset,
                            ))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(idx.columns.join(", ")),
                )
                .child(
                    div()
                        .w(px(100.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(pill_badge(
                            idx.index_type.clone().unwrap_or_else(|| "BTREE".into()),
                            tokens.text_secondary,
                            tokens.surface_inset,
                        )),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                table_head_strip(tokens)
                    .child(
                        div()
                            .w(px(230.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::IdxHeaderName.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(110.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::IdxHeaderType.get(locale)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(ObjectDetailMsg::IdxHeaderColumns.get(locale)),
                    )
                    .child(
                        div()
                            .w(px(100.0))
                            .flex_shrink_0()
                            .truncate()
                            .child(ObjectDetailMsg::IdxHeaderMethod.get(locale)),
                    ),
            )
            .child(
                div()
                    .id("od-idx-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().children(rows)),
            )
            .into_any_element()
    }

    fn render_oracle_storage_tab(&self, tokens: &ThemeTokens, locale: Locale) -> impl IntoElement {
        let Some(ref st) = self.oracle_storage else {
            return PanelEmpty::render(
                IconName::Database,
                ObjectDetailMsg::OracleEmptyTitle.get(locale),
                Some(ObjectDetailMsg::OracleEmptyDesc.get(locale).into()),
                tokens,
            )
            .into_any_element();
        };
        let yes_str = ObjectDetailMsg::OracleBoolYes.get(locale);
        let no_str = ObjectDetailMsg::OracleBoolNo.get(locale);
        let mut kv: Vec<(&'static str, String)> = vec![
            (
                ObjectDetailMsg::OracleKvTablespace.get(locale),
                st.tablespace_name.clone().unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvPartitioned.get(locale),
                if st.partitioned { yes_str } else { no_str }.into(),
            ),
            (
                ObjectDetailMsg::OracleKvTemporary.get(locale),
                if st.temporary { yes_str } else { no_str }.into(),
            ),
            (
                ObjectDetailMsg::OracleKvCompression.get(locale),
                st.compression.clone().unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvPctFree.get(locale),
                st.pct_free
                    .map(|n| format!("{n}%"))
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvInitialExtent.get(locale),
                st.initial_extent
                    .map(format_oracle_bytes)
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvNextExtent.get(locale),
                st.next_extent
                    .map(format_oracle_bytes)
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvNumRows.get(locale),
                st.num_rows
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".into()),
            ),
            (
                ObjectDetailMsg::OracleKvBlocks.get(locale),
                st.blocks
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".into()),
            ),
        ];
        if let Some(ref owner) = st.owner {
            kv.insert(
                0,
                (ObjectDetailMsg::OracleKvOwner.get(locale), owner.clone()),
            );
        }
        if st.partitioned
            || st.partitioning_type.is_some()
            || st.subpartitioning_type.is_some()
            || st.partition_count.is_some()
        {
            kv.push((
                ObjectDetailMsg::OracleKvPartType.get(locale),
                st.partitioning_type.clone().unwrap_or_else(|| "-".into()),
            ));
            if let Some(ref sub) = st.subpartitioning_type
                && !sub.eq_ignore_ascii_case("NONE")
            {
                kv.push((
                    ObjectDetailMsg::OracleKvSubpartType.get(locale),
                    sub.clone(),
                ));
            }
            kv.push((
                ObjectDetailMsg::OracleKvPartCount.get(locale),
                st.partition_count
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| st.partitions.len().to_string()),
            ));
        }

        let partition_rows = st.partitions.iter().enumerate().map(|(i, p)| {
            div()
                .w_full()
                .min_h(px(ROW_GRID))
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .text_size(px(FONT_SM))
                .child(
                    div()
                        .w(px(36.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(
                            p.partition_position
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| (i + 1).to_string()),
                        ),
                )
                .child(
                    div()
                        .w(px(160.0))
                        .flex_shrink_0()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text))
                        .truncate()
                        .child(p.partition_name.clone()),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(p.tablespace_name.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .w(px(104.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .truncate()
                        .child(p.compression.clone().unwrap_or_else(|| "-".into())),
                )
                .child(
                    div()
                        .w(px(108.0))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(
                            p.num_rows
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| "-".into()),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(ThemeTokens::color(tokens.code_type))
                        .truncate()
                        .child(p.high_value.clone().unwrap_or_else(|| "-".into())),
                )
        });

        let metrics_strip = div()
            .w_full()
            .p(px(SPACE_MD))
            .rounded(ThemeTokens::radius_lg())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge("TABLESPACE", tokens.object_table, tokens))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(st.tablespace_name.clone().unwrap_or_else(|| "-".into())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge("NUM_ROWS", tokens.code_number, tokens))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_size(px(FONT_MD))
                            .text_color(ThemeTokens::color(tokens.code_number))
                            .child(
                                st.num_rows
                                    .map(|n| n.to_string())
                                    .unwrap_or_else(|| "-".into()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .child(tinted_badge(
                        if st.partitioned {
                            "PARTITIONED"
                        } else {
                            "NON-PART"
                        },
                        if st.partitioned {
                            tokens.object_matview
                        } else {
                            tokens.text_muted
                        },
                        tokens,
                    ))
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(format_oracle_partition_count(st.partitions.len(), locale)),
                    ),
            );

        div()
            .id("od-oracle-storage-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(metrics_strip)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(ObjectDetailMsg::OracleStorageParamsTitle.get(locale)),
                            )
                            .children(kv.into_iter().enumerate().map(|(ix, (k, v))| {
                                div()
                                    .px(px(SPACE_SM))
                                    .py(px(SPACE_MD))
                                    .bg(ThemeTokens::color(if ix % 2 == 1 {
                                        tokens.table_stripe
                                    } else {
                                        tokens.surface
                                    }))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(k),
                                    )
                                    .child(
                                        div()
                                            .font_family(active_mono_font())
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(v),
                                    )
                            })),
                    )
                    .when(st.partitioned || !st.partitions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_MD))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format_oracle_partition_list_heading(
                                                    st.partitions.len(),
                                                    locale,
                                                )),
                                        )
                                        .when_some(st.partitioning_type.clone(), |d2, ptype| {
                                            d2.child(pill_badge(
                                                ptype,
                                                tokens.primary,
                                                tokens.primary_soft,
                                            ))
                                        }),
                                )
                                .child(if st.partitions.is_empty() {
                                    div()
                                        .py(px(SPACE_MD))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(
                                            ObjectDetailMsg::OracleNoPartitionsDetail.get(locale),
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .border_y_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            table_head_strip(tokens)
                                                .child(div().w(px(36.0)).flex_shrink_0().child("#"))
                                                .child(
                                                    div()
                                                        .w(px(160.0))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .child(
                                                            ObjectDetailMsg::PartHeaderName
                                                                .get(locale),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(120.0))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .child(
                                                            ObjectDetailMsg::PartHeaderTablespace
                                                                .get(locale),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(104.0))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .child(
                                                            ObjectDetailMsg::PartHeaderCompression
                                                                .get(locale),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(108.0))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .child(
                                                            ObjectDetailMsg::PartHeaderEstRows
                                                                .get(locale),
                                                        ),
                                                )
                                                .child(
                                                    div().flex_1().min_w_0().truncate().child(
                                                        ObjectDetailMsg::PartHeaderHighValue
                                                            .get(locale),
                                                    ),
                                                ),
                                        )
                                        .children(partition_rows)
                                        .into_any_element()
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_mysql_props_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(ref form) = self.mysql_props else {
            return PanelEmpty::render(
                IconName::Settings,
                ObjectDetailMsg::MysqlNotSupported.get(locale),
                None,
                tokens,
            )
            .into_any_element();
        };

        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("od-mysql-props-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(SPACE_XL))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(880.0))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_LG))
                            .child(group_header(
                                ObjectDetailMsg::MysqlSectionTitle.get(locale),
                                None,
                                None,
                                tokens,
                            ))
                            .when(!form.loaded_ok, |d| {
                                let msg = match &form.load_error {
                                    Some(detail) => format!(
                                        "{} ({detail})",
                                        ObjectDetailMsg::MysqlPropsLoadFailedHint.get(locale)
                                    ),
                                    None => ObjectDetailMsg::MysqlPropsLoadFailedHint
                                        .get(locale)
                                        .to_string(),
                                };
                                d.child(inline_feedback_banner(false, msg, tokens))
                            })
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        ObjectDetailMsg::MysqlLabelEngine.get(locale),
                                        Input::new(&form.engine).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        ObjectDetailMsg::MysqlLabelAutoInc.get(locale),
                                        Input::new(&form.auto_increment).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        ObjectDetailMsg::MysqlLabelCharset.get(locale),
                                        Input::new(&form.charset).into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        ObjectDetailMsg::MysqlLabelCollation.get(locale),
                                        Input::new(&form.collation).into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                            .child(labeled_field(
                                ObjectDetailMsg::MysqlLabelComment.get(locale),
                                Input::new(&form.table_comment).into_any_element(),
                                None,
                                tokens,
                            ))
                            .when_some(form.error.clone(), |d, err| {
                                d.child(inline_feedback_banner(false, err, tokens))
                            })
                            .when_some(form.preview_editor.clone(), |d, ed| {
                                d.child(
                                    div()
                                        .h(px(140.0))
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(ThemeTokens::color(tokens.surface))
                                        .border_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .child(
                                            Editor::new(&ed)
                                                .h_full()
                                                .appearance(false)
                                                .bordered(false)
                                                .readonly(true),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                action_bar(tokens)
                    .child(
                        Button::new("mysql-props-preview")
                            .secondary()
                            .icon(IconName::Eye)
                            .label(ObjectDetailMsg::BtnPreviewAlterTable.get(locale))
                            .disabled(form.busy || !form.loaded_ok)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.preview_mysql_props(window, cx);
                            })),
                    )
                    .child(
                        Button::new("mysql-props-exec")
                            .primary()
                            .icon(IconName::Save)
                            .label(ObjectDetailMsg::BtnExecPropsChange.get(locale))
                            .loading(form.busy)
                            .disabled(form.busy || !form.loaded_ok)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.execute_mysql_props(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_relations_tab(
        &self,
        detail: &ObjectDetail,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let render_fk_list = |prefix: &'static str, fks: &[ForeignKeyInfo], inbound: bool| {
            let items =
                fks.iter().enumerate().map(|(i, fk)| {
                    let target_schema = fk.referenced_schema.clone();
                    let target_table = fk.referenced_table.clone();
                    let target_table_for_data = target_table.clone();
                    let target_schema_for_data = target_schema.clone();
                    let (lhs_text, rhs_text) = if inbound {
                        (
                            format!("{}.{}", fk.referenced_table, fk.referenced_column),
                            format!("{}.{}", detail.name, fk.column),
                        )
                    } else {
                        (
                            format!("{}.{}", detail.name, fk.column),
                            format!("{}.{}", fk.referenced_table, fk.referenced_column),
                        )
                    };
                    div()
                        .py(px(SPACE_MD))
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(key_badge("FK", tokens))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.primary))
                                                .child(lhs_text),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text_muted))
                                                .child("→"),
                                        )
                                        .child(key_badge("PK", tokens))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.warning))
                                                .child(rhs_text),
                                        ),
                                )
                                .when_some(fk.name.clone(), |d, cname| {
                                    d.child(
                                        div().flex().items_center().gap(px(SPACE_XS)).child(
                                            div()
                                                .px(px(SPACE_XS))
                                                .rounded(ThemeTokens::radius_xs())
                                                .bg(ThemeTokens::color(tokens.kbd_bg))
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(cname),
                                        ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .child(
                                    Button::new(gpui_kit::SharedString::from(format!(
                                        "{prefix}-data-{i}"
                                    )))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Table2)
                                    .label(ObjectDetailMsg::InlineOpenData.get(locale))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_table_data(
                                            target_schema_for_data.clone(),
                                            target_table_for_data.clone(),
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    Button::new(gpui_kit::SharedString::from(format!(
                                        "{prefix}-struct-{i}"
                                    )))
                                    .ghost()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .label(ObjectDetailMsg::BtnViewStructure.get(locale))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_table_detail(
                                            target_schema.clone(),
                                            target_table.clone(),
                                            cx,
                                        );
                                    })),
                                ),
                        )
                });

            div().flex().flex_col().children(items)
        };

        div()
            .id("od-relations-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(SPACE_XL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XL))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(tinted_badge("↗ OUTBOUND", tokens.primary, tokens))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_outbound_fk_heading(
                                                detail.foreign_keys.len(),
                                                locale,
                                            )),
                                    ),
                            )
                            .child(if detail.foreign_keys.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(ObjectDetailMsg::EmptyOutboundFk.get(locale))
                                    .into_any_element()
                            } else {
                                render_fk_list("fk-out", &detail.foreign_keys, false)
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(tinted_badge("↙ INBOUND", tokens.object_matview, tokens))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format_inbound_fk_heading(
                                                self.incoming_fks.len(),
                                                locale,
                                            )),
                                    ),
                            )
                            .child(if self.incoming_fks.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(ObjectDetailMsg::EmptyInboundFk.get(locale))
                                    .into_any_element()
                            } else {
                                render_fk_list("fk-in", &self.incoming_fks, true).into_any_element()
                            }),
                    ),
            )
    }

    fn render_ddl_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let db_type = self.db_type(cx);
        let line_cnt = if self.ddl_text.is_empty() {
            0
        } else {
            self.ddl_text.lines().count()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                sub_toolbar(tokens)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(db_type_badge_for(db_type, locale, tokens))
                            .child(object_type_badge(None, "READ-ONLY DDL", tokens))
                            .when(line_cnt > 0, |d| {
                                d.child(
                                    div()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(format_ddl_line_count(line_cnt, locale)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                zql_tool_button(
                                    "od-copy-ddl",
                                    IconName::Copy,
                                    Some(ObjectDetailMsg::BtnCopyDdl.get(locale).into()),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let loc = this.app_state.read(cx).locale();
                                        let tab_id = this.tab_id();
                                        copy_text_to_clipboard(this.ddl_text.clone(), cx);
                                        this.app_state.update(cx, |s, cx| {
                                            s.set_tab_status(
                                                &tab_id,
                                                WorkspaceStatus {
                                                    kind: StatusKind::Success,
                                                    text: ObjectDetailMsg::StatusCopiedDdl
                                                        .get(loc)
                                                        .into(),
                                                    detail: None,
                                                },
                                                cx,
                                            );
                                        });
                                    },
                                )),
                            )
                            .child(
                                Button::new("od-open-sql-ddl")
                                    .secondary()
                                    .small()
                                    .icon(IconName::FileCode)
                                    .label(ObjectDetailMsg::BtnOpenInSql.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_ddl_in_sql(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(ThemeTokens::color(tokens.surface))
                    .overflow_hidden()
                    .child(if let Some(ref ed) = self.ddl_editor {
                        Editor::new(ed)
                            .h_full()
                            .appearance(false)
                            .bordered(false)
                            .readonly(true)
                            .into_any_element()
                    } else {
                        PanelEmpty::render(
                            IconName::FileCode,
                            ObjectDetailMsg::EmptyDdl.get(locale),
                            None,
                            tokens,
                        )
                        .into_any_element()
                    }),
            )
    }
}

impl Render for ObjectDetailWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let db_type = self.db_type(cx);
        let tabs = visible_detail_tabs(db_type);
        let designer_dirty = self.designer_dirty;
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let open_data_is_primary = !matches!(
            self.active_tab,
            ObjectDetailTab::Designer | ObjectDetailTab::MySqlProperties
        );

        let col_count = self.detail.as_ref().map(|d| d.columns.len());
        let idx_count = self.detail.as_ref().map(|d| d.indexes.len());
        let rel_count = self
            .detail
            .as_ref()
            .map(|d| d.foreign_keys.len() + self.incoming_fks.len());
        let entity_menu = cx.entity().clone();

        // Single unified identity & action header (`TOOLBAR_HEIGHT = 36px`), zero duplicate title rows in narrow mode,
        // destructive `删除表` tucked at the bottom of the `…` overflow menu per Winc guidelines.
        let summary_bar = {
            let pk_label = self
                .detail
                .as_ref()
                .filter(|d| !d.primary_keys.is_empty())
                .map(|d| format!("PK: {}", d.primary_keys.join(", ")));
            let fk_total = self
                .detail
                .as_ref()
                .map(|d| d.foreign_keys.len() + self.incoming_fks.len());
            let obj_type = self
                .detail
                .as_ref()
                .map(|d| {
                    if d.object_type.is_empty() {
                        "TABLE".to_string()
                    } else {
                        d.object_type.clone()
                    }
                })
                .unwrap_or_else(|| "TABLE".to_string());
            let display_name = self
                .detail
                .as_ref()
                .map(|d| d.name.clone())
                .unwrap_or_else(|| self.object_name.clone());
            let display_schema = self
                .detail
                .as_ref()
                .and_then(|d| d.schema_name.clone())
                .or_else(|| self.schema_name.clone());
            let remarks = self
                .detail
                .as_ref()
                .and_then(|d| d.remarks.as_deref())
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(ToString::to_string);

            let ent_more = entity_menu.clone();
            let more_menu_btn = zql_icon_button("od-more-actions", IconName::Ellipsis)
                .tooltip(ObjectDetailMsg::TooltipLifecycleMenu.get(locale))
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    let e_create = ent_more.clone();
                    let e_rename = ent_more.clone();
                    let e_drop = ent_more.clone();
                    menu.min_w(px(200.0))
                        .item(
                            PopupMenuItem::new(ObjectDetailMsg::MenuCreateTable.get(locale))
                                .icon(IconName::Plus)
                                .on_click(move |_, window, cx| {
                                    e_create.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Create, window, cx);
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new(ObjectDetailMsg::MenuRenameTable.get(locale))
                                .icon(IconName::Pencil)
                                .on_click(move |_, window, cx| {
                                    e_rename.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Rename, window, cx);
                                    });
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(ObjectDetailMsg::MenuDropTable.get(locale))
                                .icon(IconName::Trash)
                                .danger()
                                .on_click(move |_, window, cx| {
                                    e_drop.update(cx, |this, cx| {
                                        this.open_lifecycle(TableLifecycleMode::Drop, window, cx);
                                    });
                                }),
                        )
                });

            let (tbl_fg, tbl_bg, tbl_border) = tokens.badge_tint(tokens.object_table);
            workspace_toolbar(&tokens)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .size(px(CONTROL_SM))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(tbl_bg)
                                .border_1()
                                .border_color(tbl_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(
                                    Icon::new(IconName::Table)
                                        .size(px(ICON_SM))
                                        .text_color(tbl_fg),
                                ),
                        )
                        .child(
                            div()
                                .max_w(px(240.0))
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(display_name),
                        )
                        .child(object_type_badge(None, obj_type, &tokens))
                        .child(db_type_badge_for(db_type, locale, &tokens))
                        .when_some(display_schema, |el, sc| {
                            el.child(tinted_badge(sc, tokens.text_secondary, &tokens))
                        })
                        .when_some(pk_label, |el, pk| {
                            el.child(tinted_badge(pk, tokens.warning, &tokens))
                        })
                        .when_some(remarks, |el, r| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(r),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .when_some(
                            col_count.zip(idx_count).zip(fk_total),
                            |el, ((cc, ic), fkc)| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(format_summary_counts(cc, ic, fkc, locale)),
                                )
                            },
                        )
                        .when(!is_docked, |d| {
                            let mut open_btn = Button::new("od-open-data")
                                .small()
                                .icon(IconName::Table2)
                                .label(ObjectDetailMsg::DockOpenData.get(locale))
                                .tooltip(ObjectDetailMsg::InlineOpenData.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let sc = this.schema_name.clone();
                                    let name = this.object_name.clone();
                                    this.open_table_data(sc, name, cx);
                                }));
                            open_btn = if open_data_is_primary {
                                open_btn.primary()
                            } else {
                                open_btn.secondary()
                            };
                            d.child(hairline_v(14.0, &tokens))
                                .child(open_btn)
                                .child(
                                    zql_icon_button("od-open-ddl-inline", IconName::FileCode)
                                        .tooltip(ObjectDetailMsg::DockOpenDdl.get(locale))
                                        .disabled(self.ddl_text.is_empty())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_ddl_in_sql(cx);
                                        })),
                                )
                                .child(
                                    zql_icon_button("od-refresh", IconName::RefreshCw)
                                        .tooltip(
                                            ObjectDetailMsg::TooltipRefreshStructure.get(locale),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reload(window, cx);
                                        })),
                                )
                        })
                        .child(more_menu_btn),
                )
        };

        let tab_bar =
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .children(tabs.iter().enumerate().map(|(ix, &t)| {
                    let active = t == self.active_tab;
                    let (tab_icon, tab_title, tab_cnt, tab_accent) = match t {
                        ObjectDetailTab::Columns => (
                            Some(IconName::Table2),
                            ObjectDetailMsg::TabColumns.get(locale),
                            col_count,
                            tokens.object_table,
                        ),
                        ObjectDetailTab::Indexes => (
                            Some(IconName::Key),
                            ObjectDetailMsg::TabIndexes.get(locale),
                            idx_count,
                            tokens.object_routine,
                        ),
                        ObjectDetailTab::OracleStorage => (
                            Some(IconName::Database),
                            ObjectDetailMsg::TabOracleStorage.get(locale),
                            None,
                            tokens.object_trigger,
                        ),
                        ObjectDetailTab::MySqlProperties => (
                            Some(IconName::Settings),
                            ObjectDetailMsg::TabMySqlProperties.get(locale),
                            None,
                            tokens.object_matview,
                        ),
                        ObjectDetailTab::Relations => (
                            Some(IconName::Link),
                            ObjectDetailMsg::TabRelations.get(locale),
                            rel_count,
                            tokens.primary,
                        ),
                        ObjectDetailTab::Ddl => (
                            Some(IconName::FileCode),
                            ObjectDetailMsg::TabDdl.get(locale),
                            None,
                            tokens.code_keyword,
                        ),
                        ObjectDetailTab::Designer => (
                            Some(IconName::Pencil),
                            ObjectDetailMsg::TabDesigner.get(locale),
                            None,
                            tokens.primary,
                        ),
                    };
                    accent_sub_tab_pill(
                        ("object-detail-tab", ix),
                        tab_icon,
                        tab_title,
                        tab_cnt,
                        t == ObjectDetailTab::Designer && designer_dirty,
                        active,
                        tab_accent,
                        &tokens,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = t;
                        this.sync_header_dock(cx);
                        cx.notify();
                    }))
                }));

        let content = if self.loading {
            PanelLoading::render(ObjectDetailMsg::LoadingStructure.get(locale), &tokens)
                .into_any_element()
        } else if let Some(ref err) = self.error {
            div()
                .p(px(SPACE_XL))
                .child(ErrorBanner::render_for(
                    "od-retry",
                    err.clone(),
                    Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    locale,
                    &tokens,
                ))
                .into_any_element()
        } else if let Some(detail) = self.detail.clone() {
            match self.active_tab {
                ObjectDetailTab::Columns => self
                    .render_columns_tab(&detail, &tokens, locale)
                    .into_any_element(),
                ObjectDetailTab::Indexes => self
                    .render_indexes_tab(&detail, &tokens, locale)
                    .into_any_element(),
                ObjectDetailTab::OracleStorage => self
                    .render_oracle_storage_tab(&tokens, locale)
                    .into_any_element(),
                ObjectDetailTab::MySqlProperties => self
                    .render_mysql_props_tab(&tokens, locale, cx)
                    .into_any_element(),
                ObjectDetailTab::Relations => self
                    .render_relations_tab(&detail, &tokens, locale, cx)
                    .into_any_element(),
                ObjectDetailTab::Ddl => self.render_ddl_tab(&tokens, locale, cx).into_any_element(),
                ObjectDetailTab::Designer => {
                    if let Some(ref designer) = self.designer {
                        designer.clone().into_any_element()
                    } else {
                        PanelEmpty::render(
                            IconName::TableProperties,
                            ObjectDetailMsg::DesignerNotInitialized.get(locale),
                            None,
                            &tokens,
                        )
                        .into_any_element()
                    }
                }
            }
        } else {
            PanelEmpty::render(
                IconName::Table,
                ObjectDetailMsg::EmptyTableDetail.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        };

        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .child(summary_bar)
            .child(sub_toolbar(&tokens).child(tab_bar))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(content),
            )
            .when_some(self.lifecycle_panel.clone(), |d, panel| d.child(panel))
    }
}

/// Format Oracle extent byte sizes cleanly for display.
pub fn format_oracle_bytes(bytes: i64) -> String {
    if bytes < 0 {
        return "-".into();
    }
    const KB: i64 = 1024;
    const MB: i64 = 1024 * 1024;
    const GB: i64 = 1024 * 1024 * 1024;
    if bytes >= GB {
        format!("{:.2} GB ({bytes} B)", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB ({bytes} B)", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB ({bytes} B)", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialect_tabs_gate_oracle_storage_and_mysql_properties() {
        let mysql_tabs = visible_detail_tabs(DbType::MySql);
        assert!(mysql_tabs.contains(&ObjectDetailTab::MySqlProperties));
        assert!(!mysql_tabs.contains(&ObjectDetailTab::OracleStorage));

        let oracle_tabs = visible_detail_tabs(DbType::Oracle);
        assert!(oracle_tabs.contains(&ObjectDetailTab::OracleStorage));
        assert!(!oracle_tabs.contains(&ObjectDetailTab::MySqlProperties));

        let pg_tabs = visible_detail_tabs(DbType::PostgreSql);
        assert!(!pg_tabs.contains(&ObjectDetailTab::OracleStorage));
        assert!(!pg_tabs.contains(&ObjectDetailTab::MySqlProperties));
        assert!(pg_tabs.contains(&ObjectDetailTab::Designer));
        assert_eq!(
            ObjectDetailTab::Designer.label_for(true, Locale::ZhCn),
            "表设计器 *"
        );
        assert_eq!(
            ObjectDetailTab::Designer.label_for(false, Locale::ZhCn),
            "表设计器"
        );
        assert_eq!(
            ObjectDetailTab::Designer.label_for(true, Locale::ZhTw),
            "資料表設計器 *"
        );
        assert_eq!(
            ObjectDetailTab::Designer.label_for(false, Locale::ZhTw),
            "資料表設計器"
        );
        assert_eq!(
            ObjectDetailTab::Designer.label_for(true, Locale::En),
            "Designer *"
        );
        assert_eq!(
            ObjectDetailTab::Designer.label_for(false, Locale::En),
            "Designer"
        );
        for &loc in Locale::ALL {
            for tab in [
                ObjectDetailTab::Columns,
                ObjectDetailTab::Indexes,
                ObjectDetailTab::OracleStorage,
                ObjectDetailTab::MySqlProperties,
                ObjectDetailTab::Relations,
                ObjectDetailTab::Ddl,
                ObjectDetailTab::Designer,
            ] {
                let lbl = tab.label_with_counts_for(Some(4), Some(2), Some(1), true, loc);
                assert!(!lbl.is_empty());
                if loc == Locale::En {
                    assert!(
                        !zql_core::i18n::contains_cjk(&lbl),
                        "CJK leaked into English tab label: {lbl}"
                    );
                }
            }
        }
    }

    #[test]
    fn p2_08_mysql_props_diff_preserves_untouched_comment_and_validates_auto_increment() {
        let baseline = MySqlTableProperties {
            engine: Some("InnoDB".into()),
            charset: Some("utf8mb4".into()),
            collation: Some("utf8mb4_unicode_ci".into()),
            auto_increment: Some(100),
            table_comment: Some("Original comment".into()),
        };

        // Modifying only ENGINE must NOT re-send table_comment
        let change = build_mysql_props_change_checked(
            Some("shop".into()),
            "orders".into(),
            &baseline,
            "MyISAM",
            "utf8mb4",
            "utf8mb4_unicode_ci",
            "100",
            "Original comment",
            Locale::En,
        )
        .expect("valid engine change");
        assert_eq!(change.engine.as_deref(), Some("MyISAM"));
        assert_eq!(change.charset, None);
        assert_eq!(change.collation, None);
        assert_eq!(change.auto_increment, None);
        assert_eq!(change.table_comment, None);

        // Explicitly changing comment emits Some(...)
        let change_cmt = build_mysql_props_change_checked(
            None,
            "orders".into(),
            &baseline,
            "InnoDB",
            "utf8mb4",
            "utf8mb4_unicode_ci",
            "200",
            "",
            Locale::En,
        )
        .expect("valid comment clear + auto_increment update");
        assert_eq!(change_cmt.auto_increment, Some(200));
        assert_eq!(change_cmt.table_comment.as_deref(), Some(""));

        // Invalid or non-positive auto_increment MUST return Err instead of silently ignoring
        for bad in ["0", "-5", "abc", "12.5"] {
            assert!(
                build_mysql_props_change_checked(
                    None,
                    "orders".into(),
                    &baseline,
                    "InnoDB",
                    "utf8mb4",
                    "utf8mb4_unicode_ci",
                    bad,
                    "Original comment",
                    Locale::En,
                )
                .is_err(),
                "expected invalid auto_increment '{bad}' to fail"
            );
        }
    }

    #[test]
    fn formats_oracle_extent_bytes_cleanly() {
        assert_eq!(format_oracle_bytes(512), "512 B");
        assert_eq!(format_oracle_bytes(65_536), "64.0 KB (65536 B)");
        assert_eq!(format_oracle_bytes(1_048_576), "1.00 MB (1048576 B)");
        assert_eq!(format_oracle_bytes(-1), "-");
    }
}
