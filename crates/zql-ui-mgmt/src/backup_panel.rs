use crate::runtime::{
    delete_backup_history, ensure_production_confirmation, list_restore_jobs, request_confirmation,
    run_on_tokio, update_weak,
};
use crate::style::{
    MGMT_CONTENT_MAX_W, callout_box, centered_content, field_label, flat_row, group_header,
    inline_field, neutral_pill, section_stack, soft_pill,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
    },
    div, px,
};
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
    AppState, ConfirmationPrompt, FONT_MD, FONT_SM, PanelEmpty, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XS, ThemeTokens, inline_feedback_banner,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Map a database dialect to the exact native CLI backup method accepted by `BackupService`.
pub fn native_backup_method_for_db(db_type: DbType) -> Option<&'static str> {
    match db_type {
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => Some("MYSQLDUMP"),
        DbType::PostgreSql => Some("PG_DUMP"),
        DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => Some("ORACLE_EXP"),
        _ => None,
    }
}

/// Parse optional positive integer `retention_days` from form text.
pub fn parse_retention_days(raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse::<u32>()
        .ok()
        .filter(|&d| d > 0)
        .map(Some)
        .ok_or_else(|| "保留天数需为正整数。".into())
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
    restore_jobs: Vec<RestoreJobRecord>,
    storage_profiles: Vec<StorageProfileRecord>,
    native_tools: Option<NativeToolsResponse>,

    // Create / Edit Backup Task form
    editing_task_id: Option<i64>,
    task_enabled: bool,
    task_name_input: Entity<InputState>,
    task_scope: String,  // FULL | SCHEMA | TABLES
    task_method: String, // SQL | MYSQLDUMP | PG_DUMP | ORACLE_EXP
    task_schema_input: Entity<InputState>,
    task_tables_input: Entity<InputState>,
    task_cron_input: Entity<InputState>,
    task_tz_input: Entity<InputState>,
    task_retention_input: Entity<InputState>,
    task_retention_days_input: Entity<InputState>,
    task_retention_days_map: HashMap<i64, u32>,
    task_storage_id: Option<i64>,
    task_remote_path_input: Entity<InputState>,
    cron_preview: Vec<String>,

    // Verification result
    last_verify: Option<BackupVerificationResponse>,

    // Restore Center
    restore_file_input: Entity<InputState>,
    restore_source_kind: String,
    restore_source_id: i64,
    restore_conflict_mode: RestoreConflictMode,
    restore_format_override: Option<String>, // None = 自动检测; Some("SQL" | "PG_DUMP" | "ORACLE_DMP")
    restore_use_native_tool: bool,
    restore_ns_map_input: Entity<InputState>,
    restore_preflight: Option<RestorePreflightResponse>,

    // Storage Profile form (create + edit + SFTP/FTPS full fields + pre-save test)
    editing_sp_id: Option<i64>,
    sp_type: String, // SFTP | FTP | SMB | NFS
    sp_name_input: Entity<InputState>,
    sp_host_input: Entity<InputState>,
    sp_port_input: Entity<InputState>,
    sp_base_path_input: Entity<InputState>,
    sp_user_input: Entity<InputState>,
    sp_pass_input: Entity<InputState>,
    sp_sftp_auth_mode: String, // PASSWORD | PRIVATE_KEY
    sp_private_key_input: Entity<TextareaState>,
    sp_passphrase_input: Entity<InputState>,
    sp_fingerprint_input: Entity<InputState>,
    sp_skip_verify: bool,
    sp_ftp_tls_mode: String, // NONE | EXPLICIT | IMPLICIT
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
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let restore_file_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("待恢复 .sql / .dump / .dmp 备份文件绝对路径...")
        });
        let restore_input_sub =
            cx.subscribe_in(&restore_file_input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            });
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
            restore_jobs: Vec::new(),
            storage_profiles: Vec::new(),
            native_tools: None,
            editing_task_id: None,
            task_enabled: true,
            task_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 每日全库备份")),
            task_scope: "FULL".into(),
            task_method: "SQL".into(),
            task_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("Schema 名称（可选）")),
            task_tables_input: cx.new(|cx| InputState::new(window, cx).placeholder("表名（逗号分隔，TABLES 模式）")),
            task_cron_input: cx.new(|cx| InputState::new(window, cx).placeholder("Cron，例如 0 2 * * *").default_value("0 2 * * *")),
            task_tz_input: cx.new(|cx| InputState::new(window, cx).placeholder("时区，如 Asia/Shanghai").default_value("Asia/Shanghai")),
            task_retention_input: cx.new(|cx| InputState::new(window, cx).placeholder("保留份数").default_value("10")),
            task_retention_days_input: cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder("保留天数（可选）");
                if let Some(days) = env_retention_days {
                    st = st.default_value(days.to_string());
                }
                st
            }),
            task_retention_days_map: HashMap::new(),
            task_storage_id: None,
            task_remote_path_input: cx.new(|cx| InputState::new(window, cx).placeholder("远端目录（可选）")),
            cron_preview: Vec::new(),
            last_verify: None,
            restore_file_input,
            restore_source_kind: "UPLOAD".into(),
            restore_source_id: 0,
            restore_conflict_mode: RestoreConflictMode::Safe,
            restore_format_override: None,
            restore_use_native_tool: false,
            restore_ns_map_input: cx.new(|cx| InputState::new(window, cx).placeholder("命名空间映射（可选，如 src:dst）")),
            restore_preflight: None,
            editing_sp_id: None,
            sp_type: "SFTP".into(),
            sp_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("文件服务名称")),
            sp_host_input: cx.new(|cx| InputState::new(window, cx).placeholder("主机地址")),
            sp_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("端口")),
            sp_base_path_input: cx.new(|cx| InputState::new(window, cx).placeholder("基础路径 /backups")),
            sp_user_input: cx.new(|cx| InputState::new(window, cx).placeholder("用户名")),
            sp_pass_input: cx.new(|cx| InputState::new(window, cx).placeholder("密码（编辑留空保留原值）").masked(true)),
            sp_sftp_auth_mode: "PASSWORD".into(),
            sp_private_key_input: cx.new(|cx| TextareaState::new(window, cx).placeholder("SSH 私钥 PEM 内容（编辑留空保留原值）").rows(3)),
            sp_passphrase_input: cx.new(|cx| InputState::new(window, cx).placeholder("私钥密语（可选）").masked(true)),
            sp_fingerprint_input: cx.new(|cx| InputState::new(window, cx).placeholder("主机指纹 SHA256:...（可选）")),
            sp_skip_verify: false,
            sp_ftp_tls_mode: "NONE".into(),
            sp_share: cx.new(|cx| InputState::new(window, cx).placeholder("SMB 共享名")),
            sp_domain: cx.new(|cx| InputState::new(window, cx).placeholder("域（可选）")),
            sp_export: cx.new(|cx| InputState::new(window, cx).placeholder("NFS 导出路径，如 /exports")),
            sp_uid: cx.new(|cx| InputState::new(window, cx).placeholder("UID（65534）")),
            sp_gid: cx.new(|cx| InputState::new(window, cx).placeholder("GID（65534）")),
            sp_groups: cx.new(|cx| InputState::new(window, cx).placeholder("附加组，如 20,30")),
            busy: false,
            status_msg: None,
            _subs: vec![app_state_sub, restore_input_sub],
        };
        view.reload_all(window, cx);
        view
    }

    pub fn reload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let conn_id = self.app_state.read(cx).active_connection_id;
        let services = self.services.clone();
        self.tasks = services.ops.backup.list_tasks(conn_id).unwrap_or_default();
        self.history = services.ops.backup.list_history(None, 100).unwrap_or_default();
        self.restore_jobs = list_restore_jobs(&services.store, 50).unwrap_or_default();
        self.storage_profiles = services.store.list_storage_profiles().unwrap_or_default();
        self.detect_native_tools(window, cx);
        cx.notify();
    }

    fn detect_native_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let resp = run_on_tokio(async move { services.ops.native_tools.detect_all().await }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.native_tools = Some(resp);
                cx.notify();
            });
        })
        .detach();
    }

    fn preview_cron(&mut self, cx: &mut Context<Self>) {
        let expr = self.task_cron_input.read(cx).value().trim().to_string();
        let tz = self.task_tz_input.read(cx).value().trim().to_string();
        match preview_cron_schedule(&expr, if tz.is_empty() { None } else { Some(&tz) }, 5) {
            Ok(runs) => {
                self.cron_preview = runs;
                self.status_msg = Some((true, "Cron 计划表达式有效，已计算最近 5 次触发时间".into()));
            }
            Err(err) => {
                self.cron_preview.clear();
                self.status_msg = Some((false, err.message));
            }
        }
        cx.notify();
    }

    fn begin_edit_task(&mut self, task: &BackupTask, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.task_scope = task.scope.clone();
        self.task_method = task.backup_method.clone();
        self.task_storage_id = task.storage_profile_id;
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
            i.set_value(
                task.retention_count.unwrap_or(10).to_string(),
                window,
                cx,
            );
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
        self.status_msg = Some((true, format!("正在编辑备份任务「{}」", task.name)));
        cx.notify();
    }

    fn reset_task_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_task_id = None;
        self.task_enabled = true;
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
        match self.services.ops.backup.save_task(Some(task.id), &req, "desktop") {
            Ok(updated) => {
                self.status_msg = Some((
                    true,
                    format!(
                        "已{}备份任务「{}」",
                        if updated.enabled { "启用" } else { "停用" },
                        updated.name
                    ),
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
            let cancelled = run_on_tokio(async move {
                services.ops.backup.cancel_run(&rec).await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.status_msg = Some((
                    cancelled,
                    if cancelled {
                        "已请求取消运行中的备份任务".into()
                    } else {
                        "该备份任务已结束或无法取消".into()
                    },
                ));
                this.reload_all(window, cx);
            });
        })
        .detach();
    }

    fn save_backup_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.status_msg = Some((false, "请先选择活动连接。".into()));
            cx.notify();
            return;
        };
        let name = self.task_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.status_msg = Some((false, "任务名称不能为空。".into()));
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
            .split([',', '，'])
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
        let retention_days = match parse_retention_days(&retention_days_raw) {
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
                        format!("{} 暂不支持原生 CLI 备份，请选择逻辑 SQL 备份。", db_type.label()),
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
                let verb = if editing.is_some() { "已更新" } else { "已创建" };
                self.status_msg = Some((true, format!("{verb}备份任务「{}」", task.name)));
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

    fn prune_task_retention(&mut self, task: &BackupTask, window: &mut Window, cx: &mut Context<Self>) {
        let keep_count = task.retention_count.filter(|&k| k > 0).map(|k| k as usize);
        let retention_days = self.effective_retention_days_for_task(task.id, cx);
        if keep_count.is_none() && retention_days.is_none() {
            self.status_msg = Some((false, "请先设置保留份数或保留天数后再执行清理。".into()));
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
                this.busy = false;
                let days_hint = retention_days
                    .map(|d| format!("，保留天数 {d} 天"))
                    .unwrap_or_default();
                this.status_msg = Some((
                    true,
                    format!("任务「{tname}」保留策略清理完成：共删除 {pruned} 份过期备份{days_hint}"),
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
                this.busy = false;
                match res {
                    Ok((rec, pruned)) => {
                        let prune_suffix = if pruned > 0 {
                            format!("（按保留策略清理 {pruned} 份旧备份）")
                        } else {
                            String::new()
                        };
                        this.status_msg = Some((
                            rec.status == "SUCCESS",
                            format!(
                                "备份执行完成（{}）：{}{prune_suffix}",
                                rec.status,
                                rec.file_path.as_deref().unwrap_or("-")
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
            let res = run_on_tokio(async move {
                services.ops.backup.verify_history(&rec, "desktop").await
            })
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
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.status_msg = Some((false, "请先选择恢复目标连接。".into()));
            cx.notify();
            return;
        };
        let path = self.restore_file_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.status_msg = Some((false, "请填写待恢复文件路径或从备份历史中选择。".into()));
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
                this.busy = false;
                match res {
                    Ok(pf) => {
                        let summary = if pf.requires_native_tool {
                            format!(
                                "预检完成：格式 {}，需要原生工具 {}",
                                pf.file_format,
                                pf.native_tool.as_deref().unwrap_or("原生 CLI")
                            )
                        } else {
                            format!(
                                "预检完成：格式 {} · 约 {} 条语句 · 目标表 {} 张 · 冲突表 {} 张",
                                pf.file_format,
                                pf.statement_count,
                                pf.target_tables.len(),
                                pf.conflicting_tables.len()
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

    fn start_restore(&mut self, submit_background: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let path = self.restore_file_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.status_msg = Some((false, "待恢复文件路径不能为空。".into()));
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
                format!("执行数据库恢复 ({source_name})"),
                Some(format!(
                    "恢复格式 {detected_format}，冲突策略 {}，请谨慎核对预检结果。",
                    conflict_mode.code()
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
                this.busy = false;
                match res {
                    Ok(job) => {
                        let ok = matches!(job.status.as_str(), "SUCCESS" | "RUNNING" | "QUEUED");
                        let label = if submit_background {
                            format!("已后台提交恢复任务 #{}（状态：{}）", job.id, job.status)
                        } else {
                            format!("恢复任务 #{} 状态：{}", job.id, job.status)
                        };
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

    fn build_storage_request(&self, cx: &Context<Self>) -> Result<StorageProfileRequest, String> {
        let name = self.sp_name_input.read(cx).value().trim().to_string();
        let host = self.sp_host_input.read(cx).value().trim().to_string();
        if name.is_empty() || host.is_empty() {
            return Err("文件服务名称和主机地址不能为空。".into());
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let number = |field, label| {
            opt(field)
                .map(|v| {
                    v.parse::<i32>()
                        .ok()
                        .filter(|&n| n >= 0)
                        .ok_or_else(|| format!("{label} 应为非负整数。"))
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
        req.port = number(&self.sp_port_input, "端口")?;
        if req.port.is_some_and(|v| !(1..=65535).contains(&v)) {
            return Err("端口应在 1 到 65535 之间。".into());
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
        self.sp_sftp_auth_mode = sp
            .sftp_auth_mode
            .clone()
            .unwrap_or_else(|| "PASSWORD".into());
        self.sp_ftp_tls_mode = sp.ftp_tls_mode.clone().unwrap_or_else(|| "NONE".into());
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
        self.status_msg = Some((true, format!("正在编辑文件服务「{}」", sp.name)));
        cx.notify();
    }

    fn reset_storage_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_sp_id = None;
        self.sp_skip_verify = false;
        self.sp_sftp_auth_mode = "PASSWORD".into();
        self.sp_ftp_tls_mode = "NONE".into();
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
        let req = match self.build_storage_request(cx) {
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
                let verb = if self.editing_sp_id.is_some() {
                    "已更新"
                } else {
                    "已保存"
                };
                self.status_msg = Some((true, format!("{verb}文件服务「{}」", sp.name)));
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
        let req = match self.build_storage_request(cx) {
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
                this.busy = false;
                match res {
                    Ok(msg) => this.status_msg = Some((true, format!("草稿连接测试通过：{msg}"))),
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tasks = self.tasks.clone();
        let storage_profiles = self.storage_profiles.clone();
        div()
            .id("bk-tasks-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Create/edit task section
                    .child(
                        section_stack()
                            .child(group_header(
                                if self.editing_task_id.is_some() {
                                    "编辑备份任务"
                                } else {
                                    "新建备份任务"
                                },
                                None,
                                self.editing_task_id.map(|_| {
                                    Button::new("bk-cancel-edit")
                                        .ghost()
                                        .xsmall()
                                        .label("取消编辑")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reset_task_form(window, cx);
                                        }))
                                        .into_any_element()
                                }),
                                tokens,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(180.0))
                                            .child(Input::new(&self.task_name_input).xsmall()),
                                    )
                                    .children(["FULL", "SCHEMA", "TABLES"].into_iter().enumerate().map(
                                        |(i, sc)| {
                                            let active = self.task_scope == sc;
                                            Button::new(("bk-sc", i))
                                                .xsmall()
                                                .label(sc)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.task_scope = sc.into();
                                                    cx.notify();
                                                }))
                                        },
                                    ))
                                    .children(
                                        {
                                            let active_native = self
                                                .app_state
                                                .read(cx)
                                                .active_connection()
                                                .and_then(|c| native_backup_method_for_db(c.db_type));
                                            let mut methods: Vec<(&'static str, &'static str)> =
                                                vec![("SQL", "逻辑 SQL")];
                                            if let Some(m) = active_native {
                                                methods.push((m, m));
                                            } else {
                                                methods.push(("MYSQLDUMP", "MYSQLDUMP"));
                                                methods.push(("PG_DUMP", "PG_DUMP"));
                                                methods.push(("ORACLE_EXP", "ORACLE_EXP"));
                                            }
                                            methods
                                        }
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (m, lbl))| {
                                            let active = self.task_method == m;
                                            Button::new(("bk-m", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.task_method = m.into();
                                                    cx.notify();
                                                }))
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(div().w(px(160.0)).child(Input::new(&self.task_schema_input).xsmall()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(140.0))
                                            .child(Input::new(&self.task_tables_input).xsmall()),
                                    )
                                    .child(inline_field(
                                        "保留份数",
                                        div()
                                            .w(px(72.0))
                                            .child(Input::new(&self.task_retention_input).xsmall())
                                            .into_any_element(),
                                        tokens,
                                    ))
                                    .child(inline_field(
                                        "保留天数",
                                        div()
                                            .w(px(90.0))
                                            .child(Input::new(&self.task_retention_days_input).xsmall())
                                            .into_any_element(),
                                        tokens,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(div().w(px(160.0)).child(Input::new(&self.task_cron_input).xsmall()))
                                    .child(div().w(px(150.0)).child(Input::new(&self.task_tz_input).xsmall()))
                                    .child(
                                        Button::new("bk-cron-preview")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Clock)
                                            .label("预览计划")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.preview_cron(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(120.0))
                                            .child(Input::new(&self.task_remote_path_input).xsmall()),
                                    )
                                    .child(
                                        Button::new("bk-create-btn")
                                            .primary()
                                            .small()
                                            .icon(if self.editing_task_id.is_some() {
                                                IconName::Save
                                            } else {
                                                IconName::Plus
                                            })
                                            .label(if self.editing_task_id.is_some() {
                                                "更新任务"
                                            } else {
                                                "保存任务"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_backup_task(window, cx);
                                            })),
                                    ),
                            )
                            .when(!storage_profiles.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .flex_wrap()
                                        .child(field_label("目标存储：", tokens))
                                        .child(
                                            Button::new("bk-sp-local")
                                                .xsmall()
                                                .label("仅本地")
                                                .when(self.task_storage_id.is_none(), |b| b.secondary())
                                                .when(self.task_storage_id.is_some(), |b| b.ghost())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.task_storage_id = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .children(storage_profiles.into_iter().map(|sp| {
                                            let spid = sp.id;
                                            let active = self.task_storage_id == Some(spid);
                                            Button::new(("bk-sp", spid as usize))
                                                .xsmall()
                                                .label(format!("{} ({})", sp.name, sp.storage_type))
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.task_storage_id = Some(spid);
                                                    cx.notify();
                                                }))
                                        })),
                                )
                            })
                            .when(!self.cron_preview.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "最近计划触发：{}",
                                            self.cron_preview.join("  |  ")
                                        )),
                                )
                            }),
                    )
                    // Task list
                    .child(if tasks.is_empty() {
                        PanelEmpty::render(IconName::Clock, "暂无备份任务", None, tokens)
                            .into_any_element()
                    } else {
                        section_stack()
                            .child(group_header(
                                format!("备份任务列表 ({})", tasks.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .children(tasks.into_iter().map(|t| {
                                let tid = t.id;
                                let t_edit = t.clone();
                                let t_toggle = t.clone();
                                let t_prune = t.clone();
                                let enabled = t.enabled;
                                let days_text = self
                                    .task_retention_days_map
                                    .get(&tid)
                                    .map(|d| format!(" · 保留 {d} 天"))
                                    .unwrap_or_default();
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
                                                        soft_pill("已启用", tokens.success, tokens)
                                                    } else {
                                                        neutral_pill("已停用", tokens)
                                                    })
                                                    .child(soft_pill(
                                                        t.scope,
                                                        tokens.primary,
                                                        tokens,
                                                    ))
                                                    .child(neutral_pill(t.backup_method, tokens)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child(format!(
                                                        "Cron: {} · 保留 {} 份{days_text} · 上次状态: {}",
                                                        t.cron.as_deref().unwrap_or("手动"),
                                                        t.retention_count.unwrap_or(10),
                                                        t.last_status
                                                            .as_deref()
                                                            .unwrap_or("未运行")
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
                                                Button::new(("bk-toggle", tid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .label(if enabled { "停用" } else { "启用" })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.toggle_task_enabled(
                                                                &t_toggle, window, cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("bk-edit", tid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Pencil)
                                                    .label("编辑")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.begin_edit_task(
                                                                &t_edit, window, cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("bk-prune", tid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("清理过期")
                                                    .disabled(self.busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.prune_task_retention(
                                                                &t_prune, window, cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("bk-run", tid as usize))
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::Play)
                                                    .label("立即备份")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.run_backup_now(tid, window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("bk-del", tid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Trash)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let _ = this
                                                                .services
                                                                .ops
                                                                .backup
                                                                .delete_task(tid, "desktop");
                                                            this.reload_all(window, cx);
                                                        },
                                                    )),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_history_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let history = self.history.clone();
        let verify = self.last_verify.clone();
        div()
            .id("bk-hist-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .when_some(verify, |d, v| {
                        let c = if v.valid { tokens.success } else { tokens.danger };
                        d.child(
                            callout_box(c)
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(c))
                                        .child(format!(
                                            "校验结果 #{} ({})：{}",
                                            v.history_id,
                                            if v.valid { "通过" } else { "失败" },
                                            v.message
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "SHA-256: {} · 大小: {} B（文件级完整性校验，不等同于可恢复性证明）",
                                            v.actual_checksum, v.actual_size
                                        )),
                                ),
                        )
                    })
                    .child(if history.is_empty() {
                        PanelEmpty::render(IconName::FileText, "暂无备份历史记录", None, tokens)
                            .into_any_element()
                    } else {
                        section_stack()
                            .child(group_header(
                                format!("备份历史记录 ({})", history.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .children(history.into_iter().map(|h| {
                                let hid = h.id;
                                let h_verify = h.clone();
                                let h_cancel = h.clone();
                                let is_running = matches!(h.status.as_str(), "RUNNING" | "PENDING");
                                let fp = h.file_path.clone().unwrap_or_default();
                                let fp_copy = fp.clone();
                                let fp_restore = fp.clone();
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
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(soft_pill(
                                                        h.status.clone(),
                                                        if h.status == "SUCCESS" {
                                                            tokens.success
                                                        } else {
                                                            tokens.danger
                                                        },
                                                        tokens,
                                                    ))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .text_size(px(FONT_MD))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .truncate()
                                                            .child(fp),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child(format!(
                                                        "大小: {} B · 时间: {} · SHA256: {}",
                                                        h.file_size.unwrap_or(0),
                                                        h.started_at,
                                                        h.checksum_sha256
                                                            .as_deref()
                                                            .map(|s| &s[..s.len().min(16)])
                                                            .unwrap_or("-")
                                                    )),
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
                                                        .xsmall()
                                                        .icon(IconName::Square)
                                                        .label("取消任务")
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
                                                    .xsmall()
                                                    .icon(IconName::CircleCheck)
                                                    .label("校验 SHA-256")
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
                                                    .xsmall()
                                                    .label("用于恢复")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.restore_source_kind =
                                                                "BACKUP_HISTORY".into();
                                                            this.restore_source_id = hid;
                                                            this.restore_format_override = None;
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
                                            .child(
                                                Button::new(("bkh-copy", hid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Copy)
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                fp_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                            )
                                            .child(
                                                Button::new(("bkh-del", hid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Trash)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let _ = delete_backup_history(
                                                                &this.services.store,
                                                                hid,
                                                            );
                                                            this.reload_all(window, cx);
                                                        },
                                                    )),
                                            ),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_restore_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let jobs = self.restore_jobs.clone();
        let pf = self.restore_preflight.clone();
        let current_path = self.restore_file_input.read(cx).value().to_string();
        let detected_fmt =
            resolve_restore_file_format(&current_path, self.restore_format_override.as_deref());
        let is_binary_native = matches!(detected_fmt.as_str(), "PG_DUMP" | "ORACLE_DMP");
        div()
            .id("bk-restore-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        section_stack()
                            .child(group_header(
                                "恢复中心 — 本地备份文件或历史备份恢复",
                                None,
                                Some(
                                    soft_pill(
                                        format!("格式：{detected_fmt}"),
                                        if is_binary_native {
                                            tokens.warning
                                        } else {
                                            tokens.primary
                                        },
                                        tokens,
                                    )
                                    .into_any_element(),
                                ),
                                tokens,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(div().flex_1().min_w_0().child(Input::new(&self.restore_file_input).small()))
                                    .child(
                                        Button::new("rst-browse-file")
                                            .secondary()
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .label("选择文件…")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                                    files: true,
                                                    directories: false,
                                                    multiple: false,
                                                    prompt: Some("选择待恢复的备份文件 (.sql/.dump/.dmp)".into()),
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
                                                        update_weak(&weak, cx, |this, _, cx| {
                                                            this.restore_source_kind = "UPLOAD".into();
                                                            this.restore_source_id = 0;
                                                            this.restore_format_override = None;
                                                            this.restore_preflight = None;
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(field_label("文件格式：", tokens))
                                    .children(
                                        [
                                            (None, "自动检测 (.sql/.dump/.dmp)"),
                                            (Some("SQL"), "SQL"),
                                            (Some("PG_DUMP"), "PG_DUMP"),
                                            (Some("ORACLE_DMP"), "ORACLE_DMP"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (fmt, lbl))| {
                                            let active = self.restore_format_override.as_deref() == fmt;
                                            let fmt_owned = fmt.map(ToString::to_string);
                                            Button::new(("rst-fmt", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.restore_format_override = fmt_owned.clone();
                                                    cx.notify();
                                                }))
                                        }),
                                    )
                                    .when(!is_binary_native, |d| {
                                        d.child(
                                            Button::new("rst-use-native")
                                                .ghost()
                                                .xsmall()
                                                .icon(if self.restore_use_native_tool {
                                                    IconName::CircleCheck
                                                } else {
                                                    IconName::Square
                                                })
                                                .label("优先使用原生 CLI 工具")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.restore_use_native_tool =
                                                        !this.restore_use_native_tool;
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(div().flex_1().min_w(px(180.0)).child(Input::new(&self.restore_ns_map_input).xsmall()))
                                    .child(field_label("冲突策略：", tokens))
                                    .children(
                                        [
                                            (RestoreConflictMode::Safe, "SAFE 安全"),
                                            (RestoreConflictMode::Append, "APPEND 追加"),
                                            (RestoreConflictMode::Overwrite, "OVERWRITE 覆盖"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (cm, lbl))| {
                                            let active = self.restore_conflict_mode == cm;
                                            Button::new(("rst-cm", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(
                                                    active && cm == RestoreConflictMode::Overwrite,
                                                    |b| b.warning(),
                                                )
                                                .when(
                                                    active && cm != RestoreConflictMode::Overwrite,
                                                    |b| b.secondary(),
                                                )
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.restore_conflict_mode = cm;
                                                    cx.notify();
                                                }))
                                        }),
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
                                        Button::new("rst-preflight-btn")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Eye)
                                            .label("恢复预检 (Preflight)")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_preflight(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("rst-submit-bg-btn")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Clock)
                                            .label("后台提交恢复")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_restore(true, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("rst-start-btn")
                                            .danger()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("开始执行恢复")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_restore(false, window, cx);
                                            })),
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
                        let target_tables_preview = if p.target_tables.len() > 20 {
                            format!(
                                "{} 等共 {} 张表",
                                p.target_tables[..20].join("、"),
                                p.target_tables.len()
                            )
                        } else {
                            p.target_tables.join("、")
                        };
                        let conflict_tables_preview = if p.conflicting_tables.len() > 20 {
                            format!(
                                "{} 等共 {} 张表",
                                p.conflicting_tables[..20].join("、"),
                                p.conflicting_tables.len()
                            )
                        } else {
                            p.conflicting_tables.join("、")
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
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "预检摘要：目标 {} · 格式 {} · {} 条语句 · 令牌 {}",
                                                    p.target_db_type,
                                                    p.file_format,
                                                    p.statement_count,
                                                    &p.plan_token[..p.plan_token.len().min(12)]
                                                )),
                                        )
                                        .when(p.requires_native_tool, |d2| {
                                            d2.child(soft_pill(
                                                format!(
                                                    "需原生工具: {}",
                                                    p.native_tool.as_deref().unwrap_or("CLI")
                                                ),
                                                tokens.warning,
                                                tokens,
                                            ))
                                        }),
                                )
                                .when(!p.target_tables.is_empty(), |d2| {
                                    d2.child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "检测到的目标表 ({})：{}",
                                                p.target_tables.len(),
                                                target_tables_preview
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
                                            .child(format!(
                                                "⚠ 冲突表清单 ({})：{}",
                                                p.conflicting_tables.len(),
                                                conflict_tables_preview
                                            )),
                                    )
                                })
                                .when(p.ddl_commits_implicitly, |d2| {
                                    d2.child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child("⚠ 目标数据库方言中 DDL 会触发隐式事务提交，失败后可能无法完全回滚！"),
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
                        section_stack()
                            .child(group_header(
                                format!("恢复任务历史 ({})", jobs.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .children(jobs.into_iter().map(|j| {
                                flat_row(tokens)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_size(px(FONT_SM))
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
                                    .child(soft_pill(
                                        j.status.clone(),
                                        if j.status == "SUCCESS" {
                                            tokens.success
                                        } else {
                                            tokens.warning
                                        },
                                        tokens,
                                    ))
                            })),
                    ),
            )
    }

    fn render_storage_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let profiles = self.storage_profiles.clone();
        div()
            .id("bk-sp-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        section_stack()
                            .child(group_header(
                                if self.editing_sp_id.is_some() {
                                    "编辑文件服务配置"
                                } else {
                                    "添加远程文件服务"
                                },
                                None,
                                self.editing_sp_id.map(|_| {
                                    Button::new("sp-cancel-edit")
                                        .ghost()
                                        .xsmall()
                                        .label("取消编辑")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reset_storage_form(window, cx);
                                        }))
                                        .into_any_element()
                                }),
                                tokens,
                            ))
                            .child(
                                div().flex().items_center().gap(px(SPACE_XS)).children(
                                    ["SFTP", "FTP", "SMB", "NFS"].into_iter().enumerate().map(
                                        |(i, st)| {
                                            let active = self.sp_type == st;
                                            Button::new(("sp-type", i))
                                                .xsmall()
                                                .label(st)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if this.sp_type == st {
                                                        return;
                                                    }
                                                    this.sp_type = st.into();
                                                    this.sp_port_input.update(cx, |i, cx| {
                                                        i.set_value("", window, cx)
                                                    });
                                                    this.sp_pass_input.update(cx, |i, cx| {
                                                        i.set_value("", window, cx)
                                                    });
                                                    cx.notify();
                                                }))
                                        },
                                    ),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_name_input).xsmall()))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_host_input).xsmall()))
                                    .child(div().w(px(80.0)).child(Input::new(&self.sp_port_input).xsmall())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_base_path_input).xsmall()))
                                    .when(self.sp_type == "NFS", |row| row
                                        .child(div().w(px(120.0)).child(Input::new(&self.sp_uid).xsmall()))
                                        .child(div().w(px(120.0)).child(Input::new(&self.sp_gid).xsmall()))
                                        .child(div().w(px(160.0)).child(Input::new(&self.sp_groups).xsmall())))
                                    .when(self.sp_type != "NFS", |row| row
                                        .child(div().w(px(140.0)).child(Input::new(&self.sp_user_input).xsmall()))
                                        .when(self.sp_type != "SFTP" || self.sp_sftp_auth_mode == "PASSWORD", |r2| {
                                            r2.child(div().w(px(160.0)).child(Input::new(&self.sp_pass_input).xsmall()))
                                        })),
                            )
                            .when(self.sp_type == "SFTP", |form| {
                                form.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .flex_wrap()
                                        .child(field_label("SFTP 认证：", tokens))
                                        .children([("PASSWORD", "密码"), ("PRIVATE_KEY", "私钥 + 密语")].into_iter().enumerate().map(|(i, (mode, lbl))| {
                                            let active = self.sp_sftp_auth_mode == mode;
                                            Button::new(("sp-sftp-auth", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.sp_sftp_auth_mode = mode.into();
                                                    cx.notify();
                                                }))
                                        }))
                                        .child(div().flex_1().min_w(px(180.0)).child(Input::new(&self.sp_fingerprint_input).xsmall()))
                                        .child(
                                            Button::new("sp-skip-verify-sftp")
                                                .ghost()
                                                .xsmall()
                                                .icon(if self.sp_skip_verify { IconName::CircleCheck } else { IconName::Square })
                                                .label("跳过主机校验")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.sp_skip_verify = !this.sp_skip_verify;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .when(self.sp_sftp_auth_mode == "PRIVATE_KEY", |f2| {
                                    f2.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_SM))
                                            .child(Textarea::new(&self.sp_private_key_input).h(px(72.0)))
                                            .child(div().w(px(240.0)).child(Input::new(&self.sp_passphrase_input).xsmall())),
                                    )
                                })
                            })
                            .when(self.sp_type == "FTP", |form| {
                                form.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .flex_wrap()
                                        .child(field_label("FTPS TLS 模式：", tokens))
                                        .children([("NONE", "明文 FTP"), ("EXPLICIT", "显式 FTPS"), ("IMPLICIT", "隐式 FTPS")].into_iter().enumerate().map(|(i, (mode, lbl))| {
                                            let active = self.sp_ftp_tls_mode == mode;
                                            Button::new(("sp-ftp-tls", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.sp_ftp_tls_mode = mode.into();
                                                    cx.notify();
                                                }))
                                        }))
                                        .child(
                                            Button::new("sp-skip-verify-ftp")
                                                .ghost()
                                                .xsmall()
                                                .icon(if self.sp_skip_verify { IconName::CircleCheck } else { IconName::Square })
                                                .label("跳过 TLS 证书校验")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.sp_skip_verify = !this.sp_skip_verify;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .when(self.sp_type == "SMB", |row| row
                                        .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_share).xsmall()))
                                        .child(div().w(px(140.0)).child(Input::new(&self.sp_domain).xsmall())))
                                    .when(self.sp_type == "NFS", |row| row
                                        .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_export).xsmall())))
                                    .child(
                                        Button::new("sp-test-draft-btn")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Plug)
                                            .label("保存前测试连接")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.test_draft_storage_profile(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("sp-add-btn")
                                            .primary()
                                            .small()
                                            .icon(if self.editing_sp_id.is_some() { IconName::Save } else { IconName::Plus })
                                            .label(if self.editing_sp_id.is_some() {
                                                "更新文件服务"
                                            } else {
                                                "添加文件服务"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_storage_profile(window, cx);
                                            })),
                                    ),
                            )
                            .when(matches!(self.sp_type.as_str(), "SMB" | "NFS"), |form| {
                                let hint = if self.sp_type == "SMB" {
                                    "SMB 默认端口 445。填写共享名后，基础路径指共享内目录。共享名留空时仅访问本机挂载目录。"
                                } else {
                                    "NFSv3 默认端口 2049。填写导出路径后，基础路径指导出内目录。导出路径留空时仅访问本机挂载目录。"
                                };
                                form.child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(hint),
                                )
                            }),
                    )
                    .child(
                        section_stack()
                            .child(group_header(
                                format!("已配置文件服务 ({})", profiles.len()),
                                None,
                                None,
                                tokens,
                            ))
                            .children(profiles.into_iter().map(|sp| {
                                let spid = sp.id;
                                let sp_edit = sp.clone();
                                flat_row(tokens)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .min_w_0()
                                            .flex_1()
                                            .child(soft_pill(sp.storage_type, tokens.primary, tokens))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!(
                                                        "{} ({}:{})",
                                                        sp.name,
                                                        sp.host,
                                                        sp.port.unwrap_or(22)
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
                                                Button::new(("sp-edit", spid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Pencil)
                                                    .label("编辑")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.begin_edit_storage_profile(
                                                                &sp_edit, window, cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new(("sp-test", spid as usize))
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::Plug)
                                                    .label("测试连接")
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
                                                Button::new(("sp-del", spid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Trash)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let _ = this
                                                                .services
                                                                .store
                                                                .delete_storage_profile(spid);
                                                            this.reload_all(window, cx);
                                                        },
                                                    )),
                                            ),
                                    )
                            })),
                    ),
            )
    }

    fn render_native_tools_tab(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tools = self
            .native_tools
            .as_ref()
            .map(|r| r.tools.clone())
            .unwrap_or_default();
        div()
            .id("bk-tools-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content().child(
                    section_stack()
                        .child(group_header(
                            "本地原生备份/恢复 CLI 工具探测",
                            None,
                            Some(
                                Button::new("bk-redetect")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .label("重新探测")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.detect_native_tools(window, cx);
                                    }))
                                    .into_any_element(),
                            ),
                            tokens,
                        ))
                        .children(tools.into_iter().map(|t| {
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
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(t.display_name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(format!(
                                                    "路径: {} · 版本: {}",
                                                    t.resolved_path.as_deref().unwrap_or("未找到"),
                                                    t.version.as_deref().unwrap_or("-")
                                                )),
                                        ),
                                )
                                .child(if t.available {
                                    soft_pill("可用", tokens.success, tokens)
                                } else {
                                    neutral_pill("未安装", tokens)
                                })
                        })),
                ),
            )
    }
}

