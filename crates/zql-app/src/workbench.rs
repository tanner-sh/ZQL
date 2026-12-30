use crate::i18n::{self, AppMsg};
use crate::menus::{
    AboutZql, CheckUpdates, CloseWindow, HideApp, HideOtherApps, InstallZqlCli, MinimizeWindow,
    NewCommandWindow, OpenAuditMgmt, OpenBackupsMgmt, OpenConnectionsMgmt, OpenDataDir,
    OpenDataSearchMgmt, OpenDiagnosticsMgmt, OpenLogsDir, OpenMcpMgmt, OpenMigrationMgmt,
    OpenSchemaDiffMgmt, QuitApp, ShowAllApps, ZoomWindow, install_zql_cli_for,
    open_directory_in_os_for, parse_management_section, sync_menus,
};
use crate::runtime::DesktopShutdownHandle;
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, Entity, FocusHandle, Focusable, FontFallbacks,
    InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{Icon, tooltip::Tooltip},
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::runtime::Runtime;
use zql_core::i18n::{Locale, current_locale};
use zql_core::{Environment, ManagementSection, SchemaObjectKind, StatusKind, WorkspaceStatus};
use zql_engine::CompleteSchemaCatalog;
use zql_ops::{ActiveOperationItem, AppServices, BackendEvent, OperationKind};
use zql_ui_mgmt::{ManagementDrawerView, WorkspaceToolView};
use zql_ui_shell::{
    ActiveOperations, AppState, BackgroundTaskSummary, BackgroundTaskTarget,
    BackgroundTasksPopoverView, CaseTransform, CatalogObjectItem, CellViewerModal,
    CommandPaletteModal, ConfirmationPrompt, DocumentTab, DocumentTabId, DocumentTabStripView,
    EditorTextEdit, ExplorerColumnItem, FONT_LG, FONT_MD, FONT_SM, HeaderDockState, HeaderDockView,
    ICON_MD, MoveLineDirection, NotificationTab, ObjectSearchModal, ROW_LIST, ResourceExplorerView,
    SHELL_INSET, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, SchemaCatalog, SettingsSection,
    TAB_STRIP_HEIGHT, ThemeTokens, TypedConfirmationModal, WorkbenchEvent, WorkspaceStatusBarView,
    apply_editor_text_edit, background_task_target, compute_delete_line,
    compute_duplicate_line_or_selection, compute_join_lines, compute_move_lines,
    compute_toggle_block_comment, compute_toggle_line_comment, compute_transform_case,
    connection_avatar, connection_env_badge, focused_code_editor,
    i18n::explorer::format_table_structure_tab_title,
    i18n::shell::format_sql_tab_title,
    is_staging_tags, is_system_schema, kbd_chip, normalize_schema_key, open_editor_search,
    open_search_on_focused_input, readonly_badge_for, resolve_effective_default_schema,
    shortcuts::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseActiveTab, CloseModal, DeleteLine,
        DuplicateLine, ExecuteScript, ExecuteSql, FindInEditor, FindReplace, FormatSql, JoinLines,
        MoveLineDown, MoveLineUp, NewSqlTab, OpenCommandPalette, OpenManagementCenter,
        OpenObjectSearch, RefreshExplorer, SaveActiveTab, ToggleBlockComment, ToggleCase,
        ToggleExplorer, ToggleLineComment, ToggleTheme,
    },
    zql_brand_emblem,
};
use zql_ui_sql::{
    CommandConsoleView, SqlFileCancelHook, SqlFileCancelTarget, SqlFileSubmitRequest,
    SqlWorkspaceView,
};
use zql_ui_table::{
    ObjectDetailWorkspaceView, SchemaObjectManagerView, TableLifecycleEvent, TableLifecycleMode,
    TableLifecyclePanel, TableWorkspaceView,
};

/// 将引擎层 `CompleteSchemaCatalog`（`objects` + 缓存的 `schema_objects`）聚合转换为无截断共享
/// `SchemaCatalog`：零重复 `VIEW` 查库，O(N) `push_items_dedup` 去重，且始终置
/// `objects_loaded = true`、`has_more = false`、`truncated = false`。
pub(crate) fn build_schema_catalog_from_complete(
    connection_id: i64,
    active_schema: Option<String>,
    schemas: Vec<String>,
    complete: &CompleteSchemaCatalog,
) -> SchemaCatalog {
    let resolved_schema = active_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            complete
                .schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| complete.objects.first().and_then(|o| o.schema_name.clone()))
        .or_else(|| {
            complete
                .schema_objects
                .first()
                .and_then(|o| o.schema_name.clone())
        });

    let mut cat = SchemaCatalog {
        active_schema: resolved_schema.clone(),
        schemas,
        objects_loaded: true,
        remarks_loaded: false,
        truncated: false,
        loading: false,
        loading_more: false,
        error: None,
        page: 0,
        page_size: 0,
        total_count: 0,
        has_more: false,
        loaded_keyword: String::new(),
        ..Default::default()
    };

    let mut items = Vec::with_capacity(complete.objects.len() + complete.schema_objects.len());
    for obj in complete.objects.iter() {
        let schema = obj.schema_name.clone().or_else(|| resolved_schema.clone());
        let upper = obj.object_type.to_ascii_uppercase();
        let kind = match upper.as_str() {
            "VIEW" => Some(SchemaObjectKind::View),
            "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => Some(SchemaObjectKind::MaterializedView),
            "SEQUENCE" => Some(SchemaObjectKind::Sequence),
            "TRIGGER" => Some(SchemaObjectKind::Trigger),
            "PROCEDURE" => Some(SchemaObjectKind::Procedure),
            "FUNCTION" => Some(SchemaObjectKind::Function),
            _ => None,
        };
        items.push(CatalogObjectItem {
            connection_id,
            schema,
            name: obj.name.clone(),
            object_type: obj.object_type.clone(),
            kind,
            comment: obj.remarks.clone(),
        });
    }
    for sobj in complete.schema_objects.iter() {
        let obj_type = match sobj.kind {
            SchemaObjectKind::View => "VIEW",
            SchemaObjectKind::MaterializedView => "MATERIALIZED_VIEW",
            SchemaObjectKind::Sequence => "SEQUENCE",
            SchemaObjectKind::Trigger => "TRIGGER",
            SchemaObjectKind::Procedure => "PROCEDURE",
            SchemaObjectKind::Function => "FUNCTION",
        };
        items.push(CatalogObjectItem {
            connection_id,
            schema: sobj.schema_name.clone().or_else(|| resolved_schema.clone()),
            name: sobj.name.clone(),
            object_type: obj_type.to_string(),
            kind: Some(sobj.kind),
            comment: sobj.subtype.clone(),
        });
    }
    cat.push_items_dedup(items);
    cat.total_count = cat.loaded_count();
    cat
}

/// 仅依赖 `AppState::namespaces` 判断是否需要为连接拉取命名空间列表（绝不读取/构造空壳 `SchemaCatalog`）。
/// 未加载或上次处于 `error` 状态且当前无在途请求时返回 `true`（切页签/切连接自动重试）。
pub(crate) fn should_fetch_connection_namespaces(state: &AppState, connection_id: i64) -> bool {
    match state.connection_namespaces(connection_id) {
        None => true,
        Some(ns) => !ns.loading && ns.error.is_some(),
    }
}

/// 仅当侧栏「显示对象注释」开关打开、对应共享目录已加载对象、尚未回填注释且无在途请求时返回 `true`。
#[allow(dead_code)]
pub(crate) fn should_load_explorer_object_remarks(
    state: &AppState,
    remarks_loading_keys: &HashSet<(i64, String)>,
    connection_id: i64,
    schema: Option<&str>,
) -> bool {
    if !state.explorer_show_comments {
        return false;
    }
    let key = (connection_id, normalize_schema_key(schema));
    if remarks_loading_keys.contains(&key) {
        return false;
    }
    state
        .schema_catalog_ref(connection_id, schema)
        .is_some_and(|cat| {
            cat.objects_loaded && !cat.remarks_loaded && !cat.loading && cat.error.is_none()
        })
}

/// 查找可零查库直接复用的完整共享目录快照：
/// - `force_reload == true`（显式失效/手动刷新）时**强制返回 `None`**，跳过前端缓存短路，
///   防止并发 `SqlEditorView` 在失效窗口期内写回的旧目录阻断手动刷新；
/// - `force_reload == false`（被动切连接/切 Schema）且存在显式非空 Schema 时，返回完整就绪的共享快照。
pub(crate) fn find_reusable_cached_catalog(
    state: &AppState,
    connection_id: i64,
    requested_schema: Option<&str>,
    force_reload: bool,
) -> Option<Arc<SchemaCatalog>> {
    if force_reload {
        return None;
    }
    let req_sc = requested_schema.map(str::trim).filter(|s| !s.is_empty())?;
    let key = (connection_id, normalize_schema_key(Some(req_sc)));
    state
        .schema_catalogs
        .get(&key)
        .filter(|c| c.objects_loaded && !c.loading && c.error.is_none())
        .cloned()
}

/// 判断收到 `MetadataInvalidated { connection_id, schema }` 后是否应当刷新左侧对象树：
/// 仅当连接与左侧当前浏览连接一致，且（失效 `schema == None` 或与左侧当前浏览 Schema 规范化后匹配）时返回 `true`。
pub(crate) fn should_refresh_explorer_on_invalidation(
    active_connection_id: Option<i64>,
    explorer_schema: Option<&str>,
    active_catalog_schema: Option<&str>,
    invalidated_connection_id: i64,
    invalidated_schema: Option<&str>,
) -> bool {
    if active_connection_id != Some(invalidated_connection_id) {
        return false;
    }
    let inv_key = normalize_schema_key(invalidated_schema);
    if inv_key.is_empty() {
        return true;
    }
    let exp_key = normalize_schema_key(explorer_schema.or(active_catalog_schema));
    exp_key.is_empty() || exp_key == inv_key
}

/// 防止对同一 `(connection_id, schema)` 在非强制刷新路径下重复并发发起目录拉取（P2-10）。
pub(crate) fn is_same_catalog_load_in_flight(
    state: &AppState,
    connection_id: i64,
    requested_schema: Option<&str>,
    force_reload: bool,
) -> bool {
    if force_reload {
        return false;
    }
    state.catalogs.get(&connection_id).is_some_and(|c| {
        c.loading
            && normalize_schema_key(c.active_schema.as_deref())
                == normalize_schema_key(requested_schema)
    })
}

/// 收到 `WorkbenchEvent::ConnectionsChanged` 后判断是否需要补发目录刷新（P2-10）：
/// - 若活动连接正在加载（如刚由同批次 `SelectConnection` 触发），返回 `None` 避免重复并发刷新；
/// - 若活动连接当前 `explorer_schema` 已就绪且无错误，返回 `None`；
/// - 若活动连接尚无目录或处于错误状态（例如修复连接配置或归档导入后），返回 `Some((cid, schema, force_reload))`。
pub(crate) fn should_refresh_catalog_on_connections_changed(
    state: &AppState,
) -> Option<(i64, Option<String>, bool)> {
    let cid = state.active_connection_id?;
    if state.catalogs.get(&cid).is_some_and(|c| c.loading) {
        return None;
    }
    let schema = state.explorer_schema.clone();
    let has_error = state.catalogs.get(&cid).is_some_and(|c| c.error.is_some());
    if has_error {
        return Some((cid, schema, true));
    }
    let already_loaded = state
        .schema_catalog_ref(cid, schema.as_deref())
        .is_some_and(|c| c.objects_loaded && !c.loading && c.error.is_none());
    if already_loaded {
        None
    } else {
        Some((cid, schema, false))
    }
}

/// 判断是否应拦截工作区全局快捷键（P1-6 / UI-02）。
pub(crate) fn should_block_workspace_shortcut(state: &AppState, lifecycle_open: bool) -> bool {
    state.has_blocking_overlay() || lifecycle_open
}

/// 判断是否应拦截命令面板 / 对象检索快捷键（允许两个面板互切/关闭，但禁止盖在确认框/抽屉/弹窗上）。
pub(crate) fn should_block_palette_shortcut(state: &AppState, lifecycle_open: bool) -> bool {
    state.has_modal_blocking_palettes() || lifecycle_open
}

/// 同步重映射 `WorkbenchRootView` 内部以 `DocumentTabId` 为键的视图缓存与活动页签追踪（UI-15），
/// 避免表 Rename 或 Oracle 规范名 rekey 后重建孤立重复视图。
pub(crate) fn rekey_tab_view_map<V>(
    tab_views: &mut HashMap<DocumentTabId, V>,
    prev_active_tab_id: &mut Option<DocumentTabId>,
    old_id: &DocumentTabId,
    new_id: &DocumentTabId,
) -> bool {
    if old_id == new_id {
        return false;
    }
    let mut changed = false;
    if let Some(existing_view) = tab_views.remove(old_id) {
        tab_views.entry(new_id.clone()).or_insert(existing_view);
        changed = true;
    }
    if prev_active_tab_id.as_ref() == Some(old_id) {
        *prev_active_tab_id = Some(new_id.clone());
        changed = true;
    }
    changed
}

/// 将大文件 SQL 抽屉取消请求转发至 `OpsHub::coordinator` 真正中止在途任务（P1-1）。
/// 仅当后端实际命中并取消活跃任务时返回 `true`，便于抽屉在任务刚提交尚未注册进协调器时重试。
pub(crate) async fn cancel_sql_file_target(
    ops: &zql_ops::OpsHub,
    store: &zql_store::Store,
    target: &SqlFileCancelTarget,
) -> bool {
    let mut candidate_ops = Vec::new();
    if let Some(ref op_id) = target.operation_id
        && !op_id.trim().is_empty()
    {
        candidate_ops.push(op_id.clone());
    }
    if let Some(job_id) = target.job_id {
        let primary = format!("sqlfile:{job_id}");
        if !candidate_ops.contains(&primary) {
            candidate_ops.push(primary);
        }
        candidate_ops.push(format!("script:{job_id}"));
    }
    for op_id in &candidate_ops {
        if ops.coordinator.cancel(op_id).await {
            return true;
        }
    }

    // Fallback 1: scan active SqlFile operations on the target connection matching file name or job ID.
    let target_file_name = Path::new(&target.file_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string());
    let active_ops = ops
        .coordinator
        .active_tasks_for_connection(target.connection_id)
        .await;
    for item in active_ops {
        if item.kind != OperationKind::SqlFile {
            continue;
        }
        let matches_job = target
            .job_id
            .is_some_and(|id| item.id == format!("sqlfile:{id}"));
        let matches_file = target_file_name
            .as_deref()
            .is_some_and(|name| item.title == name);
        if (matches_job || matches_file) && ops.coordinator.cancel(&item.id).await {
            return true;
        }
    }

    // Fallback 2: query store for a matching RUNNING/QUEUED/PENDING job record if job_id wasn't resolved yet.
    if target.job_id.is_none()
        && let Ok(jobs) = store.list_sql_file_executions(Some(target.connection_id), 20)
    {
        for job in jobs {
            if matches!(
                job.status.trim().to_ascii_uppercase().as_str(),
                "RUNNING" | "QUEUED" | "PENDING"
            ) && job.file_path == target.file_path
            {
                let op_id = format!("sqlfile:{}", job.id);
                if ops.coordinator.cancel(&op_id).await {
                    return true;
                }
            }
        }
    }
    false
}

fn build_sql_file_cancel_hook(
    ops: Arc<zql_ops::OpsHub>,
    store: Arc<zql_store::Store>,
) -> SqlFileCancelHook {
    Arc::new(move |target: SqlFileCancelTarget| {
        let ops = ops.clone();
        let store = store.clone();
        Box::pin(async move { cancel_sql_file_target(&ops, &store, &target).await })
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogRequestToken {
    pub connection_id: i64,
    pub seq: u64,
    pub ns_seq: u64,
    pub conn_epoch: u64,
}

impl CatalogRequestToken {
    pub fn namespace_token(&self) -> NamespaceRequestToken {
        NamespaceRequestToken {
            connection_id: self.connection_id,
            seq: self.ns_seq,
            conn_epoch: self.conn_epoch,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamespaceRequestToken {
    pub connection_id: i64,
    pub seq: u64,
    pub conn_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemarksRequestToken {
    pub connection_id: i64,
    pub norm_schema: String,
    pub seq: u64,
    pub conn_epoch: u64,
    pub schema_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ColumnsRequestToken {
    pub connection_id: i64,
    pub norm_schema: String,
    pub table_lower: String,
    pub seq: u64,
    pub conn_epoch: u64,
    pub schema_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InvalidationToken {
    pub connection_id: i64,
    pub norm_schema: String,
    pub seq: u64,
    pub conn_epoch: u64,
}

/// 单调代数/序号守卫：统一防护异步目录、命名空间、表注释与表列加载，确保过时响应绝不覆写
/// 新数据、不置 `remarks_loaded = true`、不误删新请求的去重键（P1-2 / P1-3）。
#[derive(Default)]
pub(crate) struct MetadataRequestTracker {
    conn_epoch: HashMap<i64, u64>,
    schema_epoch: HashMap<(i64, String), u64>,
    invalidation_seq: HashMap<(i64, String), u64>,
    catalog_seq: HashMap<i64, u64>,
    namespace_seq: HashMap<i64, u64>,
    remarks_seq: HashMap<(i64, String), u64>,
    remarks_in_flight: HashMap<(i64, String), RemarksRequestToken>,
    columns_seq: HashMap<(i64, String, String), u64>,
}

impl MetadataRequestTracker {
    fn conn_epoch_of(&self, connection_id: i64) -> u64 {
        self.conn_epoch.get(&connection_id).copied().unwrap_or(0)
    }

    fn schema_epoch_of(&self, connection_id: i64, norm_schema: &str) -> u64 {
        self.schema_epoch
            .get(&(connection_id, norm_schema.to_string()))
            .copied()
            .unwrap_or(0)
    }

    pub fn begin_catalog(&mut self, connection_id: i64) -> CatalogRequestToken {
        let seq = {
            let e = self.catalog_seq.entry(connection_id).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        let ns_seq = {
            let e = self.namespace_seq.entry(connection_id).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        CatalogRequestToken {
            connection_id,
            seq,
            ns_seq,
            conn_epoch: self.conn_epoch_of(connection_id),
        }
    }

    pub fn is_catalog_current(&self, token: &CatalogRequestToken) -> bool {
        self.catalog_seq.get(&token.connection_id) == Some(&token.seq)
            && self.conn_epoch_of(token.connection_id) == token.conn_epoch
    }

    pub fn begin_namespaces(&mut self, connection_id: i64) -> NamespaceRequestToken {
        let seq = {
            let e = self.namespace_seq.entry(connection_id).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        NamespaceRequestToken {
            connection_id,
            seq,
            conn_epoch: self.conn_epoch_of(connection_id),
        }
    }

    pub fn is_namespace_current(&self, token: &NamespaceRequestToken) -> bool {
        self.namespace_seq.get(&token.connection_id) == Some(&token.seq)
            && self.conn_epoch_of(token.connection_id) == token.conn_epoch
    }

    pub fn is_remarks_in_flight(&self, connection_id: i64, schema: Option<&str>) -> bool {
        let key = (connection_id, normalize_schema_key(schema));
        self.remarks_in_flight.contains_key(&key)
    }

    pub fn should_load_remarks(
        &self,
        state: &AppState,
        connection_id: i64,
        schema: Option<&str>,
    ) -> bool {
        if !state.explorer_show_comments || self.is_remarks_in_flight(connection_id, schema) {
            return false;
        }
        state
            .schema_catalog_ref(connection_id, schema)
            .is_some_and(|cat| {
                cat.objects_loaded && !cat.remarks_loaded && !cat.loading && cat.error.is_none()
            })
    }

    pub fn begin_remarks(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> RemarksRequestToken {
        let norm_schema = normalize_schema_key(schema);
        let key = (connection_id, norm_schema.clone());
        let seq = {
            let e = self.remarks_seq.entry(key.clone()).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        let token = RemarksRequestToken {
            connection_id,
            norm_schema: norm_schema.clone(),
            seq,
            conn_epoch: self.conn_epoch_of(connection_id),
            schema_epoch: self.schema_epoch_of(connection_id, &norm_schema),
        };
        self.remarks_in_flight.insert(key, token.clone());
        token
    }

    /// 结束一次注释加载：仅当 `remarks_in_flight` 中仍是本次请求令牌时才移除去重键，
    /// 绝不误删新请求的去重键；仅当令牌仍为最新有效代数时返回 `true`（允许写回注释）。
    pub fn finish_remarks(&mut self, token: &RemarksRequestToken) -> bool {
        let key = (token.connection_id, token.norm_schema.clone());
        if self.remarks_in_flight.get(&key) == Some(token) {
            self.remarks_in_flight.remove(&key);
        }
        self.is_remarks_current(token)
    }

    pub fn is_remarks_current(&self, token: &RemarksRequestToken) -> bool {
        let key = (token.connection_id, token.norm_schema.clone());
        self.remarks_seq.get(&key) == Some(&token.seq)
            && self.conn_epoch_of(token.connection_id) == token.conn_epoch
            && self.schema_epoch_of(token.connection_id, &token.norm_schema) == token.schema_epoch
    }

    pub fn begin_columns(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
        table: &str,
    ) -> ColumnsRequestToken {
        let norm_schema = normalize_schema_key(schema);
        let table_lower = table.trim().to_ascii_lowercase();
        let key = (connection_id, norm_schema.clone(), table_lower.clone());
        let seq = {
            let e = self.columns_seq.entry(key).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        ColumnsRequestToken {
            connection_id,
            norm_schema: norm_schema.clone(),
            table_lower,
            seq,
            conn_epoch: self.conn_epoch_of(connection_id),
            schema_epoch: self.schema_epoch_of(connection_id, &norm_schema),
        }
    }

    pub fn is_columns_current(&self, token: &ColumnsRequestToken) -> bool {
        let key = (
            token.connection_id,
            token.norm_schema.clone(),
            token.table_lower.clone(),
        );
        self.columns_seq.get(&key) == Some(&token.seq)
            && self.conn_epoch_of(token.connection_id) == token.conn_epoch
            && self.schema_epoch_of(token.connection_id, &token.norm_schema) == token.schema_epoch
    }

    /// 在 `invalidate_and_refresh` / 手动刷新入口同步递增 `catalog_seq` 及对应代数，
    /// 即便 `should_refresh_explorer_on_invalidation == false` 亦令全部在途旧请求即时过期。
    /// 返回本次失效令牌，供异步清理 moka 完成后校验自身未被更新的失效请求取代（P1-2 / P1-3）。
    pub fn invalidate(&mut self, connection_id: i64, schema: Option<&str>) -> InvalidationToken {
        let cat_entry = self.catalog_seq.entry(connection_id).or_insert(0);
        *cat_entry = cat_entry.wrapping_add(1);

        let norm = normalize_schema_key(schema);
        if norm.is_empty() {
            let epoch = self.conn_epoch.entry(connection_id).or_insert(0);
            *epoch = epoch.wrapping_add(1);
            let ns_entry = self.namespace_seq.entry(connection_id).or_insert(0);
            *ns_entry = ns_entry.wrapping_add(1);
            self.remarks_in_flight
                .retain(|(cid, _), _| *cid != connection_id);
        } else {
            let sc_epoch = self
                .schema_epoch
                .entry((connection_id, norm.clone()))
                .or_insert(0);
            *sc_epoch = sc_epoch.wrapping_add(1);
            let default_epoch = self
                .schema_epoch
                .entry((connection_id, String::new()))
                .or_insert(0);
            *default_epoch = default_epoch.wrapping_add(1);
            self.remarks_in_flight
                .retain(|(cid, sc), _| *cid != connection_id || (!sc.is_empty() && sc != &norm));
        }

        let seq = {
            let entry = self
                .invalidation_seq
                .entry((connection_id, norm.clone()))
                .or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };
        InvalidationToken {
            connection_id,
            norm_schema: norm,
            seq,
            conn_epoch: self.conn_epoch_of(connection_id),
        }
    }

    pub fn is_invalidation_current(&self, token: &InvalidationToken) -> bool {
        let key = (token.connection_id, token.norm_schema.clone());
        self.invalidation_seq.get(&key) == Some(&token.seq)
            && self.conn_epoch_of(token.connection_id) == token.conn_epoch
    }

    /// 清理已删除连接的追踪状态，使任何在途旧请求自动失效且不泄漏内存。
    pub fn prune_connections(&mut self, valid_ids: &HashSet<i64>) {
        self.conn_epoch.retain(|cid, _| valid_ids.contains(cid));
        self.schema_epoch
            .retain(|(cid, _), _| valid_ids.contains(cid));
        self.invalidation_seq
            .retain(|(cid, _), _| valid_ids.contains(cid));
        self.catalog_seq.retain(|cid, _| valid_ids.contains(cid));
        self.namespace_seq.retain(|cid, _| valid_ids.contains(cid));
        self.remarks_seq
            .retain(|(cid, _), _| valid_ids.contains(cid));
        self.remarks_in_flight
            .retain(|(cid, _), _| valid_ids.contains(cid));
        self.columns_seq
            .retain(|(cid, _, _), _| valid_ids.contains(cid));
    }
}

/// 浮层打开前捕获原焦点、关闭/取消时优先恢复原焦点的纯状态机（UI-01）。
/// 原控件已销毁或切换页签后安全回退至工作台根壳焦点。
pub(crate) struct OverlayFocusTracker<H: Clone + PartialEq> {
    last_non_overlay: Option<H>,
    overlay_return: Option<H>,
    confirm_return: Option<H>,
    prev_overlay_open: bool,
    prev_confirm_open: bool,
}

impl<H: Clone + PartialEq> Default for OverlayFocusTracker<H> {
    fn default() -> Self {
        Self {
            last_non_overlay: None,
            overlay_return: None,
            confirm_return: None,
            prev_overlay_open: false,
            prev_confirm_open: false,
        }
    }
}

impl<H: Clone + PartialEq> OverlayFocusTracker<H> {
    pub fn capture_before_overlay(&mut self, current_rendered: Option<H>) {
        if self.overlay_return.is_none() {
            self.overlay_return = current_rendered.or_else(|| self.last_non_overlay.clone());
        }
    }

    pub fn capture_before_confirm(&mut self, current_rendered: Option<H>) {
        if self.confirm_return.is_none() {
            self.confirm_return = current_rendered;
        }
    }

    pub fn invalidate_return_targets(&mut self) {
        self.overlay_return = None;
        self.confirm_return = None;
        self.last_non_overlay = None;
    }

    /// 显式恢复焦点（由 `close_topmost_modal` / `WorkbenchEvent::RestoreFocus` 调用）：
    /// - 若仍有下层浮层打开（例如确认框盖在导出弹窗上），优先恢复下层浮层焦点并保留最外层返回点；
    /// - 若全部浮层已关闭，优先恢复打开前的原控件焦点（仅当其仍存活/已渲染），否则回退至 `fallback`。
    pub fn resolve_restore_target(
        &mut self,
        overlay_still_open: bool,
        is_alive: impl Fn(&H) -> bool,
        fallback: H,
    ) -> Option<H> {
        if overlay_still_open {
            return self.confirm_return.take().filter(|h| is_alive(h));
        }
        self.confirm_return = None;
        let target = self
            .overlay_return
            .take()
            .filter(|h| is_alive(h))
            .unwrap_or(fallback);
        self.last_non_overlay = Some(target.clone());
        Some(target)
    }

    /// 帧同步钩子：
    /// - 浮层从关到开时捕获原焦点（此时子浮层尚未 `render` 抢焦）；
    /// - 嵌套确认框在已有浮层上打开/关闭时独立捕获与恢复下层浮层焦点；
    /// - 浮层从开到关时，若尚未被 `RestoreFocus` 恢复则自动恢复；若已恢复至存活原控件则绝不覆盖为根壳。
    pub fn sync_frame(
        &mut self,
        overlay_open: bool,
        confirm_open: bool,
        current_rendered: Option<H>,
        is_alive: impl Fn(&H) -> bool,
        fallback: H,
    ) -> Option<H> {
        let was_overlay_open = self.prev_overlay_open;
        let overlay_just_opened = !was_overlay_open && overlay_open;
        let overlay_just_closed = was_overlay_open && !overlay_open;
        let confirm_just_opened = !self.prev_confirm_open && confirm_open;
        let confirm_just_closed = self.prev_confirm_open && !confirm_open;
        self.prev_overlay_open = overlay_open;
        self.prev_confirm_open = confirm_open;

        if overlay_just_opened {
            self.capture_before_overlay(current_rendered);
            return None;
        }
        if confirm_just_opened && was_overlay_open {
            self.capture_before_confirm(current_rendered);
            return None;
        }
        if confirm_just_closed && overlay_open {
            return self.resolve_restore_target(true, is_alive, fallback);
        }
        if overlay_just_closed {
            if self.overlay_return.is_some() {
                return self.resolve_restore_target(false, is_alive, fallback);
            }
            if let Some(cur) = current_rendered {
                self.last_non_overlay = Some(cur);
                return None;
            }
            self.last_non_overlay = Some(fallback.clone());
            return Some(fallback);
        }
        if !overlay_open && let Some(cur) = current_rendered {
            self.last_non_overlay = Some(cur);
        }
        None
    }
}

/// 后台任务点击定位规划（P-02）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FocusBackgroundTaskPlan {
    ActivateSqlAndOpenFiles(DocumentTabId),
    OpenNewSqlAndOpenFiles(i64),
    ActivateCommandWindow(DocumentTabId),
    OpenNewCommandWindow(i64),
    OpenManagement(ManagementSection),
    Noop,
}

/// 根据 `task_id`、`kind`、已知连接提示及运行中的命令窗口页签，计算精准定位目标（P-02）。
pub(crate) fn resolve_focus_background_task_plan(
    state: &AppState,
    task_id: &str,
    kind: &str,
    conn_id_override: Option<i64>,
    running_cmd_tabs: &HashSet<DocumentTabId>,
) -> FocusBackgroundTaskPlan {
    let conn_hint = conn_id_override
        .or_else(|| {
            state
                .active_operations
                .tasks
                .iter()
                .find(|t| t.task_id == task_id)
                .and_then(|t| t.connection_name.as_deref())
                .and_then(|name| {
                    state
                        .connections
                        .iter()
                        .find(|c| c.name == name)
                        .map(|c| c.id)
                })
        })
        .or(state.active_connection_id);

    match background_task_target(kind, task_id) {
        BackgroundTaskTarget::Management(section) => {
            FocusBackgroundTaskPlan::OpenManagement(section)
        }
        BackgroundTaskTarget::SqlFileDrawer { .. } => {
            if let Some(active) = state.active_tab()
                && matches!(active.id, DocumentTabId::Sql(_))
                && conn_hint.is_none_or(|cid| active.connection_id == cid)
            {
                return FocusBackgroundTaskPlan::ActivateSqlAndOpenFiles(active.id.clone());
            }
            if let Some(tab) = conn_hint
                .and_then(|cid| {
                    state
                        .tabs
                        .iter()
                        .find(|t| matches!(t.id, DocumentTabId::Sql(_)) && t.connection_id == cid)
                })
                .or_else(|| {
                    state
                        .tabs
                        .iter()
                        .find(|t| matches!(t.id, DocumentTabId::Sql(_)))
                })
            {
                return FocusBackgroundTaskPlan::ActivateSqlAndOpenFiles(tab.id.clone());
            }
            match conn_hint {
                Some(cid) => FocusBackgroundTaskPlan::OpenNewSqlAndOpenFiles(cid),
                None => FocusBackgroundTaskPlan::OpenManagement(ManagementSection::Connections),
            }
        }
        BackgroundTaskTarget::CommandWindow { task_id } => {
            let stripped = task_id
                .strip_prefix("cmd:")
                .or_else(|| task_id.strip_prefix("command_window:"))
                .unwrap_or(task_id.as_str());
            if let Some(tab) = state.tabs.iter().find(|t| match &t.id {
                DocumentTabId::CommandWindow(cid_str) => cid_str == &task_id || cid_str == stripped,
                _ => false,
            }) {
                return FocusBackgroundTaskPlan::ActivateCommandWindow(tab.id.clone());
            }
            // Prefer an actively running CommandWindow tab (matching connection if known)
            if let Some(tab) = state
                .tabs
                .iter()
                .find(|t| {
                    matches!(t.id, DocumentTabId::CommandWindow(_))
                        && running_cmd_tabs.contains(&t.id)
                        && conn_hint.is_none_or(|cid| t.connection_id == cid)
                })
                .or_else(|| {
                    state.tabs.iter().find(|t| {
                        matches!(t.id, DocumentTabId::CommandWindow(_))
                            && running_cmd_tabs.contains(&t.id)
                    })
                })
            {
                return FocusBackgroundTaskPlan::ActivateCommandWindow(tab.id.clone());
            }
            if let Some(tab) = conn_hint
                .and_then(|cid| {
                    state.tabs.iter().find(|t| {
                        matches!(t.id, DocumentTabId::CommandWindow(_)) && t.connection_id == cid
                    })
                })
                .or_else(|| {
                    state
                        .tabs
                        .iter()
                        .find(|t| matches!(t.id, DocumentTabId::CommandWindow(_)))
                })
            {
                return FocusBackgroundTaskPlan::ActivateCommandWindow(tab.id.clone());
            }
            match conn_hint {
                Some(cid) => FocusBackgroundTaskPlan::OpenNewCommandWindow(cid),
                None => FocusBackgroundTaskPlan::Noop,
            }
        }
    }
}

/// Cached live GPUI view for an open workbench document tab.
enum TabView {
    Sql(Entity<SqlWorkspaceView>),
    CommandWindow(Entity<CommandConsoleView>),
    TableData(Entity<TableWorkspaceView>),
    ObjectDetail(Entity<ObjectDetailWorkspaceView>),
    SchemaObject(Entity<SchemaObjectManagerView>),
    Tool(Entity<WorkspaceToolView>),
    Management(Entity<ManagementDrawerView>),
}

#[derive(Default)]
struct CloseGuard {
    dirty: usize,
    running: usize,
    transactions: usize,
    submitting: usize,
}

impl CloseGuard {
    #[allow(dead_code)]
    fn reasons(&self) -> Vec<String> {
        self.reasons_for(current_locale())
    }

    fn reasons_for(&self, locale: Locale) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.dirty > 0 {
            reasons.push(i18n::format_close_guard_dirty(self.dirty, locale));
        }
        if self.running > 0 {
            reasons.push(i18n::format_close_guard_running(self.running, locale));
        }
        if self.transactions > 0 {
            reasons.push(i18n::format_close_guard_transactions(
                self.transactions,
                locale,
            ));
        }
        if self.submitting > 0 {
            reasons.push(i18n::format_close_guard_submitting(self.submitting, locale));
        }
        reasons
    }
}

/// Resolve locale-aware CJK fallback font families injected at `WorkbenchRootView::render`
/// so Simplified and Traditional Chinese glyphs render with region-appropriate typefaces.
///
/// Note: On Linux, GPUI 0.3.0 delegates glyph fallback directly to system Fontconfig, so no
/// explicit fallback override list is injected on non-macOS/non-Windows platforms.
pub(crate) fn locale_font_fallbacks(locale: Locale) -> Option<FontFallbacks> {
    let fonts: &[&str] = match locale {
        Locale::ZhTw => {
            #[cfg(target_os = "macos")]
            {
                &["PingFang TC", "Hiragino Sans CNS"]
            }
            #[cfg(target_os = "windows")]
            {
                &["Microsoft JhengHei UI", "Microsoft JhengHei"]
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                &[]
            }
        }
        Locale::ZhCn => {
            #[cfg(target_os = "macos")]
            {
                &["PingFang SC"]
            }
            #[cfg(target_os = "windows")]
            {
                &["Microsoft YaHei UI", "Microsoft YaHei"]
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                &[]
            }
        }
        Locale::En => &[],
    };
    if fonts.is_empty() {
        None
    } else {
        Some(FontFallbacks::from_fonts(
            fonts.iter().map(|s| (*s).to_string()).collect(),
        ))
    }
}

/// Re-localize system-generated workbench tab titles (such as `CommandWindow`, `ObjectDetail`,
/// default generated `Sql` tabs, and visual-script tabs) when the active UI locale changes.
/// User-renamed tabs and bare database object names are left untouched.
pub(crate) fn refresh_dynamic_tab_titles(tabs: &mut [DocumentTab], locale: Locale) -> bool {
    let mut changed = false;
    for tab in tabs {
        let next_title = match &tab.id {
            DocumentTabId::CommandWindow(_) => {
                if Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == AppMsg::TabCommandWindow.get(loc))
                {
                    Some(AppMsg::TabCommandWindow.get(locale).to_string())
                } else {
                    i18n::strip_cmd_window_routine_prefix(&tab.title)
                        .map(|routine| i18n::format_cmd_window_routine_title(routine, locale))
                }
            }
            DocumentTabId::ObjectDetail { name, .. } => {
                let is_dot_structure = Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == format_table_structure_tab_title(name, loc));
                let is_parens_structure = Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == i18n::format_object_detail_parens_title(name, loc));
                if is_dot_structure {
                    Some(format_table_structure_tab_title(name, locale))
                } else if is_parens_structure {
                    Some(i18n::format_object_detail_parens_title(name, locale))
                } else {
                    None
                }
            }
            DocumentTabId::Sql(_) => {
                if Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == AppMsg::VisualScriptTabTitle.get(loc))
                {
                    Some(AppMsg::VisualScriptTabTitle.get(locale).to_string())
                } else {
                    parse_default_sql_tab_seq(&tab.title)
                        .map(|seq| format_sql_tab_title(seq, locale))
                }
            }
            _ => None,
        };
        if let Some(title) = next_title
            && tab.title != title
        {
            tab.title = title;
            changed = true;
        }
    }
    changed
}

fn parse_default_sql_tab_seq(title: &str) -> Option<usize> {
    for &loc in Locale::ALL {
        let sample = format_sql_tab_title(0, loc);
        if let Some(prefix) = sample.strip_suffix('0')
            && let Some(rest) = title.strip_prefix(prefix)
            && let Ok(seq) = rest.parse::<usize>()
        {
            return Some(seq);
        }
    }
    None
}

impl TabView {
    fn render_any(&self) -> gpui_kit::AnyElement {
        match self {
            Self::Sql(v) => v.clone().into_any_element(),
            Self::CommandWindow(v) => v.clone().into_any_element(),
            Self::TableData(v) => v.clone().into_any_element(),
            Self::ObjectDetail(v) => v.clone().into_any_element(),
            Self::SchemaObject(v) => v.clone().into_any_element(),
            Self::Tool(v) => v.clone().into_any_element(),
            Self::Management(v) => v.clone().into_any_element(),
        }
    }
}

/// 跨标签页 SQL 结果集驻留内存预算（128 MiB）：超出时按 LRU 仅在内存中释放最久未访问的非活跃标签结果集，
/// 严禁将目标库业务表数据缓存至本地磁盘或 SQLite。
const MAX_CROSS_TAB_RESULT_MEMORY_BYTES: usize = 128 * 1024 * 1024;

/// 纯函数 LRU 淘汰规划器：给定 `(tab_id, last_accessed_seq, estimated_bytes, can_evict)` 列表、
/// 当前激活标签与内存预算，返回应按最久未访问顺序淘汰的非活跃标签 ID 列表。
fn select_lru_eviction_targets(
    entries: &[(DocumentTabId, u64, usize, bool)],
    active_tab: Option<&DocumentTabId>,
    budget_bytes: usize,
) -> Vec<DocumentTabId> {
    let mut total: usize = entries.iter().map(|(_, _, b, _)| *b).sum();
    if total <= budget_bytes {
        return Vec::new();
    }
    let mut candidates: Vec<(&DocumentTabId, u64, usize)> = entries
        .iter()
        .filter(|(tid, _, bytes, can_evict)| *can_evict && *bytes > 0 && active_tab != Some(tid))
        .map(|(tid, seq, bytes, _)| (tid, *seq, *bytes))
        .collect();
    candidates.sort_by_key(|(_, seq, _)| *seq);

    let mut targets = Vec::new();
    for (tid, _, bytes) in candidates {
        if total <= budget_bytes {
            break;
        }
        targets.push(tid.clone());
        total = total.saturating_sub(bytes);
    }
    targets
}

/// Top-level native GPUI workbench root view uniting all 11 workspace crates:
/// chrome (`zql-ui-shell`), SQL workbench (`zql-ui-sql`), table/designer/ER (`zql-ui-table`),
/// 18-section management drawer + PAT modal (`zql-ui-mgmt`), and live backend (`zql-ops`/`zql-engine`).
pub struct WorkbenchRootView {
    pub app_state: Entity<AppState>,
    services: Arc<AppServices>,
    tokio_rt: Arc<Runtime>,
    shutdown_handle: DesktopShutdownHandle,
    focus_handle: FocusHandle,

    header_dock: Entity<HeaderDockView>,
    explorer: Entity<ResourceExplorerView>,
    tab_strip: Entity<DocumentTabStripView>,
    status_bar: Entity<WorkspaceStatusBarView>,

    management_drawer: Option<Entity<ManagementDrawerView>>,
    command_palette: Option<Entity<CommandPaletteModal>>,
    object_search: Option<Entity<ObjectSearchModal>>,
    confirmation_modal: Option<Entity<TypedConfirmationModal>>,
    cell_viewer_modal: Option<Entity<CellViewerModal>>,
    bg_tasks_popover: Option<Entity<BackgroundTasksPopoverView>>,
    lifecycle_panel: Option<Entity<TableLifecyclePanel>>,
    _lifecycle_sub: Option<Subscription>,

    tab_views: HashMap<DocumentTabId, TabView>,
    sql_result_obs: HashMap<DocumentTabId, Subscription>,
    tab_access_seq: u64,
    tab_last_accessed: HashMap<DocumentTabId, u64>,
    metadata_tracker: MetadataRequestTracker,
    suppressed_self_invalidations: Vec<(i64, String)>,
    resizing_explorer: bool,
    force_quit_confirmed: bool,
    tray_available: bool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tray_handle: Option<crate::tray::TrayHandle>,
    stale_focus_candidate: Option<FocusHandle>,
    overlay_focus: OverlayFocusTracker<FocusHandle>,
    prev_explorer_collapsed: bool,
    prev_active_tab_id: Option<DocumentTabId>,
    update_download_cancel: Option<tokio_util::sync::CancellationToken>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for WorkbenchRootView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkbenchRootView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app_state: Entity<AppState>,
        services: Arc<AppServices>,
        tokio_rt: Arc<Runtime>,
        shutdown_handle: DesktopShutdownHandle,
        server_base_url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let header_dock = cx.new(|cx| HeaderDockView::new(app_state.clone(), cx));
        let explorer = cx.new(|cx| ResourceExplorerView::new(app_state.clone(), window, cx));
        let tab_strip = cx.new(|cx| DocumentTabStripView::new(app_state.clone(), cx));
        let status_bar = cx.new(|cx| WorkspaceStatusBarView::new(app_state.clone(), cx));

        let app_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                this.handle_workbench_event(ev, window, cx);
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        // "Follow system" theme: resolve once before the first frame, then track OS changes.
        let initial_appearance = window.appearance();
        app_state.update(cx, |s, cx| s.sync_system_appearance(initial_appearance, cx));
        let appearance_sub = {
            let weak_state = app_state.downgrade();
            window.observe_window_appearance(move |window, cx| {
                let appearance = window.appearance();
                let _ = weak_state.update(cx, |s, cx| s.sync_system_appearance(appearance, cx));
            })
        };

        let mut view = Self {
            app_state: app_state.clone(),
            services: services.clone(),
            tokio_rt,
            shutdown_handle,
            focus_handle,
            header_dock,
            explorer,
            tab_strip,
            status_bar,
            management_drawer: None,
            command_palette: None,
            object_search: None,
            confirmation_modal: None,
            cell_viewer_modal: None,
            bg_tasks_popover: None,
            lifecycle_panel: None,
            _lifecycle_sub: None,
            tab_views: HashMap::new(),
            sql_result_obs: HashMap::new(),
            tab_access_seq: 0,
            tab_last_accessed: HashMap::new(),
            metadata_tracker: MetadataRequestTracker::default(),
            suppressed_self_invalidations: Vec::new(),
            resizing_explorer: false,
            force_quit_confirmed: false,
            tray_available: false,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            tray_handle: None,
            stale_focus_candidate: None,
            overlay_focus: OverlayFocusTracker::default(),
            prev_explorer_collapsed: app_state.read(cx).explorer_collapsed,
            prev_active_tab_id: app_state.read(cx).active_tab_id.clone(),
            update_download_cancel: None,
            _subscriptions: vec![app_sub, app_obs, appearance_sub],
        };

        // Display local CLI / MCP loopback URL in status bar trailing slot
        app_state.update(cx, |s, _| {
            s.trailing_status = Some(format!("MCP/CLI: {server_base_url}"));
        });

        // Load connections from Store
        view.reload_connections_from_store(cx);

        // Auto-open default `SQL 1` tab when a connection is selected and no session tabs exist
        if let Some(cid) = app_state.read(cx).active_connection_id
            && app_state.read(cx).tabs.is_empty()
        {
            app_state.update(cx, |s, cx| {
                let sc = s.resolve_new_sql_tab_schema(cid, None);
                s.open_new_sql_tab(cid, sc, Some("SQL 1".to_string()), None, cx);
            });
        }

        // Apply optional ZQL_OPEN_MGMT=<section> override (for automated visual checks)
        if let Ok(raw) = std::env::var("ZQL_OPEN_MGMT")
            && let Some(section) = parse_management_section(&raw)
        {
            app_state.update(cx, |s, cx| s.open_management(section, cx));
        }

        // Guarantee management-page temporary sidebar collapse is synchronized for any startup path
        // (including `ZQL_OPEN_MGMT` or pre-populated management tabs) without persisting over user prefs.
        app_state.update(cx, |s, _| {
            s.sync_management_sidebar();
        });

        // 冷启动仅实例化当前激活标签页，其余恢复标签保持轻量 DocumentTab 元数据、切换时由 ensure_tab_view 懒创建。
        if let Some(active_tab) = app_state.read(cx).active_tab().cloned() {
            view.ensure_tab_view(&active_tab, window, cx);
        }
        view.prev_explorer_collapsed = app_state.read(cx).explorer_collapsed;
        view.prev_active_tab_id = app_state.read(cx).active_tab_id.clone();

        crate::visual_script::spawn_from_env(app_state.clone(), cx);

        // Initial metadata catalog load for active connection and any distinct restored tab connections
        if let Some(cid) = app_state.read(cx).active_connection_id {
            let schema = app_state.read(cx).explorer_schema.clone();
            view.refresh_catalog(cid, schema, cx);
        }
        let extra_tab_conns: Vec<i64> = {
            let s = app_state.read(cx);
            let active = s.active_connection_id;
            let mut ids = Vec::new();
            for tab in &s.tabs {
                if tab.id.is_connection_scoped()
                    && Some(tab.connection_id) != active
                    && !ids.contains(&tab.connection_id)
                {
                    ids.push(tab.connection_id);
                }
            }
            ids
        };
        for cid in extra_tab_conns {
            view.ensure_connection_namespaces(cid, cx);
        }

        // Subscribe to real-time BackendEvent::OperationsChanged from OpsHub
        view.start_backend_event_listener(cx);

        view
    }

    pub(crate) fn has_blocking_overlay(&self, cx: &App) -> bool {
        should_block_workspace_shortcut(self.app_state.read(cx), self.lifecycle_panel.is_some())
    }

    pub(crate) fn has_modal_blocking_palettes(&self, cx: &App) -> bool {
        should_block_palette_shortcut(self.app_state.read(cx), self.lifecycle_panel.is_some())
    }

    fn capture_pre_overlay_focus(&mut self, window: &Window, cx: &App) {
        let current_rendered = window.focused(cx).filter(|h| h.is_rendered(window));
        self.overlay_focus.capture_before_overlay(current_rendered);
    }

    fn restore_focus_after_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let still_open = self.has_blocking_overlay(cx);
        let fallback = self.focus_handle.clone();
        if let Some(target) = self.overlay_focus.resolve_restore_target(
            still_open,
            |h| h.is_rendered(window),
            fallback,
        ) {
            window.focus(&target, cx);
        }
    }

    #[allow(dead_code)]
    pub fn toggle_command_palette_action(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_blocking_palettes(cx) {
            return;
        }
        let will_open = !self.app_state.read(cx).command_palette_open;
        if will_open && let Some(win) = window {
            self.capture_pre_overlay_focus(win, cx);
        }
        self.app_state
            .update(cx, |s, cx| s.toggle_command_palette(cx));
    }

    #[allow(dead_code)]
    pub fn toggle_object_search_action(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.has_modal_blocking_palettes(cx) {
            return;
        }
        let will_open = !self.app_state.read(cx).object_search_open;
        if will_open && let Some(win) = window {
            self.capture_pre_overlay_focus(win, cx);
        }
        self.app_state
            .update(cx, |s, cx| s.toggle_object_search(cx));
    }

    fn close_guard<'a>(
        &self,
        tabs: impl Iterator<Item = &'a DocumentTab>,
        include_global_running: bool,
        cx: &App,
    ) -> CloseGuard {
        let mut guard = CloseGuard::default();
        let state = self.app_state.read(cx);
        let mut touches_global_guarded_view = false;
        for tab in tabs {
            let mut dirty = tab.dirty;
            let mut tab_running = state.is_tab_running_guarded(&tab.id);
            match self.tab_views.get(&tab.id) {
                Some(TabView::Sql(view)) => {
                    let ws = view.read(cx);
                    let grid = ws.results.read(cx);
                    dirty |= grid.has_pending_edits(cx);
                    let tx_changing = ws.transaction_changing();
                    guard.submitting += usize::from(tx_changing || grid.committing);
                    guard.transactions += usize::from(ws.active_tx.is_some());
                    if tx_changing {
                        tab_running = false;
                    } else {
                        tab_running |= ws.running;
                    }
                }
                Some(TabView::CommandWindow(view)) => {
                    tab_running |= view.read(cx).is_running();
                }
                Some(TabView::TableData(view)) => {
                    let table = view.read(cx);
                    dirty |= table.has_pending_edits(cx);
                    guard.submitting += usize::from(table.is_committing());
                }
                Some(TabView::SchemaObject(_) | TabView::ObjectDetail(_)) => {
                    touches_global_guarded_view = true;
                }
                _ => {
                    if matches!(
                        tab.id,
                        DocumentTabId::SchemaObject { .. } | DocumentTabId::ObjectDetail { .. }
                    ) {
                        touches_global_guarded_view = true;
                    }
                }
            }
            guard.running += usize::from(tab_running);
            guard.dirty += usize::from(dirty);
        }
        if include_global_running || touches_global_guarded_view {
            let global_guards = state.global_running_guard_count();
            if global_guards > 0 {
                guard.running += global_guards;
            } else if include_global_running && guard.running == 0 && state.has_any_running_guard()
            {
                guard.running = 1;
            }
        }
        guard
    }

    pub fn quit_guard_reasons(&self, cx: &App) -> Vec<String> {
        let state = self.app_state.read(cx);
        let locale = state.locale();
        let mut reasons = self
            .close_guard(state.tabs.iter(), true, cx)
            .reasons_for(locale);
        let active_ops = state.active_operations.count();
        if active_ops > 0 {
            reasons.push(i18n::format_quit_guard_active_ops(active_ops, locale));
        }
        reasons
    }

    fn cancel_running_tab_views_for_quit(&self, cx: &mut Context<Self>) {
        let views: Vec<TabView> = self.tab_views.values().cloned().collect();
        for view in views {
            match view {
                TabView::CommandWindow(cmd) => {
                    cmd.update(cx, |cv, cx| cv.cancel_for_close(cx));
                }
                TabView::Sql(sql) => {
                    sql.update(cx, |ws, cx| {
                        if ws.running {
                            ws.cancel_execution(cx);
                        }
                    });
                }
                _ => {}
            }
        }
    }

    #[allow(dead_code)]
    pub fn tray_available(&self) -> bool {
        self.tray_available
    }

    #[allow(dead_code)]
    pub fn set_tray_available(&mut self, available: bool) {
        self.tray_available = available;
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[allow(dead_code)]
    pub fn set_tray_handle(&mut self, handle: Option<crate::tray::TrayHandle>) {
        self.tray_handle = handle;
    }

    pub fn request_close_window_or_hide(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.tray_available {
            self.app_state.read(cx).flush_sql_session();
            #[cfg(target_os = "macos")]
            {
                let _ = window;
                cx.hide();
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(w) = window {
                w.minimize_window();
            }
            return;
        }
        if self.request_quit(cx) {
            cx.quit();
        }
    }

    /// Handle window close or Quit action with Quit Guard confirmation when active work exists.
    /// Returns `true` if the application may close immediately, or `false` if confirmation is shown.
    pub fn request_quit(&mut self, cx: &mut Context<Self>) -> bool {
        self.app_state.read(cx).flush_sql_session();
        if self.force_quit_confirmed {
            self.shutdown_handle.shutdown();
            return true;
        }
        let reasons = self.quit_guard_reasons(cx);
        if reasons.is_empty() {
            self.force_quit_confirmed = true;
            self.shutdown_handle.shutdown();
            return true;
        }
        if self.app_state.read(cx).pending_confirmation.is_some() {
            return false;
        }

        let locale = self.app_state.read(cx).locale();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: AppMsg::QuitConfirmTitle.get(locale).to_string(),
            description: i18n::format_quit_confirm_description(&reasons, locale),
            confirm_label: AppMsg::QuitConfirmAction.get(locale).to_string(),
            danger: true,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app_state
            .update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));

        let shutdown_handle = self.shutdown_handle.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Some(_)) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.force_quit_confirmed = true;
                    this.cancel_running_tab_views_for_quit(cx);
                    this.app_state.read(cx).flush_sql_session();
                    shutdown_handle.shutdown();
                    cx.quit();
                });
            }
        })
        .detach();
        false
    }

    fn trigger_install_ready_update(&mut self, cx: &mut Context<Self>) {
        let (locale, state_snapshot) = {
            let st = self.app_state.read(cx);
            (st.locale(), st.app_update.clone())
        };
        let zql_ui_shell::AppUpdateState::ReadyToInstall {
            release,
            installer_path,
            verified_sha256,
            can_auto_replace,
        } = state_snapshot
        else {
            return;
        };

        if !can_auto_replace {
            match crate::updates::open_downloaded_installer(&installer_path, locale) {
                Ok(()) => {
                    self.app_state.update(cx, |s, cx| {
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Success,
                                text: AppMsg::UpdateInstallerOpened.get(locale).to_string(),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
                Err(err) => {
                    self.app_state.update(cx, |s, cx| {
                        s.set_app_update(
                            zql_ui_shell::AppUpdateState::Error {
                                message: err,
                                release: Some(release),
                            },
                            cx,
                        );
                    });
                }
            }
            return;
        }

        let Some(expected_sha256) = verified_sha256 else {
            self.app_state.update(cx, |s, cx| {
                s.set_app_update(
                    zql_ui_shell::AppUpdateState::Error {
                        message: AppMsg::UpdateChecksumMissing.get(locale).to_string(),
                        release: Some(release),
                    },
                    cx,
                );
            });
            return;
        };

        let reasons = self.quit_guard_reasons(cx);
        if reasons.is_empty() {
            self.apply_macos_replace_and_quit(release, installer_path, expected_sha256, cx);
            return;
        }
        if self.app_state.read(cx).pending_confirmation.is_some() {
            return;
        }
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: AppMsg::UpdateInstallConfirmTitle.get(locale).to_string(),
            description: i18n::format_quit_confirm_description(&reasons, locale),
            confirm_label: AppMsg::UpdateInstallConfirmAction.get(locale).to_string(),
            danger: true,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app_state
            .update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
        cx.spawn(async move |this, cx| {
            if let Ok(Some(_)) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.apply_macos_replace_and_quit(release, installer_path, expected_sha256, cx);
                });
            }
        })
        .detach();
    }

    fn apply_macos_replace_and_quit(
        &mut self,
        release: zql_ui_shell::UpdateReleaseInfo,
        installer_path: PathBuf,
        expected_sha256: String,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        self.app_state.update(cx, |s, cx| {
            s.set_app_update(
                zql_ui_shell::AppUpdateState::Installing {
                    release: release.clone(),
                },
                cx,
            );
        });
        let rt = self.tokio_rt.clone();
        let shutdown_handle = self.shutdown_handle.clone();
        cx.spawn(async move |this, cx| {
            let result = rt
                .spawn_blocking(move || {
                    crate::updates::stage_and_spawn_macos_app_replace(
                        &installer_path,
                        &expected_sha256,
                        locale,
                    )
                })
                .await
                .unwrap_or_else(|_| Err(AppMsg::UpdateExtractFailed.get(locale).to_string()));
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.force_quit_confirmed = true;
                    this.cancel_running_tab_views_for_quit(cx);
                    this.app_state.read(cx).flush_sql_session();
                    shutdown_handle.shutdown();
                    cx.quit();
                }
                Err(err) => {
                    this.app_state.update(cx, |s, cx| {
                        s.set_app_update(
                            zql_ui_shell::AppUpdateState::Error {
                                message: err,
                                release: Some(release),
                            },
                            cx,
                        );
                    });
                }
            });
        })
        .detach();
    }

    fn start_backend_event_listener(&mut self, cx: &mut Context<Self>) {
        let mut rx = self.services.subscribe_events();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();

        cx.spawn(async move |_, cx| {
            loop {
                let next_event = rt
                    .spawn(async move {
                        let ev = rx.recv().await;
                        (rx, ev)
                    })
                    .await;
                let Ok((returned_rx, recv_res)) = next_event else {
                    break;
                };
                rx = returned_rx;
                match recv_res {
                    Ok(BackendEvent::OperationsChanged(snapshot)) => {
                        app_state.update(cx, |state, cx| {
                            let tasks = snapshot
                                .items
                                .iter()
                                .map(|item| map_active_op_to_summary(item, state))
                                .collect();
                            state.set_active_operations(ActiveOperations { tasks }, cx);
                        });
                    }
                    Ok(BackendEvent::MigrationProgress { .. })
                    | Ok(BackendEvent::CommandLogAppended { .. }) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .detach();
    }

    fn reload_connections_from_store(&mut self, cx: &mut Context<Self>) {
        match self.services.store.list_connections() {
            Ok(conns) => {
                self.app_state
                    .update(cx, |s, cx| s.set_connections(conns, cx));
            }
            Err(e) => {
                self.app_state.update(cx, |s, cx| {
                    let src = AppMsg::ErrSourceBootConnections.get(s.locale());
                    s.push_error(src, Some(e.code.to_string()), e.message, cx);
                });
            }
        }
    }

    /// 加载指定连接与 Schema 的无截断全量共享目录（默认允许复用已就绪共享缓存），并按需异步回填表/视图注释。
    fn refresh_catalog(
        &mut self,
        connection_id: i64,
        requested_schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_catalog_with_options(connection_id, requested_schema, false, cx);
    }

    /// 加载指定连接与 Schema 的无截断全量共享目录：
    /// `force_reload == true` 时强制跳过 `AppState::schema_catalogs` 缓存短路，确保显式失效后一定重新向引擎拉取。
    fn refresh_catalog_with_options(
        &mut self,
        connection_id: i64,
        requested_schema: Option<String>,
        force_reload: bool,
        cx: &mut Context<Self>,
    ) {
        // 非强制刷新下，若相同 `(connection_id, schema)` 已在加载中则跳过重复并发拉取（P2-10）。
        if is_same_catalog_load_in_flight(
            self.app_state.read(cx),
            connection_id,
            requested_schema.as_deref(),
            force_reload,
        ) {
            return;
        }

        // 仅在非强制刷新且请求的明确 Schema 已完整缓存在共享目录底座时，零查库即时复用并按需补注释。
        if let Some(cached) = find_reusable_cached_catalog(
            self.app_state.read(cx),
            connection_id,
            requested_schema.as_deref(),
            force_reload,
        ) {
            // 同步递增 catalog_seq 使早先仍在途的慢响应全部失效（P1-2）。
            let _ = self.metadata_tracker.begin_catalog(connection_id);
            let effective_sc = cached.active_schema.clone().or(requested_schema);
            self.app_state.update(cx, |s, cx| {
                s.catalogs.insert(connection_id, Arc::clone(&cached));
                if s.active_connection_id == Some(connection_id) && s.explorer_schema.is_none() {
                    s.explorer_schema = effective_sc.clone();
                }
                cx.notify();
            });
            self.ensure_connection_namespaces(connection_id, cx);
            self.maybe_load_explorer_object_remarks(connection_id, effective_sc, cx);
            return;
        }

        let token = self.metadata_tracker.begin_catalog(connection_id);
        let ns_token = token.namespace_token();

        let should_mark_ns_loading =
            should_fetch_connection_namespaces(self.app_state.read(cx), connection_id);
        self.app_state.update(cx, |s, cx| {
            let existing_schemas = s.connection_schema_names(connection_id).to_vec();
            // 用干净的加载占位槽替代旧 Schema 快照，防止 S1 的表在切换至 S2 加载期间串入 S2 查询。
            s.catalogs.insert(
                connection_id,
                Arc::new(SchemaCatalog {
                    active_schema: requested_schema.clone(),
                    schemas: existing_schemas,
                    objects_loaded: false,
                    remarks_loaded: false,
                    loading: true,
                    loading_more: false,
                    error: None,
                    ..Default::default()
                }),
            );
            if should_mark_ns_loading {
                s.set_connection_namespaces_loading(connection_id, cx);
            } else {
                cx.notify();
            }
        });

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        let conn_profile = self
            .app_state
            .read(cx)
            .connection_by_id(connection_id)
            .cloned();
        let requested_schema_for_err = requested_schema.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let ns_res = services
                        .engine
                        .metadata
                        .list_namespaces_shared(connection_id)
                        .await;
                    let (schemas, ns_err) = match ns_res {
                        Ok(arc) => ((*arc).clone(), None),
                        Err(err) => (Vec::new(), Some(err.message)),
                    };
                    let active_schema = requested_schema
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|req| {
                            schemas
                                .iter()
                                .find(|s| s.eq_ignore_ascii_case(req))
                                .cloned()
                                .unwrap_or_else(|| req.to_string())
                        })
                        .or_else(|| {
                            conn_profile
                                .as_ref()
                                .and_then(|c| resolve_effective_default_schema(c, &schemas))
                        })
                        .or_else(|| schemas.iter().find(|s| !is_system_schema(s)).cloned())
                        .or_else(|| schemas.first().cloned());

                    let complete = services
                        .engine
                        .metadata
                        .list_complete_schema_catalog(connection_id, active_schema.as_deref())
                        .await;
                    (schemas, ns_err, active_schema, complete)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                // P1-2: 过时响应直接丢弃，绝不覆写 namespaces、schema_catalog、catalogs 或错误状态。
                if !this.metadata_tracker.is_catalog_current(&token) {
                    return;
                }
                let ns_is_current = this.metadata_tracker.is_namespace_current(&ns_token);
                let mut remarks_target: Option<Option<String>> = None;

                app_state.update(cx, |state, cx| {
                    if state.connection_by_id(connection_id).is_none() {
                        return;
                    }
                    match res {
                        Ok((schemas, ns_err, active_schema, Ok(complete))) => {
                            if ns_is_current {
                                if let Some(err_msg) = ns_err {
                                    state.set_connection_namespaces_error(
                                        connection_id,
                                        err_msg,
                                        cx,
                                    );
                                } else {
                                    state.set_connection_namespaces(
                                        connection_id,
                                        schemas.clone(),
                                        cx,
                                    );
                                }
                            }

                            let cat = build_schema_catalog_from_complete(
                                connection_id,
                                active_schema.clone(),
                                schemas,
                                &complete,
                            );
                            let effective_schema = cat.active_schema.clone().or(active_schema);

                            if state.active_connection_id == Some(connection_id)
                                && state.explorer_schema.is_none()
                            {
                                state.explorer_schema = effective_schema.clone();
                            }

                            if let Some(existing) = state.catalogs.get_mut(&connection_id)
                                && existing.loading
                                && existing.active_schema.is_none()
                            {
                                let inner = Arc::make_mut(existing);
                                inner.loading = false;
                                inner.active_schema = effective_schema.clone();
                            }

                            state.set_schema_catalog(
                                connection_id,
                                effective_schema.clone(),
                                Arc::new(cat),
                                cx,
                            );
                            remarks_target = Some(effective_schema);
                        }
                        Ok((schemas, ns_err, active_schema, Err(err))) => {
                            if ns_is_current {
                                if let Some(err_msg) = ns_err {
                                    state.set_connection_namespaces_error(
                                        connection_id,
                                        err_msg,
                                        cx,
                                    );
                                } else {
                                    state.set_connection_namespaces(connection_id, schemas, cx);
                                }
                            }
                            let locale = state.locale();
                            let existing_schemas =
                                state.connection_schema_names(connection_id).to_vec();
                            state.catalogs.insert(
                                connection_id,
                                Arc::new(SchemaCatalog {
                                    active_schema: active_schema.or(requested_schema_for_err),
                                    schemas: existing_schemas,
                                    objects_loaded: false,
                                    remarks_loaded: false,
                                    loading: false,
                                    loading_more: false,
                                    error: Some(err.message.clone()),
                                    ..Default::default()
                                }),
                            );
                            state.push_error(
                                AppMsg::ErrSourceMetadataLoad.get(locale),
                                Some(err.code.to_string()),
                                err.message,
                                cx,
                            );
                        }
                        Err(e) => {
                            let locale = state.locale();
                            let msg = i18n::format_metadata_task_error(e, locale);
                            if ns_is_current
                                && state
                                    .connection_namespaces(connection_id)
                                    .is_some_and(|ns| ns.loading)
                            {
                                state.set_connection_namespaces_error(
                                    connection_id,
                                    msg.clone(),
                                    cx,
                                );
                            }
                            let existing_schemas =
                                state.connection_schema_names(connection_id).to_vec();
                            state.catalogs.insert(
                                connection_id,
                                Arc::new(SchemaCatalog {
                                    active_schema: requested_schema_for_err,
                                    schemas: existing_schemas,
                                    objects_loaded: false,
                                    remarks_loaded: false,
                                    loading: false,
                                    loading_more: false,
                                    error: Some(msg),
                                    ..Default::default()
                                }),
                            );
                            cx.notify();
                        }
                    }
                });

                if let Some(effective_schema) = remarks_target {
                    this.maybe_load_explorer_object_remarks(connection_id, effective_schema, cx);
                }
            });
        })
        .detach();
    }

    /// 仅当侧栏「显示对象注释」开关打开且目标目录尚未回填注释时，非阻塞异步拉取并回填表/视图注释（带 epoch 守卫，P1-2）。
    fn maybe_load_explorer_object_remarks(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.metadata_tracker.should_load_remarks(
            self.app_state.read(cx),
            connection_id,
            schema.as_deref(),
        ) {
            return;
        }
        let token = self
            .metadata_tracker
            .begin_remarks(connection_id, schema.as_deref());

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        let schema_for_req = schema.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .list_object_remarks(connection_id, schema_for_req.as_deref())
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // P1-2: 仅清理本令牌对应的去重键，过时响应绝不删新请求键、不写回旧注释、不置 remarks_loaded = true。
                if !this.metadata_tracker.finish_remarks(&token) {
                    return;
                }
                if let Ok(Ok(remarks)) = res {
                    app_state.update(cx, |state, cx| {
                        if state.connection_by_id(connection_id).is_none() {
                            return;
                        }
                        state.set_schema_object_remarks(
                            connection_id,
                            schema.as_deref(),
                            &remarks,
                            cx,
                        );
                    });
                }
            });
        })
        .detach();
    }

    fn request_close_tab_guarded(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        self.request_close_tabs_guarded(vec![id], cx);
    }

    fn request_close_tabs_guarded(&mut self, ids: Vec<DocumentTabId>, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let tabs = self
            .app_state
            .read(cx)
            .tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id));
        let guard = self.close_guard(tabs, false, cx);
        if guard.submitting > 0 {
            self.app_state.update(cx, |s, cx| {
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: AppMsg::CloseTabsSubmittingBusy.get(locale).into(),
                        detail: None,
                    },
                    cx,
                );
            });
            return;
        }
        let reasons = guard.reasons_for(locale);
        if reasons.is_empty() {
            self.close_confirmed_tabs(ids, cx);
            return;
        }
        // 每批关闭共用一次轻量确认，无需手动输入确认词。取消时连同未修改的标签也保持原样。
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: i18n::format_close_tabs_title(ids.len(), locale),
            description: i18n::format_close_tabs_description(&reasons, locale),
            confirm_label: AppMsg::CloseTabsConfirmAction.get(locale).to_string(),
            danger: false,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app_state
            .update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
        cx.spawn(async move |this, cx| {
            if let Ok(Some(_)) = rx.await {
                let _ = this.update(cx, |this, cx| this.close_confirmed_tabs(ids, cx));
            }
        })
        .detach();
    }

    fn close_confirmed_tabs(&self, ids: Vec<DocumentTabId>, cx: &mut Context<Self>) {
        for id in ids {
            match self.tab_views.get(&id) {
                Some(TabView::Sql(view)) => {
                    view.update(cx, |ws, cx| ws.close_confirmed(cx));
                }
                Some(TabView::CommandWindow(view)) => {
                    view.update(cx, |cv, cx| cv.cancel_for_close(cx));
                    self.app_state.update(cx, |s, cx| {
                        s.clear_tab_running_guards(&id);
                        s.close_tab(&id, cx);
                    });
                }
                _ => {
                    self.app_state.update(cx, |s, cx| {
                        s.clear_tab_running_guards(&id);
                        s.close_tab(&id, cx);
                    });
                }
            }
        }
    }

    fn ensure_tab_view(&mut self, tab: &DocumentTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_views.contains_key(&tab.id) {
            return;
        }
        let engine = self.services.engine.clone();
        let app_state = self.app_state.clone();
        let tab_view = match &tab.id {
            DocumentTabId::Sql(_) => {
                let tid = tab.id.clone();
                let cid = tab.connection_id;
                let schema = tab.execution_schema.clone();
                let init_sql = tab.initial_sql.as_deref().map(ToOwned::to_owned);
                let ops_for_file = self.services.ops.clone();
                let ops_for_cancel = self.services.ops.clone();
                let store_for_cancel = self.services.store.clone();
                let cancel_hook = build_sql_file_cancel_hook(ops_for_cancel, store_for_cancel);
                let view = cx.new(|cx| {
                    SqlWorkspaceView::new(tid, cid, schema, init_sql, engine, app_state, window, cx)
                        .with_cancel_file(cancel_hook)
                });
                // Wire Large SQL File drawer directly to streaming OpsHub::sql_file (no 500-stmt cap)
                view.update(cx, |ws, cx| {
                    ws.set_file_submit_callback(
                        Arc::new(move |req: SqlFileSubmitRequest| {
                            let ops = ops_for_file.clone();
                            Box::pin(async move {
                                let file_name = std::path::Path::new(&req.file_path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| req.file_path.clone());
                                let ops_req = zql_ops::SqlFileSubmitRequest {
                                    connection_id: req.connection_id,
                                    schema_name: req.schema_name,
                                    file_name,
                                    file_path: req.file_path,
                                    delimiter: None,
                                    transaction_mode: req.transaction_mode,
                                    end_of_file_action: req.end_of_file_action,
                                    production_confirmation: req.production_confirmation,
                                    unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
                                    actor: Some("desktop".to_string()),
                                };
                                ops.sql_file.execute_file(&ops_req).await
                            })
                        }),
                        cx,
                    );
                });
                // 观察该 SQL 标签结果集实体变化，新大结果落地时自动触发跨标签 LRU 内存预算检查。
                let results_entity = view.read(cx).results.clone();
                let tid_obs = tab.id.clone();
                let obs = cx.observe(&results_entity, move |this, _, cx| {
                    this.record_tab_access(&tid_obs);
                    this.enforce_cross_tab_result_memory_budget(cx);
                });
                self.sql_result_obs.insert(tab.id.clone(), obs);
                TabView::Sql(view)
            }
            DocumentTabId::CommandWindow(_) => {
                let tid = tab.id.clone();
                let cid = tab.connection_id;
                let schema = tab.execution_schema.clone();
                let init_sql = tab.initial_sql.as_deref().map(ToOwned::to_owned);
                let view = cx.new(|cx| {
                    CommandConsoleView::new(
                        tid, cid, schema, init_sql, engine, app_state, window, cx,
                    )
                });
                TabView::CommandWindow(view)
            }
            DocumentTabId::TableData {
                connection_id,
                schema,
                table,
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let tbl = table.clone();
                let view = cx
                    .new(|cx| TableWorkspaceView::new(engine, app_state, cid, sc, tbl, window, cx));
                TabView::TableData(view)
            }
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let obj_name = name.clone();
                let view = cx.new(|cx| {
                    ObjectDetailWorkspaceView::new(engine, app_state, cid, sc, obj_name, window, cx)
                });
                TabView::ObjectDetail(view)
            }
            DocumentTabId::SchemaObject {
                connection_id,
                schema,
                kind,
                name,
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let k = *kind;
                let obj_name = name.clone();
                let view = cx.new(|cx| {
                    SchemaObjectManagerView::new(
                        engine, app_state, cid, sc, k, obj_name, window, cx,
                    )
                });
                TabView::SchemaObject(view)
            }
            DocumentTabId::Tool(kind) => {
                let k = *kind;
                let services = self.services.clone();
                let view = cx.new(|cx| WorkspaceToolView::new(k, services, app_state, window, cx));
                TabView::Tool(view)
            }
            DocumentTabId::Management => {
                let services = self.services.clone();
                let drawer = self.management_drawer.get_or_insert_with(|| {
                    cx.new(|cx| ManagementDrawerView::new(services, app_state, window, cx))
                });
                TabView::Management(drawer.clone())
            }
        };
        self.tab_views.insert(tab.id.clone(), tab_view);
        self.record_tab_access(&tab.id);
    }

    fn record_tab_access(&mut self, id: &DocumentTabId) {
        self.tab_access_seq = self.tab_access_seq.wrapping_add(1);
        self.tab_last_accessed
            .insert(id.clone(), self.tab_access_seq);
    }

    fn enforce_cross_tab_result_memory_budget(&mut self, cx: &mut Context<Self>) {
        if self.tab_views.len() <= 1 {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        let mut entries: Vec<(DocumentTabId, u64, usize, bool)> = Vec::new();
        for (tid, tv) in &self.tab_views {
            if let TabView::Sql(ws) = tv {
                let ws_ref = ws.read(cx);
                let bytes = ws_ref.estimated_result_memory_bytes(cx);
                if bytes > 0 {
                    let seq = self.tab_last_accessed.get(tid).copied().unwrap_or(0);
                    let can_evict = ws_ref.can_evict_results(cx);
                    entries.push((tid.clone(), seq, bytes, can_evict));
                }
            }
        }
        let targets = select_lru_eviction_targets(
            &entries,
            active_id.as_ref(),
            MAX_CROSS_TAB_RESULT_MEMORY_BYTES,
        );
        for tid in targets {
            if let Some(TabView::Sql(ws)) = self.tab_views.get(&tid) {
                let _ = ws.update(cx, |ws, cx| ws.evict_results_for_memory(cx));
            }
        }
    }

    fn open_lifecycle_panel(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: String,
        mode: TableLifecycleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.lifecycle_panel.clone() {
            let closed = existing.update(cx, |p, cx| {
                p.close(cx);
                !p.is_open()
            });
            if !closed {
                // Existing lifecycle panel is actively executing DDL; never drop it or leak its overlay key.
                return;
            }
            self.lifecycle_panel = None;
            self._lifecycle_sub = None;
        }
        self.capture_pre_overlay_focus(window, cx);
        let engine = self.services.engine.clone();
        let app_state = self.app_state.clone();
        let panel = cx.new(|cx| {
            let mut p = TableLifecyclePanel::new(
                engine,
                app_state,
                connection_id,
                schema.clone(),
                table.clone(),
                mode,
                window,
                cx,
            );
            p.open_mode(mode, table, window, cx);
            p
        });
        let sub = cx.subscribe_in(
            &panel,
            window,
            move |this, _, ev: &TableLifecycleEvent, window, cx| match ev {
                TableLifecycleEvent::Closed => {
                    this.lifecycle_panel = None;
                    this._lifecycle_sub = None;
                    this.restore_focus_after_overlay(window, cx);
                    cx.notify();
                }
                TableLifecycleEvent::Completed { .. } => {
                    // `TableLifecyclePanel` 已在发出 Completed 前同步发射对应 Schema 的 `MetadataInvalidated`，
                    // 此处仅关闭面板避免重复刷新或误用左侧 `explorer_schema`。
                    this.lifecycle_panel = None;
                    this._lifecycle_sub = None;
                    this.restore_focus_after_overlay(window, cx);
                    cx.notify();
                }
            },
        );
        self.lifecycle_panel = Some(panel);
        self._lifecycle_sub = Some(sub);
        cx.notify();
    }

    fn consume_suppressed_self_invalidation(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> bool {
        let norm = normalize_schema_key(schema);
        if let Some(pos) = self
            .suppressed_self_invalidations
            .iter()
            .position(|(cid, sc)| *cid == connection_id && sc == &norm)
        {
            self.suppressed_self_invalidations.remove(pos);
            true
        } else {
            false
        }
    }

    fn clear_frontend_metadata_caches(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.app_state.update(cx, |s, cx| {
            if schema.is_none() {
                s.invalidate_connection_catalogs(connection_id, cx);
            } else {
                s.invalidate_schema_catalog(connection_id, schema, cx);
                let target_key = normalize_schema_key(schema);
                let before = s.explorer_table_columns.len();
                s.explorer_table_columns.retain(|k, _| {
                    if k.connection_id != connection_id {
                        return true;
                    }
                    let col_key = normalize_schema_key(k.schema.as_deref());
                    !col_key.is_empty() && col_key != target_key
                });
                if s.explorer_table_columns.len() != before {
                    s.explorer_columns_revision = s.explorer_columns_revision.wrapping_add(1);
                    cx.notify();
                }
            }
        });
    }

    /// 手动刷新入口（`view.refresh_metadata`、`RefreshExplorer`）：
    /// 先同步递增 `catalog_seq` / epoch 并在后台先行失效引擎 moka 缓存与连接池，
    /// 完成后清理竞态窗口期前端缓存并自抑广播 `MetadataInvalidated` 让各 `SqlEditorView` 重载，
    /// 彻底消除编辑器读回旧 moka 缓存的竞态（P1-3）。
    fn trigger_manual_metadata_refresh(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let inv_token = self
            .metadata_tracker
            .invalidate(connection_id, schema.as_deref());
        self.clear_frontend_metadata_caches(connection_id, schema.as_deref(), cx);

        let services = self.services.clone();
        let rt = self.tokio_rt.clone();
        let schema_for_backend = schema.clone();
        cx.spawn(async move |this, cx| {
            let _ = rt
                .spawn(async move {
                    if schema_for_backend.is_none() {
                        services
                            .engine
                            .metadata
                            .invalidate_connection(connection_id)
                            .await;
                    } else {
                        services
                            .engine
                            .metadata
                            .invalidate_schema(connection_id, schema_for_backend.as_deref())
                            .await;
                    }
                    services.engine.pools.evict(connection_id).await;
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.metadata_tracker.is_invalidation_current(&inv_token)
                    || this
                        .app_state
                        .read(cx)
                        .connection_by_id(connection_id)
                        .is_none()
                {
                    return;
                }
                let (active_cid, explorer_schema, active_catalog_schema) = {
                    let s = this.app_state.read(cx);
                    (
                        s.active_connection_id,
                        s.explorer_schema.clone(),
                        s.catalogs
                            .get(&connection_id)
                            .and_then(|c| c.active_schema.clone()),
                    )
                };
                this.clear_frontend_metadata_caches(connection_id, schema.as_deref(), cx);
                let norm = normalize_schema_key(schema.as_deref());
                this.suppressed_self_invalidations
                    .push((connection_id, norm));
                this.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::MetadataInvalidated {
                        connection_id,
                        schema: schema.clone(),
                    });
                });
                if should_refresh_explorer_on_invalidation(
                    active_cid,
                    explorer_schema.as_deref(),
                    active_catalog_schema.as_deref(),
                    connection_id,
                    schema.as_deref(),
                ) {
                    this.refresh_catalog_with_options(connection_id, explorer_schema, true, cx);
                }
            });
        })
        .detach();
    }

    fn invalidate_and_refresh(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.consume_suppressed_self_invalidation(connection_id, schema.as_deref()) {
            return;
        }
        let should_evict_pool = schema.is_none()
            || self
                .app_state
                .read(cx)
                .catalogs
                .get(&connection_id)
                .is_some_and(|c| c.error.is_some());

        // P1-2: 入口同步递增 catalog_seq 与对应 epoch（即便后续 should_refresh_explorer_on_invalidation == false）。
        let inv_token = self
            .metadata_tracker
            .invalidate(connection_id, schema.as_deref());
        self.clear_frontend_metadata_caches(connection_id, schema.as_deref(), cx);

        let services = self.services.clone();
        let rt = self.tokio_rt.clone();
        let schema_for_backend = schema.clone();
        cx.spawn(async move |this, cx| {
            let _ = rt
                .spawn(async move {
                    // 先微秒级失效引擎元数据缓存，最大限度压缩与并发 SqlEditorView 重载的竞态窗口。
                    if schema_for_backend.is_none() {
                        services
                            .engine
                            .metadata
                            .invalidate_connection(connection_id)
                            .await;
                    } else {
                        services
                            .engine
                            .metadata
                            .invalidate_schema(connection_id, schema_for_backend.as_deref())
                            .await;
                    }
                    if should_evict_pool {
                        // JDBC 驱动可能在池内保留已被数据库关闭的会话（例如 ORA-17008）。
                        // 重试或全连接失效时淘汰连接池，确保下一次元数据请求建立新会话。
                        services.engine.pools.evict(connection_id).await;
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.metadata_tracker.is_invalidation_current(&inv_token)
                    || this
                        .app_state
                        .read(cx)
                        .connection_by_id(connection_id)
                        .is_none()
                {
                    return;
                }
                let (active_cid, explorer_schema, active_catalog_schema, sidebar_was_loading) = {
                    let s = this.app_state.read(cx);
                    let cat = s.catalogs.get(&connection_id);
                    (
                        s.active_connection_id,
                        s.explorer_schema.clone(),
                        cat.and_then(|c| c.active_schema.clone()),
                        cat.is_some_and(|c| c.loading),
                    )
                };
                // P1-3: 侧栏刷新/重试/右键刷新直接发射 MetadataInvalidated 时，引擎 moka 失效完成后
                // 再次清除竞态窗口期可能被并发编辑器回写的旧前端缓存，并自抑补发一次 MetadataInvalidated
                // 让 SqlEditorView 递增 metadata_generation 并基于已清空的引擎 moka 缓存重载。
                this.clear_frontend_metadata_caches(connection_id, schema.as_deref(), cx);
                let norm = normalize_schema_key(schema.as_deref());
                this.suppressed_self_invalidations
                    .push((connection_id, norm));
                this.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::MetadataInvalidated {
                        connection_id,
                        schema: schema.clone(),
                    });
                });
                if should_refresh_explorer_on_invalidation(
                    active_cid,
                    explorer_schema.as_deref(),
                    active_catalog_schema.as_deref(),
                    connection_id,
                    schema.as_deref(),
                ) {
                    // 显式失效刷新必须 force_reload = true，绝不因并发编辑器写回旧缓存而短路跳过查库。
                    this.refresh_catalog_with_options(connection_id, explorer_schema, true, cx);
                } else if active_cid == Some(connection_id) && sidebar_was_loading {
                    // 若侧栏原本正在加载另一 Schema，因入口递增了 catalog_seq 中断了旧请求，补一次加载避免永久停在 loading。
                    this.refresh_catalog_with_options(connection_id, explorer_schema, true, cx);
                }
            });
        })
        .detach();
    }

    /// 懒加载独立页签所用连接的命名空间列表：仅写入 `AppState::namespaces`，
    /// 绝不构造空对象 `SchemaCatalog` 污染 `app_state.catalogs`；失败态切换页签/连接时自动重试，并带 epoch 守卫（P1-2）。
    fn ensure_connection_namespaces(&mut self, connection_id: i64, cx: &mut Context<Self>) {
        if !should_fetch_connection_namespaces(self.app_state.read(cx), connection_id) {
            return;
        }
        let token = self.metadata_tracker.begin_namespaces(connection_id);
        self.app_state.update(cx, |s, cx| {
            s.set_connection_namespaces_loading(connection_id, cx);
        });
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .list_namespaces_shared(connection_id)
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.metadata_tracker.is_namespace_current(&token) {
                    return;
                }
                app_state.update(cx, |state, cx| {
                    if state.connection_by_id(connection_id).is_none() {
                        return;
                    }
                    match res {
                        Ok(Ok(schemas)) => {
                            state.set_connection_namespaces(connection_id, (*schemas).clone(), cx);
                        }
                        Ok(Err(err)) => {
                            state.set_connection_namespaces_error(connection_id, err.message, cx);
                        }
                        Err(e) => {
                            let locale = state.locale();
                            state.set_connection_namespaces_error(
                                connection_id,
                                i18n::format_metadata_task_error(e, locale),
                                cx,
                            );
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn load_explorer_table_columns(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: String,
        cx: &mut Context<Self>,
    ) {
        let token = self
            .metadata_tracker
            .begin_columns(connection_id, schema.as_deref(), &table);
        self.app_state.update(cx, |s, cx| {
            s.set_explorer_table_columns_loading(connection_id, schema.clone(), &table, cx);
        });
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |this, cx| {
            let sc_req = schema.clone();
            let tbl_req = table.clone();
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .object_detail(connection_id, sc_req.as_deref(), &tbl_req)
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.metadata_tracker.is_columns_current(&token) {
                    return;
                }
                app_state.update(cx, |s, cx| {
                    if s.connection_by_id(connection_id).is_none() {
                        return;
                    }
                    match res {
                        Ok(Ok(detail)) => {
                            let fk_cols: std::collections::HashSet<String> = detail
                                .foreign_keys
                                .iter()
                                .map(|fk| fk.column.to_ascii_lowercase())
                                .collect();
                            let cols: Vec<ExplorerColumnItem> = detail
                                .columns
                                .into_iter()
                                .map(|c| {
                                    let is_fk = fk_cols.contains(&c.name.to_ascii_lowercase());
                                    ExplorerColumnItem {
                                        name: c.name,
                                        type_name: c.type_name,
                                        primary_key: c.primary_key,
                                        nullable: c.nullable,
                                        foreign_key: is_fk,
                                    }
                                })
                                .collect();
                            s.set_explorer_table_columns(connection_id, schema, &table, cols, cx);
                        }
                        Ok(Err(e)) => {
                            s.set_explorer_table_columns_error(
                                connection_id,
                                schema,
                                &table,
                                e.message,
                                cx,
                            );
                        }
                        Err(e) => {
                            let locale = s.locale();
                            s.set_explorer_table_columns_error(
                                connection_id,
                                schema,
                                &table,
                                i18n::format_load_columns_failed(e, locale),
                                cx,
                            );
                        }
                    }
                });
            });
        })
        .detach();
    }

    pub fn open_new_sql_tab_action(&mut self, cx: &mut Context<Self>) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let cid = self.app_state.read(cx).active_connection_id;
        if let Some(cid) = cid {
            self.app_state.update(cx, |s, cx| {
                let sc = s.resolve_new_sql_tab_schema(cid, None);
                s.open_new_sql_tab(cid, sc, None, None, cx);
            });
        } else {
            self.app_state.update(cx, |s, cx| {
                s.open_management(ManagementSection::Connections, cx)
            });
        }
    }

    pub fn close_active_tab_action(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        if let Some(id) = self.app_state.read(cx).active_tab_id.clone() {
            self.request_close_tab_guarded(id, cx);
        } else {
            self.request_close_window_or_hide(window, cx);
        }
    }

    pub fn close_topmost_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if gpui_kit::component::GlobalState::is_in_deferred_context(cx) {
            return;
        }
        let has_pending_confirm = self.app_state.read(cx).pending_confirmation.is_some();
        if has_pending_confirm {
            self.app_state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(None);
                }
                cx.notify();
            });
            self.restore_focus_after_overlay(window, cx);
            return;
        }
        if self.app_state.read(cx).cell_viewer.is_some() {
            self.app_state.update(cx, |s, cx| s.close_cell_viewer(cx));
            self.restore_focus_after_overlay(window, cx);
            return;
        }
        if self.app_state.read(cx).bg_tasks_open {
            self.app_state.update(cx, |s, cx| {
                s.bg_tasks_open = false;
                cx.notify();
            });
            self.restore_focus_after_overlay(window, cx);
            return;
        }
        let (obj_open, cmd_open) = {
            let s = self.app_state.read(cx);
            (s.object_search_open, s.command_palette_open)
        };
        if obj_open {
            self.app_state.update(cx, |s, cx| {
                s.object_search_open = false;
                cx.notify();
            });
            self.restore_focus_after_overlay(window, cx);
            return;
        }
        if cmd_open {
            self.app_state.update(cx, |s, cx| {
                s.command_palette_open = false;
                cx.notify();
            });
            self.restore_focus_after_overlay(window, cx);
            return;
        }
        if let Some(panel) = self.lifecycle_panel.clone() {
            let closed = panel.update(cx, |p, cx| {
                p.close(cx);
                !p.is_open()
            });
            if closed {
                self.lifecycle_panel = None;
                self._lifecycle_sub = None;
                self.restore_focus_after_overlay(window, cx);
            }
            return;
        }
        if self.app_state.read(cx).active_local_modal_count() > 0 {
            return;
        }
        if self.app_state.read(cx).management_open {
            self.app_state.update(cx, |s, cx| s.close_management(cx));
            self.restore_focus_after_overlay(window, cx);
        }
    }

    fn open_new_command_window_for(&mut self, cid: i64, cx: &mut Context<Self>) -> DocumentTabId {
        let (schema, locale) = {
            let s = self.app_state.read(cx);
            (s.resolve_new_sql_tab_schema(cid, None), s.locale())
        };
        let id = DocumentTabId::CommandWindow(format!("cmd-{}", uuid::Uuid::new_v4().simple()));
        let tab = DocumentTab {
            id: id.clone(),
            title: AppMsg::TabCommandWindow.get(locale).to_string(),
            connection_id: cid,
            execution_schema: schema,
            dirty: false,
            initial_sql: None,
        };
        self.app_state
            .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
        id
    }

    fn open_new_command_window_action(&mut self, cx: &mut Context<Self>) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let cid = self.app_state.read(cx).active_connection_id;
        if let Some(cid) = cid {
            let _ = self.open_new_command_window_for(cid, cx);
        } else {
            self.app_state.update(cx, |s, cx| {
                s.open_management(ManagementSection::Connections, cx)
            });
        }
    }

    fn trigger_active_sql_execute(
        &mut self,
        as_script: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id {
            match self.tab_views.get(&id).cloned() {
                Some(TabView::Sql(sql_view)) => {
                    sql_view.update(cx, |ws, cx| ws.trigger_execute(as_script, window, cx));
                }
                Some(TabView::CommandWindow(cmd_view)) => {
                    cmd_view.update(cx, |cv, cx| cv.trigger_execute(cx));
                }
                _ => {}
            }
        }
    }

    fn with_active_sql_view(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SqlWorkspaceView, &mut Context<SqlWorkspaceView>),
    ) {
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id
            && let Some(TabView::Sql(sql_view)) = self.tab_views.get(&id).cloned()
        {
            sql_view.update(cx, f);
        }
    }

    fn trigger_active_sql_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id
            && let Some(TabView::Sql(sql_view)) = self.tab_views.get(&id).cloned()
        {
            sql_view.update(cx, |ws, cx| ws.format_sql(window, cx));
        }
    }

    fn trigger_active_sql_edit(
        &mut self,
        compute: impl FnOnce(&str, usize, usize) -> Option<EditorTextEdit>,
        sql_op: impl FnOnce(&mut SqlWorkspaceView, &mut Window, &mut Context<SqlWorkspaceView>) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        let active_tab_view = active_id
            .as_ref()
            .and_then(|id| self.tab_views.get(id).cloned());
        if let Some(focused_ed) = focused_code_editor(window, cx) {
            // Route through `SqlWorkspaceView` when the focused editor belongs to the active SQL
            // tab so completions, intelligence cache, and status bar stay in sync.
            if let Some(TabView::Sql(ref sql_view)) = active_tab_view {
                let active_ed = sql_view.read(cx).editor.read(cx).editor_state.clone();
                if active_ed == focused_ed {
                    sql_view.update(cx, |ws, cx| {
                        sql_op(ws, window, cx);
                    });
                    return;
                }
            }
            apply_editor_text_edit(&focused_ed, compute, window, cx);
            return;
        }
        match active_tab_view {
            Some(TabView::Sql(sql_view)) => {
                sql_view.update(cx, |ws, cx| {
                    sql_op(ws, window, cx);
                });
            }
            Some(TabView::CommandWindow(cmd_view)) => {
                let ed = cmd_view.read(cx).editor_state();
                apply_editor_text_edit(&ed, compute, window, cx);
            }
            Some(TabView::SchemaObject(so_view)) => {
                let ed = so_view.read(cx).source_editor();
                apply_editor_text_edit(&ed, compute, window, cx);
            }
            _ => {}
        }
    }

    fn trigger_active_find(
        &mut self,
        replace_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        let active_tab_view = active_id
            .as_ref()
            .and_then(|id| self.tab_views.get(id).cloned());
        if let Some(focused_ed) = focused_code_editor(window, cx) {
            if let Some(TabView::Sql(ref sql_view)) = active_tab_view {
                let active_ed = sql_view.read(cx).editor.read(cx).editor_state.clone();
                if active_ed == focused_ed {
                    sql_view.update(cx, |ws, cx| ws.open_find(replace_mode, cx));
                    return;
                }
            }
            open_editor_search(&focused_ed, replace_mode, cx);
            return;
        }
        if open_search_on_focused_input(replace_mode, window, cx) {
            return;
        }
        match active_tab_view {
            Some(TabView::Sql(sql_view)) => {
                sql_view.update(cx, |ws, cx| ws.open_find(replace_mode, cx));
            }
            Some(TabView::CommandWindow(cmd_view)) => {
                let ed = cmd_view.read(cx).editor_state();
                open_editor_search(&ed, replace_mode, cx);
            }
            Some(TabView::SchemaObject(so_view)) => {
                let ed = so_view.read(cx).source_editor();
                open_editor_search(&ed, replace_mode, cx);
            }
            _ => {}
        }
    }

    fn trigger_active_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_blocking_overlay(cx) {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id {
            match self.tab_views.get(&id).cloned() {
                Some(TabView::TableData(table_view)) => {
                    table_view.update(cx, |tv, cx| tv.open_commit_preview(window, cx));
                }
                Some(TabView::Sql(_) | TabView::CommandWindow(_)) => {
                    self.app_state.update(cx, |s, cx| {
                        let locale = s.locale();
                        s.mark_sql_tab_saved(&id, cx);
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Success,
                                text: AppMsg::StatusSqlDraftSaved.get(locale).to_string(),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
                _ => {}
            }
        }
    }

    /// 异步在系统文件管理器中打开目录（迁出 GPUI 主线程，防止 Linux/Windows 同步阻塞 UI，P2-2）。
    fn open_dir_in_os_async(&self, dir: PathBuf, source_msg: AppMsg, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |_, cx| {
            let outcome = rt
                .spawn_blocking(move || open_directory_in_os_for(&dir, locale))
                .await;
            let err_opt = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err),
                Err(join_err) => Some(i18n::format_task_error(join_err, locale)),
            };
            if let Some(err) = err_opt {
                app_state.update(cx, |s, cx| {
                    s.push_error(source_msg.get(locale), None, err, cx);
                });
            }
        })
        .detach();
    }

    fn finish_explorer_resize(&mut self, cx: &mut Context<Self>) {
        if self.resizing_explorer {
            self.resizing_explorer = false;
            self.app_state.update(cx, |s, _| s.commit_explorer_width());
            cx.notify();
        }
    }

    fn handle_focus_background_task(
        &mut self,
        task_id: &str,
        kind: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn_id_override = task_id
            .strip_prefix("sqlfile:")
            .and_then(|s| s.parse::<i64>().ok())
            .and_then(|job_id| self.services.store.get_sql_file_execution(job_id).ok())
            .map(|rec| rec.connection_id);

        let running_cmd_tabs: HashSet<DocumentTabId> = self
            .tab_views
            .iter()
            .filter_map(|(id, view)| match view {
                TabView::CommandWindow(cv) if cv.read(cx).is_running() => Some(id.clone()),
                _ => None,
            })
            .collect();

        let plan = resolve_focus_background_task_plan(
            self.app_state.read(cx),
            task_id,
            kind,
            conn_id_override,
            &running_cmd_tabs,
        );

        match plan {
            FocusBackgroundTaskPlan::ActivateSqlAndOpenFiles(tab_id) => {
                if self.app_state.read(cx).active_tab_id.as_ref() != Some(&tab_id) {
                    self.app_state
                        .update(cx, |s, cx| s.activate_tab(&tab_id, cx));
                }
                if let Some(tab) = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .cloned()
                {
                    self.ensure_tab_view(&tab, window, cx);
                }
                if let Some(TabView::Sql(sql_view)) = self.tab_views.get(&tab_id).cloned() {
                    sql_view.update(cx, |ws, cx| ws.open_files(window, cx));
                }
            }
            FocusBackgroundTaskPlan::OpenNewSqlAndOpenFiles(cid) => {
                let new_id = self.app_state.update(cx, |s, cx| {
                    let sc = s.resolve_new_sql_tab_schema(cid, None);
                    s.open_new_sql_tab(cid, sc, None, None, cx)
                });
                if let Some(tab) = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| t.id == new_id)
                    .cloned()
                {
                    self.ensure_tab_view(&tab, window, cx);
                }
                if let Some(TabView::Sql(sql_view)) = self.tab_views.get(&new_id).cloned() {
                    sql_view.update(cx, |ws, cx| ws.open_files(window, cx));
                }
            }
            FocusBackgroundTaskPlan::ActivateCommandWindow(tab_id) => {
                if self.app_state.read(cx).active_tab_id.as_ref() != Some(&tab_id) {
                    self.app_state
                        .update(cx, |s, cx| s.activate_tab(&tab_id, cx));
                }
                if let Some(tab) = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .cloned()
                {
                    self.ensure_tab_view(&tab, window, cx);
                }
            }
            FocusBackgroundTaskPlan::OpenNewCommandWindow(cid) => {
                let new_id = self.open_new_command_window_for(cid, cx);
                if let Some(tab) = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| t.id == new_id)
                    .cloned()
                {
                    self.ensure_tab_view(&tab, window, cx);
                }
            }
            FocusBackgroundTaskPlan::OpenManagement(section) => {
                self.app_state
                    .update(cx, |s, cx| s.open_management(section, cx));
            }
            FocusBackgroundTaskPlan::Noop => {}
        }
        cx.notify();
    }

    fn handle_workbench_event(
        &mut self,
        ev: &WorkbenchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            WorkbenchEvent::SelectConnection(cid) => {
                let (sc, has_tabs) = {
                    let s = self.app_state.read(cx);
                    (s.explorer_schema.clone(), !s.tabs.is_empty())
                };
                if !has_tabs {
                    self.app_state.update(cx, |s, cx| {
                        let sc_for_tab = s.resolve_new_sql_tab_schema(*cid, None);
                        s.open_new_sql_tab(*cid, sc_for_tab, Some("SQL 1".to_string()), None, cx);
                    });
                }
                self.refresh_catalog(*cid, sc, cx);
            }
            WorkbenchEvent::ConnectionsChanged => {
                let (valid_conn_ids, live_tab_ids, refresh_target) = {
                    let s = self.app_state.read(cx);
                    let valid_conns: HashSet<i64> = s.connections.iter().map(|c| c.id).collect();
                    let live_tabs: HashSet<DocumentTabId> =
                        s.tabs.iter().map(|t| t.id.clone()).collect();
                    let refresh = should_refresh_catalog_on_connections_changed(s);
                    (valid_conns, live_tabs, refresh)
                };
                self.metadata_tracker.prune_connections(&valid_conn_ids);
                self.tab_views.retain(|id, _| live_tab_ids.contains(id));
                if let Some((cid, sc, force_reload)) = refresh_target {
                    self.refresh_catalog_with_options(cid, sc, force_reload, cx);
                }
                cx.notify();
            }
            WorkbenchEvent::SelectExplorerSchema {
                connection_id,
                schema,
            } => {
                self.refresh_catalog(*connection_id, schema.clone(), cx);
            }
            WorkbenchEvent::SelectTabConnection { connection_id, .. } => {
                self.ensure_connection_namespaces(*connection_id, cx);
            }
            WorkbenchEvent::OpenTab(tab) => {
                self.overlay_focus.invalidate_return_targets();
                self.ensure_tab_view(tab, window, cx);
                self.record_tab_access(&tab.id);
                if tab.id.is_connection_scoped() {
                    self.ensure_connection_namespaces(tab.connection_id, cx);
                }
                self.enforce_cross_tab_result_memory_budget(cx);
                self.app_state.update(cx, |s, cx| {
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::ActivateTab(id) => {
                if self.prev_active_tab_id.as_ref() != Some(id) {
                    self.overlay_focus.invalidate_return_targets();
                }
                let tab_opt = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| &t.id == id)
                    .cloned();
                if let Some(tab) = tab_opt {
                    self.ensure_tab_view(&tab, window, cx);
                    self.record_tab_access(&tab.id);
                    if tab.id.is_connection_scoped() {
                        self.ensure_connection_namespaces(tab.connection_id, cx);
                    }
                }
                self.enforce_cross_tab_result_memory_budget(cx);
                self.app_state.update(cx, |s, cx| {
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::TabIdChanged { old_id, new_id } => {
                rekey_tab_view_map(
                    &mut self.tab_views,
                    &mut self.prev_active_tab_id,
                    old_id,
                    new_id,
                );
                cx.notify();
            }
            WorkbenchEvent::RequestCloseTab(id) => {
                self.request_close_tab_guarded(id.clone(), cx);
            }
            WorkbenchEvent::CloseTab(id) => {
                if self.prev_active_tab_id.as_ref() == Some(id) {
                    self.overlay_focus.invalidate_return_targets();
                }
                self.tab_views.remove(id);
                self.sql_result_obs.remove(id);
                self.tab_last_accessed.remove(id);
                // 关闭设置标签页时同步销毁 ManagementDrawerView 及其全部子面板与 AppState 观察订阅。
                if matches!(id, DocumentTabId::Management) {
                    self.management_drawer = None;
                }
                self.app_state.update(cx, |s, cx| {
                    if s.active_tab_id.is_none() {
                        s.set_header_dock(HeaderDockState::default(), cx);
                    }
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::ToggleExplorer => {
                if self.app_state.read(cx).explorer_collapsed {
                    self.finish_explorer_resize(cx);
                    self.overlay_focus.invalidate_return_targets();
                }
            }
            WorkbenchEvent::LoadMoreExplorerObjects {
                connection_id,
                schema,
                ..
            } => {
                // 全量目录模式下不再退回 200 切片分页或服务端关键字截断，直接强制拉取完整目录。
                self.refresh_catalog_with_options(*connection_id, schema.clone(), true, cx);
            }
            WorkbenchEvent::ExplorerShowCommentsChanged(show) => {
                if *show {
                    let (cid_opt, sc) = {
                        let s = self.app_state.read(cx);
                        let sc = s.explorer_schema.clone().or_else(|| {
                            s.active_catalog_ref().and_then(|c| c.active_schema.clone())
                        });
                        (s.active_connection_id, sc)
                    };
                    if let Some(cid) = cid_opt {
                        self.maybe_load_explorer_object_remarks(cid, sc, cx);
                    }
                }
            }
            WorkbenchEvent::OpenSqlWithScript {
                connection_id,
                schema,
                title,
                sql,
            } => {
                self.app_state.update(cx, |s, cx| {
                    s.open_new_sql_tab(
                        *connection_id,
                        schema.clone(),
                        Some(title.clone()),
                        Some(sql.clone()),
                        cx,
                    );
                });
            }
            WorkbenchEvent::MetadataInvalidated {
                connection_id,
                schema,
            } => {
                self.invalidate_and_refresh(*connection_id, schema.clone(), cx);
            }
            WorkbenchEvent::KeybindingsChanged => {
                let locale = self.app_state.read(cx).locale();
                sync_menus(locale, cx);
            }
            WorkbenchEvent::LanguageChanged(locale) => {
                sync_menus(*locale, cx);
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if let Some(ref tray) = self.tray_handle {
                    tray.set_locale(*locale);
                }
                self.app_state.update(cx, |s, cx| {
                    if refresh_dynamic_tab_titles(&mut s.tabs, *locale) {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::RestoreFocus => {
                self.restore_focus_after_overlay(window, cx);
            }
            WorkbenchEvent::CancelBackgroundTask(task_id) => {
                let services = self.services.clone();
                let tid = task_id.clone();
                let rt = self.tokio_rt.clone();
                rt.spawn(async move {
                    let _ = services.ops.coordinator.cancel(&tid).await;
                });
            }
            WorkbenchEvent::FocusBackgroundTask { task_id, kind } => {
                self.handle_focus_background_task(task_id, kind, window, cx);
            }
            WorkbenchEvent::LoadExplorerTableColumns {
                connection_id,
                schema,
                table,
            } => {
                self.load_explorer_table_columns(*connection_id, schema.clone(), table.clone(), cx);
            }
            WorkbenchEvent::DuplicateSqlTab(src_id) => {
                let (src, locale) = {
                    let s = self.app_state.read(cx);
                    (s.tabs.iter().find(|t| &t.id == src_id).cloned(), s.locale())
                };
                if let Some(tab) = src {
                    let sql_text = match self.tab_views.get(src_id) {
                        Some(TabView::Sql(sv)) => Some(sv.read(cx).current_sql(cx)),
                        Some(TabView::CommandWindow(cv)) => Some(cv.read(cx).sql_text(cx)),
                        _ => tab.initial_sql.as_deref().map(ToOwned::to_owned),
                    };
                    let title = i18n::format_duplicate_tab_title(&tab.title, locale);
                    self.app_state.update(cx, |s, cx| {
                        s.open_new_sql_tab(
                            tab.connection_id,
                            tab.execution_schema.clone(),
                            Some(title),
                            sql_text,
                            cx,
                        );
                    });
                }
            }
            WorkbenchEvent::RequestCloseOtherTabs(keep_id) => {
                let to_close: Vec<DocumentTabId> = {
                    let s = self.app_state.read(cx);
                    s.tabs
                        .iter()
                        .filter(|t| &t.id != keep_id && !s.is_tab_pinned(&t.id))
                        .map(|t| t.id.clone())
                        .collect()
                };
                self.request_close_tabs_guarded(to_close, cx);
            }
            WorkbenchEvent::RequestCloseRightTabs(anchor_id) => {
                let to_close: Vec<DocumentTabId> = {
                    let s = self.app_state.read(cx);
                    let pos = s.tabs.iter().position(|t| &t.id == anchor_id);
                    match pos {
                        Some(ix) => s.tabs[ix + 1..]
                            .iter()
                            .filter(|t| !s.is_tab_pinned(&t.id))
                            .map(|t| t.id.clone())
                            .collect(),
                        None => Vec::new(),
                    }
                };
                self.request_close_tabs_guarded(to_close, cx);
            }
            WorkbenchEvent::InsertTextIntoActiveSql(text) => {
                let active_id = self.app_state.read(cx).active_tab_id.clone();
                let mut inserted = false;
                if let Some(id) = active_id
                    && let Some(TabView::Sql(sv)) = self.tab_views.get(&id).cloned()
                {
                    sv.update(cx, |ws, cx| ws.append_text_to_editor(text, window, cx));
                    inserted = true;
                }
                if !inserted {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.clone()));
                    self.app_state.update(cx, |s, cx| {
                        let locale = s.locale();
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Info,
                                text: i18n::format_copied_to_clipboard(text, locale),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
            }
            WorkbenchEvent::OpenCreateTable {
                connection_id,
                schema,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    "new_table".to_string(),
                    TableLifecycleMode::Create,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenTableLifecycle {
                connection_id,
                schema,
                table,
            }
            | WorkbenchEvent::OpenRenameTable {
                connection_id,
                schema,
                table,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    table.clone(),
                    TableLifecycleMode::Rename,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenDropTable {
                connection_id,
                schema,
                table,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    table.clone(),
                    TableLifecycleMode::Drop,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenDataDir => {
                let dir = self.services.store.home().root().to_path_buf();
                self.open_dir_in_os_async(dir, AppMsg::MenuOpenDataDir, cx);
            }
            WorkbenchEvent::OpenLogsDir => {
                let dir = self.services.store.home().logs_dir();
                self.open_dir_in_os_async(dir, AppMsg::MenuOpenLogsDir, cx);
            }
            WorkbenchEvent::InstallZqlCli => {
                let locale = self.app_state.read(cx).locale();
                match install_zql_cli_for(locale) {
                    Ok(msg) => {
                        self.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        self.app_state.update(cx, |s, cx| {
                            s.push_error(AppMsg::MenuInstallZqlCli.get(locale), None, err, cx);
                        });
                    }
                }
            }
            WorkbenchEvent::CheckUpdates => {
                crate::updates::check_updates_into_state(
                    self.app_state.clone(),
                    self.tokio_rt.clone(),
                    true,
                    true,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::DownloadUpdate => {
                if let Some(prev) = self.update_download_cancel.take() {
                    prev.cancel();
                }
                let token = tokio_util::sync::CancellationToken::new();
                self.update_download_cancel = Some(token.clone());
                let updates_dir = self.services.store.home().root().join("updates");
                crate::updates::start_download_update(
                    self.app_state.clone(),
                    updates_dir,
                    self.tokio_rt.clone(),
                    token,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::CancelUpdateDownload => {
                if let Some(token) = self.update_download_cancel.take() {
                    token.cancel();
                }
            }
            WorkbenchEvent::InstallUpdate => {
                self.trigger_install_ready_update(cx);
            }
            WorkbenchEvent::OpenUpdateReleasePage => {
                let url = self
                    .app_state
                    .read(cx)
                    .app_update
                    .release()
                    .map(|r| r.html_url.clone());
                if let Some(url) = url
                    && crate::updates::is_valid_https_url(&url)
                {
                    cx.open_url(&url);
                }
            }
            WorkbenchEvent::OpenDataSearch {
                connection_id,
                schema,
                ..
            } => {
                self.app_state.update(cx, |s, cx| {
                    s.pending_data_search_target = Some((*connection_id, schema.clone()));
                    s.open_management(ManagementSection::DataSearch, cx);
                });
            }
            WorkbenchEvent::GenerateDdl {
                connection_id,
                schema,
                object_name,
                ..
            } => {
                let services = self.services.clone();
                let app_state = self.app_state.clone();
                let rt = self.tokio_rt.clone();
                let cid = *connection_id;
                let sc = schema.clone();
                let name = object_name.clone();
                cx.spawn(async move |_, cx| {
                    let sc_for_req = sc.clone();
                    let name_for_req = name.clone();
                    let outcome = rt
                        .spawn(async move {
                            services
                                .engine
                                .metadata
                                .object_ddl(cid, sc_for_req.as_deref(), &name_for_req)
                                .await
                        })
                        .await;
                    app_state.update(cx, |s, cx| match outcome {
                        Ok(Ok(ddl)) => {
                            s.open_new_sql_tab(
                                cid,
                                sc,
                                Some(format!("{name} · DDL")),
                                Some(ddl),
                                cx,
                            );
                        }
                        Ok(Err(e)) => {
                            let locale = s.locale();
                            s.push_error(
                                AppMsg::ErrSourceGenerateDdl.get(locale),
                                Some(e.code.to_string()),
                                e.message,
                                cx,
                            );
                        }
                        Err(e) => {
                            let locale = s.locale();
                            s.push_error(
                                AppMsg::ErrSourceGenerateDdl.get(locale),
                                None,
                                i18n::format_task_error(e, locale),
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
            WorkbenchEvent::ExecuteCommand(cmd_id) => match cmd_id.as_str() {
                "sql.new_tab" => self.open_new_sql_tab_action(cx),
                "sql.new_cmd_window" => self.open_new_command_window_action(cx),
                "sql.execute" => self.trigger_active_sql_execute(false, window, cx),
                "sql.execute_script" => self.trigger_active_sql_execute(true, window, cx),
                "sql.format" => self.trigger_active_sql_format(window, cx),
                "sql.toggle_comment" => self.trigger_active_sql_edit(
                    compute_toggle_line_comment,
                    |ws, w, cx| ws.toggle_line_comment(w, cx),
                    window,
                    cx,
                ),
                "sql.toggle_block_comment" => self.trigger_active_sql_edit(
                    compute_toggle_block_comment,
                    |ws, w, cx| ws.toggle_block_comment(w, cx),
                    window,
                    cx,
                ),
                "sql.find" => self.trigger_active_find(false, window, cx),
                "sql.find_replace" => self.trigger_active_find(true, window, cx),
                "sql.duplicate_line" => self.trigger_active_sql_edit(
                    compute_duplicate_line_or_selection,
                    |ws, w, cx| ws.duplicate_line(w, cx),
                    window,
                    cx,
                ),
                "sql.delete_line" => self.trigger_active_sql_edit(
                    compute_delete_line,
                    |ws, w, cx| ws.delete_line(w, cx),
                    window,
                    cx,
                ),
                "sql.move_line_up" => self.trigger_active_sql_edit(
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Up),
                    |ws, w, cx| ws.move_line(MoveLineDirection::Up, w, cx),
                    window,
                    cx,
                ),
                "sql.move_line_down" => self.trigger_active_sql_edit(
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Down),
                    |ws, w, cx| ws.move_line(MoveLineDirection::Down, w, cx),
                    window,
                    cx,
                ),
                "sql.join_lines" => self.trigger_active_sql_edit(
                    compute_join_lines,
                    |ws, w, cx| ws.join_lines(w, cx),
                    window,
                    cx,
                ),
                "sql.toggle_case" => self.trigger_active_sql_edit(
                    |t, s, e| compute_transform_case(t, s, e, CaseTransform::Toggle),
                    |ws, w, cx| ws.transform_case(CaseTransform::Toggle, w, cx),
                    window,
                    cx,
                ),
                "sql.explain" => self.with_active_sql_view(cx, |ws, cx| ws.trigger_explain(cx)),
                "sql.goto_def" => {
                    self.with_active_sql_view(cx, |ws, cx| {
                        ws.goto_definition(cx);
                    });
                }
                "sql.history" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.open_history(window, cx))
                }
                "sql.snippets" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.open_snippets(window, cx))
                }
                "sql.files" => self.with_active_sql_view(cx, |ws, cx| ws.open_files(window, cx)),
                "sql.tx.begin" => self.with_active_sql_view(cx, |ws, cx| ws.trigger_begin_tx(cx)),
                "sql.tx.commit" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.trigger_finish_tx(true, cx));
                }
                "sql.tx.rollback" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.trigger_finish_tx(false, cx));
                }
                "view.refresh_metadata" => {
                    if let Some(cid) = self.app_state.read(cx).active_connection_id {
                        self.trigger_manual_metadata_refresh(cid, None, cx);
                    }
                }
                "view.object_search" => self.app_state.update(cx, |s, cx| s.open_object_search(cx)),
                "view.toggle_explorer" => self.app_state.update(cx, |s, cx| s.toggle_explorer(cx)),
                "view.toggle_theme" => self.app_state.update(cx, |s, cx| s.toggle_theme(cx)),
                "view.error_center" => self.app_state.update(cx, |s, cx| {
                    s.open_notification_center(NotificationTab::Errors, cx);
                }),
                "view.reopen_closed_tab" => self.app_state.update(cx, |s, cx| {
                    s.reopen_closed_tab(0, cx);
                }),
                "mgmt.connections" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::Connections, cx)
                }),
                "mgmt.backups" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::Backups, cx)
                }),
                "mgmt.sessions" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::Sessions, cx)
                }),
                "mgmt.server_info" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::ServerInfo, cx)
                }),
                "mgmt.schema_diff" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::SchemaDiff, cx)
                }),
                "mgmt.schema_snapshots" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::SchemaSnapshots, cx)
                }),
                "mgmt.data_diff" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::DataDiff, cx)
                }),
                "mgmt.schema_export" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::SchemaExport, cx)
                }),
                "mgmt.scheduled_exports" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::ScheduledExports, cx)
                }),
                "mgmt.data_transfer" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::DataTransfer, cx)
                }),
                "mgmt.migration" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::DatabaseMigration, cx)
                }),
                "mgmt.data_search" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::DataSearch, cx)
                }),
                "mgmt.mcp" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Mcp, cx)),
                "mgmt.audit" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Audit, cx)),
                _ => {}
            },
            _ => {}
        }
    }

    fn render_welcome_empty(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (has_any_conns, quick_conns, fav_ids, sc_new_sql, sc_objects, sc_palette, sc_sidebar) = {
            let s = self.app_state.read(cx);
            (
                !s.connections.is_empty(),
                s.sorted_connections()
                    .into_iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>(),
                s.favorite_connection_ids.clone(),
                s.effective_shortcut_display("view.new_sql_tab"),
                s.effective_shortcut_display("view.object_search"),
                s.effective_shortcut_display("view.command_palette"),
                s.effective_shortcut_display("view.toggle_explorer"),
            )
        };

        type WelcomeAction = Box<
            dyn Fn(&mut WorkbenchRootView, &mut Window, &mut Context<WorkbenchRootView>) + 'static,
        >;
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let emph_hover_bg = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.24 } else { 0.14 },
        );
        let emph_border = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.36 } else { 0.24 },
        );
        let cmd_row = |id: &'static str,
                       icon: IconName,
                       label: &'static str,
                       keys: Option<String>,
                       emphasize: bool,
                       on_click: WelcomeAction,
                       cx: &mut Context<Self>| {
            div()
                .id(id)
                .w(px(360.0))
                .h(px(ROW_LIST))
                .px(px(SPACE_LG))
                .rounded(ThemeTokens::radius_md())
                .when(emphasize, |d| {
                    d.bg(ThemeTokens::color(tokens.primary_soft))
                        .border_1()
                        .border_color(emph_border)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_LG))
                .cursor_pointer()
                .hover(move |s| {
                    if emphasize {
                        s.bg(emph_hover_bg)
                    } else {
                        s.bg(hover_bg)
                    }
                })
                .active({
                    let press_bg = ThemeTokens::color(tokens.surface_active);
                    move |s| {
                        if emphasize {
                            s.bg(emph_hover_bg)
                        } else {
                            s.bg(press_bg)
                        }
                    }
                })
                .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .min_w_0()
                        .flex_1()
                        .child(
                            Icon::new(icon)
                                .size(px(ICON_MD))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(if emphasize {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                })),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(if emphasize {
                                    gpui_kit::FontWeight::MEDIUM
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(ThemeTokens::color(if emphasize {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                }))
                                .child(label),
                        ),
                )
                .children(
                    keys.filter(|k| !k.is_empty())
                        .map(|k| div().flex_shrink_0().child(kbd_chip(k, tokens))),
                )
        };

        if !has_any_conns {
            let empty_lead = div()
                .w(px(360.0))
                .pb(px(SPACE_LG))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .size(px(64.0))
                        .mb(px(SPACE_XS))
                        .rounded(px(14.0))
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(zql_brand_emblem(44.0, tokens)),
                )
                .child(
                    div()
                        .text_size(px(FONT_LG))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(AppMsg::WelcomeNoConnTitle.get(locale)),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .text_center()
                        .child(AppMsg::WelcomeNoConnSubtitle.get(locale)),
                );

            let first_run_commands = div()
                .flex()
                .flex_col()
                .gap(px(SPACE_XS))
                .child(cmd_row(
                    "welcome-open-conn",
                    IconName::Plus,
                    AppMsg::WelcomeNewConn.get(locale),
                    None,
                    true,
                    Box::new(|this, _, cx| {
                        this.app_state.update(cx, |s, cx| s.open_new_connection(cx));
                    }),
                    cx,
                ))
                .child(cmd_row(
                    "welcome-cmd-palette",
                    IconName::Search,
                    AppMsg::WelcomeCmdPalette.get(locale),
                    Some(sc_palette.clone()),
                    false,
                    Box::new(|this, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.open_command_palette(cx));
                    }),
                    cx,
                ))
                .child(cmd_row(
                    "welcome-toggle-sidebar",
                    IconName::PanelLeft,
                    AppMsg::WelcomeToggleSidebar.get(locale),
                    Some(sc_sidebar.clone()),
                    false,
                    Box::new(|this, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    }),
                    cx,
                ));

            return div()
                .size_full()
                .p(px(SPACE_2XL))
                .bg(ThemeTokens::color(tokens.surface))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(empty_lead)
                .child(first_run_commands);
        }

        let quick_conns_block = (!quick_conns.is_empty()).then(|| {
            let mut block = div()
                .w(px(360.0))
                .pb(px(SPACE_MD))
                .mb(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(SPACE_LG))
                        .pb(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(AppMsg::WelcomeQuickConns.get(locale)),
                );
            for (ix, conn) in quick_conns.into_iter().enumerate() {
                let cid = conn.id;
                let is_fav = fav_ids.contains(&cid);
                let conn_tip = conn.name.clone();
                let mut badges = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(conn.db_type.label_for(locale)),
                    );
                if conn.environment != Environment::Dev || is_staging_tags(&conn.tags) {
                    badges =
                        badges.child(connection_env_badge(conn.environment, &conn.tags, tokens));
                }
                if conn.readonly {
                    badges = badges.child(readonly_badge_for(locale, tokens));
                }
                block = block.child(
                    div()
                        .id(SharedString::from(format!("welcome-quick-conn-{ix}")))
                        .w_full()
                        .h(px(ROW_LIST))
                        .px(px(SPACE_LG))
                        .rounded(ThemeTokens::radius_md())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .cursor_pointer()
                        .tooltip(move |window, cx| Tooltip::new(conn_tip.clone()).build(window, cx))
                        .hover(move |s| s.bg(hover_bg))
                        .active({
                            let press_bg = ThemeTokens::color(tokens.surface_active);
                            move |s| s.bg(press_bg)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.select_connection(cid, cx));
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .min_w_0()
                                .flex_1()
                                .child(connection_avatar(
                                    Some(conn.db_type),
                                    Some(conn.environment),
                                    20.0,
                                    tokens,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(if is_fav {
                                            format!("★ {}", conn.name)
                                        } else {
                                            conn.name
                                        }),
                                ),
                        )
                        .child(badges),
                );
            }
            block
        });

        let brand_anchor = div()
            .w(px(360.0))
            .px(px(SPACE_LG))
            .pb(px(SPACE_MD))
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(zql_brand_emblem(30.0, tokens))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(SPACE_SM))
                    .min_w_0()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FONT_LG))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child("ZQL"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(AppMsg::WelcomeSubtitle.get(locale)),
                    ),
            );

        let commands = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(cmd_row(
                "welcome-new-sql",
                IconName::FilePlus,
                AppMsg::WelcomeNewSql.get(locale),
                Some(sc_new_sql),
                true,
                Box::new(|this, _, cx| this.open_new_sql_tab_action(cx)),
                cx,
            ))
            .child(cmd_row(
                "welcome-obj-search",
                IconName::Layers,
                AppMsg::WelcomeJumpToObject.get(locale),
                Some(sc_objects),
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.open_object_search(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-cmd-palette",
                IconName::Search,
                AppMsg::WelcomeCmdPalette.get(locale),
                Some(sc_palette.clone()),
                false,
                Box::new(|this, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.open_command_palette(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-toggle-sidebar",
                IconName::PanelLeft,
                AppMsg::WelcomeToggleSidebar.get(locale),
                Some(sc_sidebar.clone()),
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-open-connections",
                IconName::Plug,
                AppMsg::WelcomeConnMgmt.get(locale),
                None,
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Connections, cx);
                    });
                }),
                cx,
            ));

        div()
            .size_full()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(brand_anchor)
            .children(quick_conns_block)
            .child(commands)
    }
}