impl Render for BackupPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let tab_idx = match self.sub_tab {
            BackupSubTab::Tasks => 0,
            BackupSubTab::History => 1,
            BackupSubTab::Restore => 2,
            BackupSubTab::Storage => 3,
            BackupSubTab::NativeTools => 4,
        };
        let sub_bar = TabBar::new("bk-sub-tabs")
            .underline()
            .selected_index(tab_idx)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.sub_tab = match *ix {
                    1 => BackupSubTab::History,
                    2 => BackupSubTab::Restore,
                    3 => BackupSubTab::Storage,
                    4 => BackupSubTab::NativeTools,
                    _ => BackupSubTab::Tasks,
                };
                cx.notify();
            }))
            .child(Tab::new().label("备份任务"))
            .child(Tab::new().label("备份历史"))
            .child(Tab::new().label("恢复中心"))
            .child(Tab::new().label("文件服务"))
            .child(Tab::new().label("原生工具"));

        let content = match self.sub_tab {
            BackupSubTab::Tasks => self.render_tasks_tab(&tokens, cx).into_any_element(),
            BackupSubTab::History => self.render_history_tab(&tokens, cx).into_any_element(),
            BackupSubTab::Restore => self.render_restore_tab(&tokens, cx).into_any_element(),
            BackupSubTab::Storage => self.render_storage_tab(&tokens, cx).into_any_element(),
            BackupSubTab::NativeTools => self.render_native_tools_tab(&tokens, cx).into_any_element(),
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

trait BkWhenExt: Sized {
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

impl BkWhenExt for gpui_kit::Div {}
impl BkWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_backup_method_maps_supported_dialects_cleanly() {
        assert_eq!(native_backup_method_for_db(DbType::MySql), Some("MYSQLDUMP"));
        assert_eq!(native_backup_method_for_db(DbType::MariaDb), Some("MYSQLDUMP"));
        assert_eq!(native_backup_method_for_db(DbType::PostgreSql), Some("PG_DUMP"));
        assert_eq!(native_backup_method_for_db(DbType::Oracle), Some("ORACLE_EXP"));
        assert_eq!(native_backup_method_for_db(DbType::Dameng), Some("ORACLE_EXP"));
        assert_eq!(native_backup_method_for_db(DbType::Sqlite), None);
    }

    #[test]
    fn restore_format_detection_and_retention_days_parsing_work() {
        assert_eq!(resolve_restore_file_format("/backups/daily.sql", None), "SQL");
        assert_eq!(resolve_restore_file_format("/backups/pg.dump", None), "PG_DUMP");
        assert_eq!(resolve_restore_file_format("/backups/ora.dmp", None), "ORACLE_DMP");
        assert_eq!(
            resolve_restore_file_format("/backups/daily.sql", Some("PG_DUMP")),
            "PG_DUMP"
        );
        assert_eq!(parse_retention_days("").unwrap(), None);
        assert_eq!(parse_retention_days("30").unwrap(), Some(30));
        assert!(parse_retention_days("0").is_err());
        assert!(parse_retention_days("-5").is_err());
    }
}