impl Clone for TabView {
    fn clone(&self) -> Self {
        match self {
            Self::Sql(v) => Self::Sql(v.clone()),
            Self::CommandWindow(v) => Self::CommandWindow(v.clone()),
            Self::TableData(v) => Self::TableData(v.clone()),
            Self::ObjectDetail(v) => Self::ObjectDetail(v.clone()),
            Self::SchemaObject(v) => Self::SchemaObject(v.clone()),
            Self::Tool(v) => Self::Tool(v.clone()),
            Self::Management(v) => Self::Management(v.clone()),
        }
    }
}

impl Render for WorkbenchRootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            locale,
            explorer_collapsed,
            explorer_width,
            has_tabs,
            active_tab_id,
            active_tab_opt,
            is_prod_active,
            is_staging_active,
            is_test_active,
            cmd_palette_open,
            obj_search_open,
            bg_popover_open,
            cell_viewer_open,
            confirm_open,
            any_overlay_open,
        ) = {
            let s = self.app_state.read(cx);
            let cmd_open = s.command_palette_open;
            let obj_open = s.object_search_open;
            let bg_open = s.bg_tasks_open;
            let cell_open = s.cell_viewer.is_some();
            let conf_open = s.pending_confirmation.is_some();
            let overlay = should_block_workspace_shortcut(s, self.lifecycle_panel.is_some());
            let exec_conn = s.execution_connection();
            let prod = exec_conn.is_some_and(|c| c.environment == Environment::Prod);
            let staging = !prod && exec_conn.is_some_and(|c| is_staging_tags(&c.tags));
            let test =
                !prod && !staging && exec_conn.is_some_and(|c| c.environment == Environment::Test);
            (
                s.tokens(),
                s.locale(),
                s.explorer_collapsed,
                s.explorer_width,
                !s.tabs.is_empty(),
                s.active_tab_id.clone(),
                s.active_tab().cloned(),
                prod,
                staging,
                test,
                cmd_open,
                obj_open,
                bg_open,
                cell_open,
                conf_open,
                overlay,
            )
        };

        // 浮层关闭即卸载并释放实体（含其内部 EditorState/tree-sitter-json 语法树与 AppState 观察订阅），
        // 避免 Esc / close_topmost_modal / close_all_modals / 按钮关闭后大对象与订阅长期滞留。
        let active_command_palette = if cmd_palette_open {
            let st = self.app_state.clone();
            Some(
                self.command_palette
                    .get_or_insert_with(|| cx.new(|cx| CommandPaletteModal::new(st, window, cx)))
                    .clone(),
            )
        } else {
            self.command_palette = None;
            None
        };
        let active_object_search = if obj_search_open {
            let st = self.app_state.clone();
            Some(
                self.object_search
                    .get_or_insert_with(|| cx.new(|cx| ObjectSearchModal::new(st, window, cx)))
                    .clone(),
            )
        } else {
            self.object_search = None;
            None
        };
        let active_cell_viewer = if cell_viewer_open {
            let st = self.app_state.clone();
            Some(
                self.cell_viewer_modal
                    .get_or_insert_with(|| cx.new(|cx| CellViewerModal::new(st, cx)))
                    .clone(),
            )
        } else {
            self.cell_viewer_modal = None;
            None
        };
        let active_bg_popover = if bg_popover_open {
            let st = self.app_state.clone();
            Some(
                self.bg_tasks_popover
                    .get_or_insert_with(|| cx.new(|cx| BackgroundTasksPopoverView::new(st, cx)))
                    .clone(),
            )
        } else {
            self.bg_tasks_popover = None;
            None
        };
        let active_confirmation = if confirm_open {
            let st = self.app_state.clone();
            Some(
                self.confirmation_modal
                    .get_or_insert_with(|| cx.new(|cx| TypedConfirmationModal::new(st, window, cx)))
                    .clone(),
            )
        } else {
            self.confirmation_modal = None;
            None
        };

        // Capture pre-overlay focus and restore prior control focus when overlays close (UI-01),
        // while healing dangling/unmounted focus so global shortcuts never require clicking first:
        // 1) Explorer collapsed, active tab changed, or focus became None.
        // 2) Require 2 consecutive unrendered frames before treating a non-rendered focus handle as
        //    stale, so newly mounted popovers/Select dropdowns/dialogs are never blurred on frame 1.
        let explorer_just_collapsed = !self.prev_explorer_collapsed && explorer_collapsed;
        let tab_changed = self.prev_active_tab_id != active_tab_id;
        self.prev_explorer_collapsed = explorer_collapsed;
        self.prev_active_tab_id = active_tab_id.clone();

        if explorer_collapsed && self.resizing_explorer {
            self.resizing_explorer = false;
            self.app_state.update(cx, |s, _| s.commit_explorer_width());
        }
        if explorer_just_collapsed || tab_changed {
            self.overlay_focus.invalidate_return_targets();
        }

        let current_focus = window.focused(cx);
        let current_rendered = current_focus
            .as_ref()
            .filter(|h| h.is_rendered(window))
            .cloned();
        let fallback_focus = self.focus_handle.clone();
        if let Some(target) = self.overlay_focus.sync_frame(
            any_overlay_open,
            confirm_open,
            current_rendered,
            |h| h.is_rendered(window),
            fallback_focus,
        ) {
            self.stale_focus_candidate = None;
            window.focus(&target, cx);
        } else if !any_overlay_open {
            let explicit_restore =
                explorer_just_collapsed || tab_changed || current_focus.is_none();
            let confirmed_stale = match current_focus {
                Some(ref handle) if !handle.is_rendered(window) => {
                    if self.stale_focus_candidate.as_ref() == Some(handle) {
                        self.stale_focus_candidate = None;
                        true
                    } else {
                        self.stale_focus_candidate = Some(handle.clone());
                        false
                    }
                }
                _ => {
                    self.stale_focus_candidate = None;
                    false
                }
            };
            if explicit_restore || confirmed_stale {
                self.stale_focus_candidate = None;
                window.focus(&self.focus_handle, cx);
            }
        } else {
            self.stale_focus_candidate = None;
        }

        if let Some(ref tab) = active_tab_opt {
            self.ensure_tab_view(tab, window, cx);
        }

        let workspace_content = if let Some(ref id) = active_tab_id
            && let Some(view) = self.tab_views.get(id)
        {
            view.render_any()
        } else {
            self.render_welcome_empty(&tokens, locale, cx)
                .into_any_element()
        };

        let mut body_row = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .pt(px(SHELL_INSET))
            .px(px(SHELL_INSET))
            .flex()
            .flex_row()
            .overflow_hidden();

        if !explorer_collapsed {
            let resizing = self.resizing_explorer;
            let primary = ThemeTokens::color(tokens.primary);
            let resizer_line = if resizing {
                primary
            } else {
                ThemeTokens::transparent()
            };
            let sidebar_panel = div()
                .w(px(explorer_width))
                .h_full()
                .flex_shrink_0()
                .rounded(ThemeTokens::radius_panel())
                .bg(ThemeTokens::color(tokens.panel))
                .shadow(tokens.panel_shadow())
                .overflow_hidden()
                .child(self.explorer.clone());

            let gutter_resizer = div()
                .id("workbench-explorer-resizer")
                .group("shell-gutter-resizer")
                .relative()
                .w(px(SHELL_INSET))
                .h_full()
                .flex_shrink_0()
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.resizing_explorer = true;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(2.0))
                        .h_full()
                        .my(px(12.0))
                        .rounded(px(1.0))
                        .bg(resizer_line)
                        .group_hover("shell-gutter-resizer", move |s| s.bg(primary)),
                );

            body_row = body_row.child(sidebar_panel).child(gutter_resizer);
        }

        let main_top_row = div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .when(has_tabs, |d| {
                d.bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.tab_strip.clone()),
            )
            .children(has_tabs.then(|| self.header_dock.clone()));

        let mut main_pane = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(ThemeTokens::radius_panel())
            .bg(ThemeTokens::color(tokens.surface))
            .shadow(tokens.panel_shadow())
            .when(is_prod_active, |d| {
                d.border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.danger, 0.55))
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(main_top_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(workspace_content),
            );

        if is_prod_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            );
        } else if is_staging_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.62)),
            );
        } else if is_test_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(ThemeTokens::color_alpha(tokens.env_test, 0.56)),
            );
        }

        body_row = body_row.child(main_pane);

        div()
            .id("zql-workbench-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(ThemeTokens::color(tokens.app_bg))
            .text_color(ThemeTokens::color(tokens.text))
            .text_size(px(FONT_MD))
            .when_some(locale_font_fallbacks(locale), |mut d, fallbacks| {
                d.text_style().font_fallbacks = Some(fallbacks);
                d
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            // Draggable Explorer PaneResizer handlers: transient in-memory resize during drag (P2-1)
            // + left-button & mouse-up-out guards to prevent sticky drag after leaving window (P2-11).
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing_explorer {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.finish_explorer_resize(cx);
                        return;
                    }
                    let x: f32 = ev.position.x.into();
                    let dock_w = x - SHELL_INSET;
                    this.app_state
                        .update(cx, |s, cx| s.set_explorer_width_transient(dock_w, cx));
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_explorer_resize(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_explorer_resize(cx);
                }),
            )
            // Global workbench keyboard actions (strictly gated by `has_blocking_overlay`, P1-6 / UI-02)
            .on_action(cx.listener(|this, _: &ToggleExplorer, window, cx| {
                if this.has_blocking_overlay(cx) {
                    return;
                }
                this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                if this.app_state.read(cx).explorer_collapsed {
                    window.focus(&this.focus_handle, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
                if this.has_blocking_overlay(cx) {
                    return;
                }
                this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.toggle_command_palette_action(Some(window), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenObjectSearch, window, cx| {
                this.toggle_object_search_action(Some(window), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenManagementCenter, _, cx| {
                if this.has_blocking_overlay(cx) {
                    return;
                }
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(None, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &NewSqlTab, _, cx| {
                this.open_new_sql_tab_action(cx);
            }))
            .on_action(cx.listener(|this, _: &NewCommandWindow, _, cx| {
                this.open_new_command_window_action(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.close_active_tab_action(Some(window), cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.request_close_window_or_hide(Some(window), cx);
            }))
            .on_action(cx.listener(|_, _: &HideApp, _, cx| {
                cx.hide();
            }))
            .on_action(cx.listener(|_, _: &HideOtherApps, _, cx| {
                cx.hide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &ShowAllApps, _, cx| {
                cx.unhide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &ZoomWindow, window, _| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|this, _: &ExecuteSql, window, cx| {
                this.trigger_active_sql_execute(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExecuteScript, window, cx| {
                this.trigger_active_sql_execute(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatSql, window, cx| {
                this.trigger_active_sql_format(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLineComment, window, cx| {
                this.trigger_active_sql_edit(
                    compute_toggle_line_comment,
                    |ws, w, cx| ws.toggle_line_comment(w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ToggleBlockComment, window, cx| {
                this.trigger_active_sql_edit(
                    compute_toggle_block_comment,
                    |ws, w, cx| ws.toggle_block_comment(w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &FindInEditor, window, cx| {
                this.trigger_active_find(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindReplace, window, cx| {
                this.trigger_active_find(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.trigger_active_sql_edit(
                    compute_duplicate_line_or_selection,
                    |ws, w, cx| ws.duplicate_line(w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.trigger_active_sql_edit(
                    compute_delete_line,
                    |ws, w, cx| ws.delete_line(w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.trigger_active_sql_edit(
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Up),
                    |ws, w, cx| ws.move_line(MoveLineDirection::Up, w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.trigger_active_sql_edit(
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Down),
                    |ws, w, cx| ws.move_line(MoveLineDirection::Down, w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &JoinLines, window, cx| {
                this.trigger_active_sql_edit(
                    compute_join_lines,
                    |ws, w, cx| ws.join_lines(w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| {
                this.trigger_active_sql_edit(
                    |t, s, e| compute_transform_case(t, s, e, CaseTransform::Toggle),
                    |ws, w, cx| ws.transform_case(CaseTransform::Toggle, w, cx),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SaveActiveTab, window, cx| {
                this.trigger_active_save(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RefreshExplorer, _, cx| {
                if this.has_blocking_overlay(cx) {
                    return;
                }
                if let Some(cid) = this.app_state.read(cx).active_connection_id {
                    this.trigger_manual_metadata_refresh(cid, None, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| {
                this.close_topmost_modal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab1, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(0, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab2, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(1, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab3, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(2, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab4, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(3, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab5, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(4, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab6, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(5, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab7, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(6, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab8, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(7, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateTab9, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.activate_tab_index(8, cx));
                }
            }))
            // Native OS Menu actions
            .on_action(cx.listener(|this, _: &AboutZql, _, cx| {
                if this.has_blocking_overlay(cx) {
                    return;
                }
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(Some(SettingsSection::About), cx);
                });
            }))
            .on_action(cx.listener(|this, _: &CheckUpdates, window, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(Some(SettingsSection::About), cx);
                });
                crate::updates::check_updates_into_state(
                    this.app_state.clone(),
                    this.tokio_rt.clone(),
                    true,
                    true,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &OpenDataDir, _, cx| {
                let dir = this.services.store.home().root().to_path_buf();
                this.open_dir_in_os_async(dir, AppMsg::MenuOpenDataDir, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenLogsDir, _, cx| {
                let dir = this.services.store.home().logs_dir();
                this.open_dir_in_os_async(dir, AppMsg::MenuOpenLogsDir, cx);
            }))
            .on_action(cx.listener(|this, _: &InstallZqlCli, _, cx| {
                let locale = this.app_state.read(cx).locale();
                match install_zql_cli_for(locale) {
                    Ok(msg) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(AppMsg::MenuInstallZqlCli.get(locale), None, err, cx);
                        });
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                if this.request_quit(cx) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenConnectionsMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Connections, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenDataSearchMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::DataSearch, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenBackupsMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Backups, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenDiagnosticsMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Sessions, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSchemaDiffMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::SchemaDiff, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenMigrationMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::SchemaExport, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenMcpMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.open_management(ManagementSection::Mcp, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenAuditMgmt, _, cx| {
                if !this.has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.open_management(ManagementSection::Audit, cx));
                }
            }))
            // Winc floating dual-panel shell on `app_bg` + transparent bottom StatusBar
            .child(body_row)
            .child(self.status_bar.clone())
            // Overlay stack: Lifecycle Panel, Palettes, Cell Viewer, Notification Center, Confirmation Modal (topmost)
            .children(self.lifecycle_panel.clone())
            .children(active_command_palette)
            .children(active_object_search)
            .children(active_cell_viewer)
            .children(active_bg_popover)
            .children(active_confirmation)
    }
}

fn map_active_op_to_summary(item: &ActiveOperationItem, state: &AppState) -> BackgroundTaskSummary {
    let kind = match item.kind {
        OperationKind::Backup => "BACKUP",
        OperationKind::Restore => "RESTORE",
        OperationKind::SqlFile => "SQL_FILE",
        OperationKind::CommandWindow => "COMMAND_WINDOW",
        OperationKind::ScheduledQuery => "SCHEDULED_QUERY",
        OperationKind::DataTransfer => "DATA_TRANSFER",
        OperationKind::Migration => "MIGRATION",
        OperationKind::DriverInstall => "DRIVER_INSTALL",
    };
    let connection_name = item
        .connection_id
        .and_then(|cid| state.connection_by_id(cid))
        .map(|c| c.name.clone());
    let progress_pct = item
        .progress_current
        .saturating_mul(100)
        .checked_div(item.progress_total)
        .map(|pct| pct.min(100) as u8);
    let status_text = match item.phase.as_deref() {
        Some(phase) if !phase.is_empty() => format!("{} · {}", item.status, phase),
        _ => item.status.clone(),
    };
    BackgroundTaskSummary {
        task_id: item.id.clone(),
        kind: kind.to_string(),
        title: item.title.clone(),
        connection_name,
        progress_pct,
        status_text,
        cancellable: true,
    }
}

#[cfg(test)]
mod close_guard_tests {
    use super::*;
    use zql_core::i18n::{contains_cjk, with_locale};

    #[test]
    fn closing_a_batch_accounts_for_all_unfinished_work_together() {
        for &loc in Locale::ALL {
            assert!(CloseGuard::default().reasons_for(loc).is_empty());
        }

        // Simplified Chinese
        let guard = CloseGuard {
            dirty: 3,
            running: 1,
            transactions: 1,
            submitting: 0,
        };
        let cn = guard.reasons_for(Locale::ZhCn);
        assert_eq!(cn.len(), 3);
        assert!(cn.iter().any(|s| s.contains("3 个标签页")));
        assert!(cn.iter().any(|s| s.contains("请求取消")));
        assert!(cn.iter().any(|s| s.contains("回滚")));

        // Traditional Chinese (Taiwan technical terms)
        let tw = guard.reasons_for(Locale::ZhTw);
        assert_eq!(tw.len(), 3);
        assert!(tw.iter().any(|s| s.contains("3 個分頁")));
        assert!(tw.iter().any(|s| s.contains("請求取消")));
        assert!(tw.iter().any(|s| s.contains("交易") && s.contains("回滾")));

        // English plural & singular forms + zero CJK
        let en_plural_guard = CloseGuard {
            dirty: 3,
            running: 2,
            transactions: 2,
            submitting: 4,
        };
        let en_plural_reasons = en_plural_guard.reasons_for(Locale::En);
        assert_eq!(en_plural_reasons.len(), 4);
        assert!(en_plural_reasons[0].contains("3 tabs have"));
        assert!(en_plural_reasons[1].contains("2 SQL queries are"));
        assert!(en_plural_reasons[2].contains("2 open manual SQL transactions;"));
        assert!(en_plural_reasons[3].contains("4 tabs are"));
        for reason in &en_plural_reasons {
            assert!(
                !contains_cjk(reason),
                "English reason contains CJK: {reason:?}"
            );
        }

        let en_singular_guard = CloseGuard {
            dirty: 1,
            running: 1,
            transactions: 1,
            submitting: 1,
        };
        let en_singular_reasons = en_singular_guard.reasons_for(Locale::En);
        assert_eq!(en_singular_reasons.len(), 4);
        assert!(en_singular_reasons[0].contains("1 tab has"));
        assert!(en_singular_reasons[1].contains("1 SQL query is"));
        assert!(en_singular_reasons[2].contains("1 open manual SQL transaction;"));
        assert!(en_singular_reasons[3].contains("1 tab is"));

        // `reasons()` delegates to `current_locale()`
        with_locale(Locale::En, || {
            let delegated = en_singular_guard.reasons();
            assert_eq!(delegated, en_singular_reasons);
        });
        with_locale(Locale::ZhTw, || {
            let delegated = guard.reasons();
            assert_eq!(delegated, tw);
        });
    }

    #[test]
    fn locale_font_fallbacks_match_platform_rules() {
        assert!(locale_font_fallbacks(Locale::En).is_none());
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                locale_font_fallbacks(Locale::ZhTw).unwrap().fallback_list(),
                &["PingFang TC".to_string(), "Hiragino Sans CNS".to_string()]
            );
            assert_eq!(
                locale_font_fallbacks(Locale::ZhCn).unwrap().fallback_list(),
                &["PingFang SC".to_string()]
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                locale_font_fallbacks(Locale::ZhTw).unwrap().fallback_list(),
                &[
                    "Microsoft JhengHei UI".to_string(),
                    "Microsoft JhengHei".to_string()
                ]
            );
            assert_eq!(
                locale_font_fallbacks(Locale::ZhCn).unwrap().fallback_list(),
                &[
                    "Microsoft YaHei UI".to_string(),
                    "Microsoft YaHei".to_string()
                ]
            );
        }
    }

    #[test]
    fn refresh_dynamic_tab_titles_tracks_locale_without_touching_custom_titles() {
        let mut tabs = vec![
            DocumentTab {
                id: DocumentTabId::CommandWindow("cmd-1".into()),
                title: AppMsg::TabCommandWindow.get(Locale::ZhCn).into(),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::CommandWindow("cmd-routine-1".into()),
                title: i18n::format_cmd_window_routine_title("sp_sync", Locale::ZhCn),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::ObjectDetail {
                    connection_id: 1,
                    schema: Some("public".into()),
                    name: "orders".into(),
                    object_type: "TABLE".into(),
                },
                title: format_table_structure_tab_title("orders", Locale::ZhCn),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::Sql("sql-1".into()),
                title: format_sql_tab_title(2, Locale::ZhCn),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::Sql("sql-custom".into()),
                title: "My Custom Report".into(),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
        ];

        assert!(refresh_dynamic_tab_titles(&mut tabs, Locale::En));
        assert_eq!(tabs[0].title, "Command Console");
        assert_eq!(tabs[1].title, "Console: sp_sync");
        assert_eq!(tabs[2].title, "orders · Structure");
        assert_eq!(tabs[3].title, "Query 2");
        assert_eq!(tabs[4].title, "My Custom Report");

        assert!(refresh_dynamic_tab_titles(&mut tabs, Locale::ZhTw));
        assert_eq!(tabs[0].title, "命令視窗");
        assert_eq!(tabs[1].title, "命令視窗: sp_sync");
        assert_eq!(tabs[2].title, "orders · 結構");
        assert_eq!(tabs[3].title, "查詢 2");
        assert_eq!(tabs[4].title, "My Custom Report");
    }

    #[test]
    fn build_schema_catalog_from_complete_loads_unthrottled_and_deduplicates_views() {
        let mut raw_objects: Vec<zql_engine::RawObjectSummary> = (0..500usize)
            .map(|i| zql_engine::RawObjectSummary {
                schema_name: Some("sales".into()),
                name: format!("tbl_{i:04}"),
                object_type: "TABLE".into(),
                remarks: None,
            })
            .collect();
        raw_objects.push(zql_engine::RawObjectSummary {
            schema_name: Some("sales".into()),
            name: "v_orders".into(),
            object_type: "VIEW".into(),
            remarks: Some("订单视图".into()),
        });
        raw_objects.push(zql_engine::RawObjectSummary {
            schema_name: Some("sales".into()),
            name: "mv_daily".into(),
            object_type: "MATERIALIZED_VIEW".into(),
            remarks: None,
        });

        let complete = CompleteSchemaCatalog {
            schema_name: Some("sales".into()),
            objects: Arc::new(raw_objects),
            schema_objects: Arc::new(vec![
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::View,
                    schema_name: Some("sales".into()),
                    name: "v_orders".into(),
                    status: "VALID".into(),
                    object_key: "View:sales:v_orders".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::MaterializedView,
                    schema_name: Some("sales".into()),
                    name: "mv_daily".into(),
                    status: "VALID".into(),
                    object_key: "MaterializedView:sales:mv_daily".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Function,
                    schema_name: Some("sales".into()),
                    name: "calc_tax".into(),
                    status: "VALID".into(),
                    object_key: "Function:sales:calc_tax".into(),
                    subtype: Some("SCALAR".into()),
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Procedure,
                    schema_name: Some("sales".into()),
                    name: "sync_ledger".into(),
                    status: "VALID".into(),
                    object_key: "Procedure:sales:sync_ledger".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Sequence,
                    schema_name: Some("sales".into()),
                    name: "seq_id".into(),
                    status: "VALID".into(),
                    object_key: "Sequence:sales:seq_id".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Trigger,
                    schema_name: Some("sales".into()),
                    name: "trg_audit".into(),
                    status: "VALID".into(),
                    object_key: "Trigger:sales:trg_audit".into(),
                    subtype: None,
                },
            ]),
        };

        let cat = build_schema_catalog_from_complete(
            7,
            Some("sales".into()),
            vec!["sales".into(), "analytics".into()],
            &complete,
        );

        assert!(cat.objects_loaded);
        assert!(!cat.remarks_loaded);
        assert!(!cat.has_more, "无前端截断阈值下 has_more 必须为 false");
        assert!(!cat.truncated);
        assert_eq!(cat.active_schema.as_deref(), Some("sales"));
        assert_eq!(cat.tables.len(), 500, "超过 200 张表也不应截断");
        assert_eq!(cat.views.len(), 1, "VIEW 必须去重且保留原始 remarks");
        assert_eq!(cat.views[0].comment.as_deref(), Some("订单视图"));
        assert_eq!(
            cat.materialized_views.len(),
            1,
            "MATERIALIZED_VIEW 必须去重"
        );
        assert_eq!(cat.functions.len(), 1);
        assert_eq!(cat.functions[0].comment.as_deref(), Some("SCALAR"));
        assert_eq!(cat.procedures.len(), 1);
        assert_eq!(cat.sequences.len(), 1);
        assert_eq!(cat.triggers.len(), 1);
        assert_eq!(cat.total_count, 506);
        assert_eq!(cat.loaded_count(), 506);
    }

    #[test]
    fn namespace_fetch_isolation_and_error_retry_never_creates_empty_catalog_shell() {
        let mut state = AppState::new(None);
        // 首次连接未拉取命名空间：允许拉取
        assert!(should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 正在加载时阻止并发重复拉取
        state.namespaces.insert(
            42,
            zql_ui_shell::NamespaceListState {
                schemas: Vec::new(),
                loading: true,
                error: None,
            },
        );
        assert!(!should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 加载失败时允许在切换页签/连接后自动重试
        state.namespaces.insert(
            42,
            zql_ui_shell::NamespaceListState {
                schemas: Vec::new(),
                loading: false,
                error: Some("connection timeout".into()),
            },
        );
        assert!(should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 成功后写入 namespaces 且绝不在 catalogs / schema_catalogs 中制造空壳目录
        let _ =
            state.apply_set_connection_namespaces(42, vec!["public".into(), "analytics".into()]);
        assert!(!should_fetch_connection_namespaces(&state, 42));
        assert_eq!(state.connection_schema_names(42), &["public", "analytics"]);
        assert!(!state.catalogs.contains_key(&42));
        assert!(state.schema_catalog_ref(42, Some("public")).is_none());

        // 真实返回 0 个命名空间也不应死循环重复拉取
        let _ = state.apply_set_connection_namespaces(99, Vec::new());
        assert!(!should_fetch_connection_namespaces(&state, 99));
    }

    #[test]
    fn explorer_object_remarks_load_only_when_enabled_and_unloaded() {
        let mut state = AppState::new(None);
        let mut cat = SchemaCatalog {
            active_schema: Some("public".into()),
            schemas: vec!["public".into()],
            objects_loaded: true,
            remarks_loaded: false,
            ..Default::default()
        };
        cat.push_items_dedup(vec![CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        }]);
        state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(cat));

        let mut in_flight = HashSet::new();
        // 默认关闭注释开关：绝不触发慢注释查库
        assert!(!state.explorer_show_comments);
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));

        // 开启开关后：允许按需拉取
        state.explorer_show_comments = true;
        assert!(should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));

        // 在途去重：同一 (cid, schema) 不重复触发
        in_flight.insert((1, "public".to_string()));
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("PUBLIC")
        ));
        in_flight.clear();

        // 回填完成（remarks_loaded = true）后不再重复查询
        let mut remarks = HashMap::new();
        remarks.insert("users".to_string(), "用户表".to_string());
        assert!(state.apply_schema_object_remarks(1, Some("public"), &remarks));
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));
    }

    #[test]
    fn metadata_invalidation_only_refreshes_matching_sidebar_scope() {
        // 不同连接不刷新左侧
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            2,
            Some("s1")
        ));
        // 同连接但后台 SQL 页签在 S2 执行 DDL，不覆盖左侧 S1 对象树
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            1,
            Some("s2")
        ));
        // 同连接同 Schema（忽略大小写与空白）才刷新左侧
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            Some("S1"),
            Some("S1"),
            1,
            Some("  s1 ")
        ));
        // 同连接全连接失效（schema == None）刷新左侧
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            1,
            None
        ));
        // explorer_schema 尚未显式设置时，按 active_catalog_schema 守卫不被 S2 覆盖
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            None,
            Some("s1"),
            1,
            Some("s2")
        ));
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            None,
            Some("s1"),
            1,
            Some("s1")
        ));
    }

    #[test]
    fn workbench_source_guards_enforce_unthrottled_catalog_and_deferred_modal_guard() {
        let workbench_src = include_str!("workbench.rs");
        let prod_end = workbench_src
            .find("#[cfg(test)]")
            .unwrap_or(workbench_src.len());
        let prod = &workbench_src[..prod_end];
        assert!(
            !prod.contains("EXPLORER_PAGE_SIZE"),
            "workbench.rs 生产代码不得残留 EXPLORER_PAGE_SIZE 前端分页切片"
        );
        assert!(
            prod.contains("list_complete_schema_catalog"),
            "workbench.rs 必须接入 list_complete_schema_catalog 全量共享目录"
        );
        assert!(
            prod.contains("GlobalState::is_in_deferred_context(cx)"),
            "close_topmost_modal 必须校验 GlobalState::is_in_deferred_context(cx)"
        );

        let app_src = include_str!("app.rs");
        let app_prod_end = app_src.find("#[cfg(test)]").unwrap_or(app_src.len());
        assert!(
            app_src[..app_prod_end].contains("GlobalState::is_in_deferred_context(cx)"),
            "app.rs 全局 CloseModal 入口必须校验 GlobalState::is_in_deferred_context(cx)"
        );

        let inv_fn_start = prod
            .find("fn invalidate_and_refresh(")
            .expect("invalidate_and_refresh exists");
        let inv_fn_end = prod[inv_fn_start..]
            .find("fn ensure_connection_namespaces(")
            .map(|rel| inv_fn_start + rel)
            .expect("ensure_connection_namespaces follows invalidate_and_refresh");
        let inv_fn_body = &prod[inv_fn_start..inv_fn_end];
        let inv_meta_pos = inv_fn_body
            .find("invalidate_connection(connection_id)")
            .expect("invalidate_connection call");
        let evict_pos = inv_fn_body
            .find("services.engine.pools.evict(connection_id)")
            .expect("pools.evict call");
        assert!(
            inv_meta_pos < evict_pos,
            "invalidate_and_refresh 必须先失效引擎元数据缓存再淘汰连接池"
        );
        assert!(
            inv_fn_body
                .contains("refresh_catalog_with_options(connection_id, explorer_schema, true, cx)"),
            "invalidate_and_refresh 必须以 force_reload=true 重新拉取，避免被并发编辑器旧缓存短路"
        );
    }

    #[test]
    fn force_reload_bypasses_cached_schema_catalog_even_after_concurrent_stale_writeback() {
        let mut state = AppState::new(None);
        let mut stale_cat = SchemaCatalog {
            active_schema: Some("public".into()),
            schemas: vec!["public".into()],
            objects_loaded: true,
            ..Default::default()
        };
        stale_cat.push_items_dedup(vec![CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "old_table".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        }]);
        state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(stale_cat));

        // 被动切 Schema（force_reload = false）允许零查库复用
        assert!(find_reusable_cached_catalog(&state, 1, Some("public"), false).is_some());
        assert!(find_reusable_cached_catalog(&state, 1, Some("  PUBLIC "), false).is_some());
        // 显式失效刷新（force_reload = true）即使已有完整缓存也必须跳过短路强制查库
        assert!(find_reusable_cached_catalog(&state, 1, Some("public"), true).is_none());
        // 未指定明确 Schema 时同样不走短路
        assert!(find_reusable_cached_catalog(&state, 1, None, false).is_none());
    }

    #[test]
    fn select_lru_eviction_targets_evicts_oldest_inactive_evictable_tabs_only() {
        let t1 = DocumentTabId::Sql("tab-1".into());
        let t2 = DocumentTabId::Sql("tab-2".into());
        let t3 = DocumentTabId::Sql("tab-3".into());
        let t4 = DocumentTabId::Sql("tab-4".into());

        let entries = vec![
            (t1.clone(), 1, 50, true),  // 最久未访问，可淘汰
            (t2.clone(), 2, 60, false), // 有未提交编辑/运行中，绝不淘汰
            (t3.clone(), 3, 50, true),  // 次久未访问，可淘汰
            (t4.clone(), 4, 50, true),  // 当前激活标签，绝不淘汰
        ];
        // 总计 210，预算 250 -> 无需淘汰
        assert!(select_lru_eviction_targets(&entries, Some(&t4), 250).is_empty());
        // 总计 210，预算 170 -> 仅需淘汰最旧的 t1 (210 - 50 = 160 <= 170)
        assert_eq!(
            select_lru_eviction_targets(&entries, Some(&t4), 170),
            vec![t1.clone()]
        );
        // 总计 210，预算 110 -> 跳过不可淘汰的 t2 与激活的 t4，依次淘汰 t1、t3 (210 - 100 = 110)
        assert_eq!(
            select_lru_eviction_targets(&entries, Some(&t4), 110),
            vec![t1, t3]
        );
    }

    #[tokio::test]
    async fn cancel_sql_file_target_cancels_coordinator_by_op_id_or_active_file_match() {
        let dir = std::env::temp_dir().join(format!("zql-p1-1-cancel-{}", uuid::Uuid::new_v4()));
        let services = AppServices::from_store(Arc::new(
            zql_store::Store::open_with_crypto(
                zql_store::AppHome::new(dir.clone()),
                Arc::new(zql_store::CryptoService::new("p1-1-cancel-test-key")),
            )
            .unwrap(),
        ));

        // 1. Explicit operation_id cancellation
        let guard1 = services
            .ops
            .coordinator
            .register_guarded(
                "sqlfile:101",
                OperationKind::SqlFile,
                Some(7),
                "big.sql",
                1024,
            )
            .await
            .unwrap();
        let tok1 = guard1.cancel_token();
        assert!(!tok1.is_cancelled());
        let hit1 = cancel_sql_file_target(
            &services.ops,
            &services.store,
            &SqlFileCancelTarget {
                connection_id: 7,
                job_id: Some(101),
                operation_id: Some("sqlfile:101".into()),
                file_path: "/tmp/big.sql".into(),
            },
        )
        .await;
        assert!(
            hit1,
            "P1-1: explicit sqlfile:<id> target must cancel active coordinator task"
        );
        assert!(tok1.is_cancelled());
        guard1.finish();

        // 2. Fallback match by (connection_id, file_name) when job_id/operation_id not yet resolved
        let guard2 = services
            .ops
            .coordinator
            .register_guarded(
                "sqlfile:202",
                OperationKind::SqlFile,
                Some(8),
                "migration.sql",
                2048,
            )
            .await
            .unwrap();
        let tok2 = guard2.cancel_token();
        let hit2 = cancel_sql_file_target(
            &services.ops,
            &services.store,
            &SqlFileCancelTarget {
                connection_id: 8,
                job_id: None,
                operation_id: None,
                file_path: "/var/data/migration.sql".into(),
            },
        )
        .await;
        assert!(
            hit2,
            "P1-1: fallback match by file_name on connection must cancel active task"
        );
        assert!(tok2.is_cancelled());
        guard2.finish();

        // 3. Non-existent task returns false so drawer keeps retrying until backend registers
        let miss = cancel_sql_file_target(
            &services.ops,
            &services.store,
            &SqlFileCancelTarget {
                connection_id: 99,
                job_id: Some(999),
                operation_id: Some("sqlfile:999".into()),
                file_path: "/tmp/nonexistent.sql".into(),
            },
        )
        .await;
        assert!(!miss);

        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn metadata_request_tracker_guards_catalog_namespaces_remarks_and_columns_against_stale_responses()
     {
        let mut tracker = MetadataRequestTracker::default();

        // 1. Invalidation synchronously increments catalog_seq even for non-sidebar schema (P1-2)
        let cat_old = tracker.begin_catalog(1);
        assert!(tracker.is_catalog_current(&cat_old));
        tracker.invalidate(1, Some("s2"));
        assert!(
            !tracker.is_catalog_current(&cat_old),
            "invalidate must synchronously bump catalog_seq even when schema != explorer_schema"
        );

        // 2. Remarks epoch guard: stale response after invalidation + new request MUST NOT remove
        //    new request's in-flight key and MUST return false (no stale writeback / no remarks_loaded=true)
        let rem_old = tracker.begin_remarks(1, Some("public"));
        assert!(tracker.is_remarks_in_flight(1, Some("PUBLIC")));
        tracker.invalidate(1, Some("public"));
        assert!(!tracker.is_remarks_in_flight(1, Some("public")));
        let rem_new = tracker.begin_remarks(1, Some("public"));
        assert!(tracker.is_remarks_in_flight(1, Some("public")));

        assert!(
            !tracker.finish_remarks(&rem_old),
            "stale remarks response must be rejected"
        );
        assert!(
            tracker.is_remarks_in_flight(1, Some("public")),
            "stale remarks completion must NOT delete the newer request's in-flight dedup key"
        );
        assert!(
            tracker.finish_remarks(&rem_new),
            "fresh remarks response must be accepted"
        );
        assert!(!tracker.is_remarks_in_flight(1, Some("public")));

        // 3. Namespace epoch guard: newer request or whole-connection invalidation rejects stale response
        let ns_old = tracker.begin_namespaces(2);
        let ns_new = tracker.begin_namespaces(2);
        assert!(!tracker.is_namespace_current(&ns_old));
        assert!(tracker.is_namespace_current(&ns_new));
        tracker.invalidate(2, None);
        assert!(!tracker.is_namespace_current(&ns_new));

        // 4. Table columns epoch guard: schema invalidation or newer load rejects stale response
        let col_old = tracker.begin_columns(3, Some("sales"), "Orders");
        let col_other_schema = tracker.begin_columns(3, Some("hr"), "employees");
        assert!(tracker.is_columns_current(&col_old));
        assert!(tracker.is_columns_current(&col_other_schema));
        tracker.invalidate(3, Some("SALES"));
        assert!(!tracker.is_columns_current(&col_old));
        assert!(
            tracker.is_columns_current(&col_other_schema),
            "single-schema invalidation must not invalidate unrelated schema's column request"
        );
        tracker.invalidate(3, None);
        assert!(!tracker.is_columns_current(&col_other_schema));

        // 5. InvalidationToken supersedes overlapping stale invalidations while surviving unrelated catalog loads
        let inv1 = tracker.invalidate(10, Some("s2"));
        assert!(tracker.is_invalidation_current(&inv1));
        let _unrelated_cat = tracker.begin_catalog(10);
        assert!(
            tracker.is_invalidation_current(&inv1),
            "unrelated catalog load must not suppress pending post-moka editor invalidation broadcast"
        );
        let inv2 = tracker.invalidate(10, Some("S2"));
        assert!(!tracker.is_invalidation_current(&inv1));
        assert!(tracker.is_invalidation_current(&inv2));
        let inv_all = tracker.invalidate(10, None);
        assert!(
            !tracker.is_invalidation_current(&inv2),
            "whole-connection invalidation must supersede prior schema invalidation"
        );
        assert!(tracker.is_invalidation_current(&inv_all));

        // 6. Pruning deleted connections invalidates all tokens belonging to deleted connections
        let cat_live = tracker.begin_catalog(10);
        let cat_deleted = tracker.begin_catalog(11);
        let inv_deleted = tracker.invalidate(11, None);
        let valid: HashSet<i64> = [10].into_iter().collect();
        tracker.prune_connections(&valid);
        assert!(tracker.is_catalog_current(&cat_live));
        assert!(!tracker.is_catalog_current(&cat_deleted));
        assert!(!tracker.is_invalidation_current(&inv_deleted));
    }

    #[test]
    fn blocking_overlay_gates_workspace_and_palette_shortcuts_accurately() {
        let mut state = AppState::new(None);
        assert!(!should_block_workspace_shortcut(&state, false));
        assert!(!should_block_palette_shortcut(&state, false));

        // Lifecycle panel blocks both workspace and palette shortcuts
        assert!(should_block_workspace_shortcut(&state, true));
        assert!(should_block_palette_shortcut(&state, true));

        // Command palette blocks workspace actions while allowing palette toggle/switch
        state.command_palette_open = true;
        assert!(should_block_workspace_shortcut(&state, false));
        assert!(!should_block_palette_shortcut(&state, false));
        state.command_palette_open = false;

        // Object search blocks workspace actions while allowing palette toggle/switch
        state.object_search_open = true;
        assert!(should_block_workspace_shortcut(&state, false));
        assert!(!should_block_palette_shortcut(&state, false));
        state.object_search_open = false;

        // View-local modal (e.g. SqlParameterModal / SqlExportModal / SqlFileExecutionDrawer) blocks both
        state.set_local_modal_active("sql-params:t1", true);
        assert!(should_block_workspace_shortcut(&state, false));
        assert!(should_block_palette_shortcut(&state, false));
        state.set_local_modal_active("sql-params:t1", false);

        // Background tasks popover blocks both
        state.bg_tasks_open = true;
        assert!(should_block_workspace_shortcut(&state, false));
        assert!(should_block_palette_shortcut(&state, false));
    }

    #[test]
    fn overlay_focus_tracker_restores_prior_control_supports_nested_confirm_and_safe_fallback() {
        let mut tracker = OverlayFocusTracker::<&'static str>::default();

        // Normal frame with SQL editor focused
        assert_eq!(
            tracker.sync_frame(false, false, Some("sql_editor"), |_| true, "root"),
            None
        );

        // 1. Open Command Palette via shortcut -> close via RestoreFocus -> restores "sql_editor"
        tracker.capture_before_overlay(Some("sql_editor"));
        assert_eq!(
            tracker.sync_frame(true, false, Some("sql_editor"), |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.resolve_restore_target(false, |_| true, "root"),
            Some("sql_editor")
        );
        // Subsequent render frame sees overlay_just_closed with "sql_editor" already focused:
        // MUST NOT stomp focus back to "root"!
        assert_eq!(
            tracker.sync_frame(false, false, Some("sql_editor"), |_| true, "root"),
            None
        );

        // 2. Local drawer steals focus before render (current_rendered = None on frame 1),
        //    then closes without RestoreFocus -> sync_frame restores "sql_editor" from last_non_overlay
        assert_eq!(
            tracker.sync_frame(true, false, None, |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.sync_frame(false, false, None, |_| true, "root"),
            Some("sql_editor")
        );

        // 3. Nested confirmation modal over export modal:
        //    closing confirmation restores export_modal; closing export modal restores sql_editor
        assert_eq!(
            tracker.sync_frame(true, false, Some("sql_editor"), |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.sync_frame(true, true, Some("export_modal"), |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.resolve_restore_target(true, |_| true, "root"),
            Some("export_modal")
        );
        assert_eq!(
            tracker.sync_frame(true, false, Some("export_modal"), |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.resolve_restore_target(false, |_| true, "root"),
            Some("sql_editor")
        );
        assert_eq!(
            tracker.sync_frame(false, false, Some("sql_editor"), |_| true, "root"),
            None
        );

        // 4. Destroyed original widget safely falls back to "root"
        tracker.capture_before_overlay(Some("destroyed_input"));
        assert_eq!(
            tracker.sync_frame(true, false, Some("destroyed_input"), |_| true, "root"),
            None
        );
        assert_eq!(
            tracker.resolve_restore_target(false, |h| *h != "destroyed_input", "root"),
            Some("root")
        );
        assert_eq!(
            tracker.sync_frame(false, false, Some("root"), |_| true, "root"),
            None
        );

        // 5. Tab switch invalidates stale return target and falls back to "root"
        tracker.capture_before_overlay(Some("old_tab_editor"));
        tracker.invalidate_return_targets();
        assert_eq!(
            tracker.resolve_restore_target(false, |_| true, "root"),
            Some("root")
        );
    }

    #[test]
    fn rekey_tab_view_map_updates_object_detail_key_and_prev_active_without_duplicate() {
        let old_id = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("scott".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
        };
        let new_id = DocumentTabId::ObjectDetail {
            connection_id: 1,
            schema: Some("scott".into()),
            name: "USERS".into(),
            object_type: "TABLE".into(),
        };
        let mut views = HashMap::new();
        views.insert(old_id.clone(), "live-object-detail-entity");
        let mut prev_active = Some(old_id.clone());

        assert!(rekey_tab_view_map(
            &mut views,
            &mut prev_active,
            &old_id,
            &new_id
        ));
        assert!(!views.contains_key(&old_id));
        assert_eq!(views.get(&new_id), Some(&"live-object-detail-entity"));
        assert_eq!(views.len(), 1);
        assert_eq!(prev_active.as_ref(), Some(&new_id));

        // Same-ID rekey is a no-op
        assert!(!rekey_tab_view_map(
            &mut views,
            &mut prev_active,
            &new_id,
            &new_id
        ));
    }

    #[test]
    fn resolve_focus_background_task_plan_routes_sql_file_command_window_and_management() {
        let mut state = AppState::new(None);
        state.connections = vec![
            zql_core::ConnectionProfile {
                id: 1,
                name: "dev-pg".into(),
                db_type: zql_core::DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/dev".into(),
                username: "dev".into(),
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: Vec::new(),
                default_schema: Some("public".into()),
                init_sql: None,
                description: None,
                ssh: zql_core::SshTunnelSummary::default(),
                created_at: String::new(),
                updated_at: String::new(),
            },
            zql_core::ConnectionProfile {
                id: 2,
                name: "analytics".into(),
                db_type: zql_core::DbType::MySql,
                jdbc_url: "jdbc:mysql://localhost:3306/analytics".into(),
                username: "ana".into(),
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: Vec::new(),
                default_schema: Some("analytics".into()),
                init_sql: None,
                description: None,
                ssh: zql_core::SshTunnelSummary::default(),
                created_at: String::new(),
                updated_at: String::new(),
            },
        ];
        state.active_connection_id = Some(1);
        let running_cmds = HashSet::new();

        // 1. SQL_FILE with no open SQL tab -> creates a new SQL tab on the job's connection (2)
        assert_eq!(
            resolve_focus_background_task_plan(
                &state,
                "sqlfile:42",
                "SQL_FILE",
                Some(2),
                &running_cmds
            ),
            FocusBackgroundTaskPlan::OpenNewSqlAndOpenFiles(2)
        );

        // 2. SQL_FILE with matching SQL tab open -> activates that tab and opens file drawer
        let sql_tab_2 = DocumentTabId::Sql("sql-conn-2".into());
        state.tabs.push(DocumentTab {
            id: sql_tab_2.clone(),
            title: "SQL 2".into(),
            connection_id: 2,
            execution_schema: Some("analytics".into()),
            dirty: false,
            initial_sql: None,
        });
        assert_eq!(
            resolve_focus_background_task_plan(
                &state,
                "sqlfile:42",
                "SQL_FILE",
                Some(2),
                &running_cmds
            ),
            FocusBackgroundTaskPlan::ActivateSqlAndOpenFiles(sql_tab_2)
        );

        // 3. COMMAND_WINDOW with no open console -> opens new CommandWindow tab
        assert_eq!(
            resolve_focus_background_task_plan(
                &state,
                "cmd:job-1",
                "COMMAND_WINDOW",
                Some(1),
                &running_cmds
            ),
            FocusBackgroundTaskPlan::OpenNewCommandWindow(1)
        );

        // 4. COMMAND_WINDOW prefers running CommandWindow tab on matching connection, or exact ID
        let cmd_idle = DocumentTabId::CommandWindow("cmd-idle".into());
        let cmd_running = DocumentTabId::CommandWindow("cmd-run".into());
        let cmd_exact = DocumentTabId::CommandWindow("job-99".into());
        for (id, cid) in [(&cmd_idle, 1), (&cmd_running, 1), (&cmd_exact, 2)] {
            state.tabs.push(DocumentTab {
                id: id.clone(),
                title: "Console".into(),
                connection_id: cid,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            });
        }
        let running_set: HashSet<DocumentTabId> = [cmd_running.clone()].into_iter().collect();
        assert_eq!(
            resolve_focus_background_task_plan(
                &state,
                "cmd:unknown",
                "COMMAND_WINDOW",
                Some(1),
                &running_set
            ),
            FocusBackgroundTaskPlan::ActivateCommandWindow(cmd_running)
        );
        assert_eq!(
            resolve_focus_background_task_plan(
                &state,
                "cmd:job-99",
                "COMMAND_WINDOW",
                Some(2),
                &running_set
            ),
            FocusBackgroundTaskPlan::ActivateCommandWindow(cmd_exact)
        );

        // 5. Management background tasks route to their management sections
        assert_eq!(
            resolve_focus_background_task_plan(&state, "backup:1", "BACKUP", None, &running_set),
            FocusBackgroundTaskPlan::OpenManagement(ManagementSection::Backups)
        );
        assert_eq!(
            resolve_focus_background_task_plan(&state, "mig:1", "MIGRATION", None, &running_set),
            FocusBackgroundTaskPlan::OpenManagement(ManagementSection::DatabaseMigration)
        );
    }

    #[test]
    fn connections_changed_refresh_decision_avoids_duplicates_and_recovers_missing_or_errored_catalogs()
     {
        let mut state = AppState::new(None);
        state.active_connection_id = Some(1);
        state.explorer_schema = Some("public".into());

        // Missing catalog -> triggers non-forced refresh
        assert_eq!(
            should_refresh_catalog_on_connections_changed(&state),
            Some((1, Some("public".into()), false))
        );

        // Already loading (e.g. just triggered by SelectConnection) -> skips duplicate refresh
        state.catalogs.insert(
            1,
            Arc::new(SchemaCatalog {
                active_schema: Some("public".into()),
                loading: true,
                ..Default::default()
            }),
        );
        assert_eq!(should_refresh_catalog_on_connections_changed(&state), None);
        assert!(is_same_catalog_load_in_flight(
            &state,
            1,
            Some("PUBLIC"),
            false
        ));
        assert!(!is_same_catalog_load_in_flight(
            &state,
            1,
            Some("sales"),
            false
        ));
        assert!(!is_same_catalog_load_in_flight(
            &state,
            1,
            Some("public"),
            true
        ));

        // Errored catalog (e.g. user fixed credentials and saved) -> triggers forced reload
        state.catalogs.insert(
            1,
            Arc::new(SchemaCatalog {
                active_schema: Some("public".into()),
                loading: false,
                error: Some("auth failed".into()),
                ..Default::default()
            }),
        );
        assert_eq!(
            should_refresh_catalog_on_connections_changed(&state),
            Some((1, Some("public".into()), true))
        );

        // Healthy loaded catalog -> no redundant refresh
        let healthy = SchemaCatalog {
            active_schema: Some("public".into()),
            objects_loaded: true,
            loading: false,
            error: None,
            ..Default::default()
        };
        state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(healthy));
        assert_eq!(should_refresh_catalog_on_connections_changed(&state), None);
    }

    #[test]
    fn wave4_source_guards_enforce_app_integration_contracts() {
        let wb = include_str!("workbench.rs");
        let wb_prod = &wb[..wb.find("#[cfg(test)]").unwrap_or(wb.len())];
        let app = include_str!("app.rs");
        let app_prod = &app[..app.find("#[cfg(test)]").unwrap_or(app.len())];
        let menus = include_str!("menus.rs");
        let menus_prod = &menus[..menus.find("#[cfg(test)]").unwrap_or(menus.len())];

        // P1-1: SqlWorkspaceView wired with real .with_cancel_file
        assert!(wb_prod.contains(".with_cancel_file("));
        assert!(wb_prod.contains("ops.coordinator.cancel("));

        // P1-3: manual refresh invalidates moka cache BEFORE emitting MetadataInvalidated
        let manual_start = wb_prod
            .find("fn trigger_manual_metadata_refresh(")
            .expect("trigger_manual_metadata_refresh exists");
        let manual_end = wb_prod[manual_start..]
            .find("fn invalidate_and_refresh(")
            .map(|r| manual_start + r)
            .expect("invalidate_and_refresh follows trigger_manual_metadata_refresh");
        let manual_body = &wb_prod[manual_start..manual_end];
        let inv_pos = manual_body
            .find("invalidate_connection(connection_id)")
            .expect("invalidate_connection in manual refresh");
        let emit_pos = manual_body
            .find("WorkbenchEvent::MetadataInvalidated")
            .expect("emit MetadataInvalidated in manual refresh");
        assert!(
            inv_pos < emit_pos,
            "P1-3: manual refresh must invalidate engine moka cache BEFORE emitting MetadataInvalidated"
        );

        // P1-3 (explorer refresh/retry path): invalidate_and_refresh clears racing frontend caches
        // and self-suppress re-emits MetadataInvalidated AFTER engine moka invalidation completes
        let inv_fn_end = wb_prod[manual_end..]
            .find("fn ensure_connection_namespaces(")
            .map(|r| manual_end + r)
            .expect("ensure_connection_namespaces follows invalidate_and_refresh");
        let inv_fn_body = &wb_prod[manual_end..inv_fn_end];
        let post_evict_pos = inv_fn_body
            .find("services.engine.pools.evict(connection_id)")
            .expect("pools.evict in invalidate_and_refresh");
        let post_tail = &inv_fn_body[post_evict_pos..];
        let post_clear_pos = post_tail
            .find("this.clear_frontend_metadata_caches(connection_id, schema.as_deref(), cx)")
            .expect("post-invalidation clear_frontend_metadata_caches in invalidate_and_refresh");
        let post_suppress_pos = post_tail
            .find("this.suppressed_self_invalidations")
            .expect("self-invalidation suppression push in invalidate_and_refresh");
        let post_emit_pos = post_tail
            .find("WorkbenchEvent::MetadataInvalidated")
            .expect("post-invalidation re-emit MetadataInvalidated in invalidate_and_refresh");
        let post_refresh_pos = post_tail
            .find("this.refresh_catalog_with_options(connection_id, explorer_schema, true, cx)")
            .expect("post-invalidation force refresh in invalidate_and_refresh");
        assert!(
            post_clear_pos < post_suppress_pos
                && post_suppress_pos < post_emit_pos
                && post_emit_pos < post_refresh_pos,
            "P1-3: invalidate_and_refresh must clear frontend caches -> suppress self -> re-emit MetadataInvalidated -> force refresh AFTER engine moka invalidation"
        );

        // P1-6 / UI-02: both app.rs and workbench.rs check blocking overlays
        assert!(app_prod.contains("has_blocking_overlay"));
        assert!(wb_prod.contains("has_blocking_overlay"));

        // UI-13 / UI-15 / UI-16 / P-02 / P-05
        assert!(wb_prod.contains("cv.trigger_execute(cx)"));
        assert!(wb_prod.contains("cv.cancel_for_close(cx)"));
        assert!(wb_prod.contains("is_tab_running_guarded"));
        assert!(wb_prod.contains("has_any_running_guard"));
        assert!(wb_prod.contains("WorkbenchEvent::TabIdChanged"));
        assert!(wb_prod.contains("WorkbenchEvent::FocusBackgroundTask"));
        assert!(wb_prod.contains("resolve_new_sql_tab_schema"));

        // P2-1 / P2-11: transient sidebar width + left button check + mouse_up_out + commit
        assert!(wb_prod.contains("set_explorer_width_transient"));
        assert!(wb_prod.contains("commit_explorer_width"));
        assert!(wb_prod.contains("on_mouse_up_out"));
        assert!(wb_prod.contains("ev.pressed_button != Some(MouseButton::Left)"));

        // P2-2: menus.rs uses non-blocking spawn (never .status()), workbench calls async helper
        assert!(menus_prod.contains(".spawn()"));
        assert!(!menus_prod.contains(".status()"));
        assert!(wb_prod.contains("open_dir_in_os_async"));

        // P2-9: app.rs startup update check respects auto_check_updates
        assert!(app_prod.contains("auto_check_updates"));
    }
}
