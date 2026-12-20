use crate::runtime::{
    delete_backup_history, ensure_production_confirmation, list_restore_jobs, run_on_tokio,
    update_weak,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
    },
    div, px,
};
use zql_core::{BackupTask, DbType};
use zql_ops::{
    AppServices, BackupStorageRegistry, BackupVerificationResponse, NativeToolsResponse,
    RestorePreflightResponse, RestoreStartRequest, preview_cron_schedule,
};
use zql_store::{
    BackupHistoryRecord, BackupTaskRequest, RestoreJobRecord, StorageProfileRecord,
    StorageProfileRequest,
};
use zql_ui_shell::{AppState, FONT_MD, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens, pill_badge};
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

    // Create Backup Task form
    task_name_input: Entity<InputState>,
    task_scope: String,  // FULL | SCHEMA | TABLES
    task_method: String, // SQL | NATIVE
    task_schema_input: Entity<InputState>,
    task_tables_input: Entity<InputState>,
    task_cron_input: Entity<InputState>,
    task_tz_input: Entity<InputState>,
    task_retention_input: Entity<InputState>,
    task_storage_id: Option<i64>,
    task_remote_path_input: Entity<InputState>,
    cron_preview: Vec<String>,

    // Verification result
    last_verify: Option<BackupVerificationResponse>,

    // Restore Center
    restore_file_input: Entity<InputState>,
    restore_source_kind: String,
    restore_source_id: i64,
    restore_conflict_mode: String, // SKIP | OVERWRITE | FAIL
    restore_ns_map_input: Entity<InputState>,
    restore_preflight: Option<RestorePreflightResponse>,

    // Storage Profile form
    sp_type: String, // SFTP | FTP | SMB | NFS
    sp_name_input: Entity<InputState>,
    sp_host_input: Entity<InputState>,
    sp_port_input: Entity<InputState>,
    sp_base_path_input: Entity<InputState>,
    sp_user_input: Entity<InputState>,
    sp_pass_input: Entity<InputState>,
    sp_share: Entity<InputState>,
    sp_domain: Entity<InputState>,
    sp_export: Entity<InputState>,
    sp_uid: Entity<InputState>,
    sp_gid: Entity<InputState>,
    sp_groups: Entity<InputState>,

    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl BackupPanelView {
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
            sub_tab: BackupSubTab::Tasks,
            tasks: Vec::new(),
            history: Vec::new(),
            restore_jobs: Vec::new(),
            storage_profiles: Vec::new(),
            native_tools: None,
            task_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 每日全库备份")),
            task_scope: "FULL".into(),
            task_method: "SQL".into(),
            task_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("Schema 名称（可选）")),
            task_tables_input: cx.new(|cx| InputState::new(window, cx).placeholder("表名（逗号分隔，TABLES 模式）")),
            task_cron_input: cx.new(|cx| InputState::new(window, cx).placeholder("Cron，例如 0 2 * * *").default_value("0 2 * * *")),
            task_tz_input: cx.new(|cx| InputState::new(window, cx).placeholder("时区，如 Asia/Shanghai").default_value("Asia/Shanghai")),
            task_retention_input: cx.new(|cx| InputState::new(window, cx).placeholder("保留份数").default_value("10")),
            task_storage_id: None,
            task_remote_path_input: cx.new(|cx| InputState::new(window, cx).placeholder("远端目录（可选）")),
            cron_preview: Vec::new(),
            last_verify: None,
            restore_file_input: cx.new(|cx| InputState::new(window, cx).placeholder("待恢复 .sql / 备份文件绝对路径...")),
            restore_source_kind: "UPLOAD".into(),
            restore_source_id: 0,
            restore_conflict_mode: "FAIL".into(),
            restore_ns_map_input: cx.new(|cx| InputState::new(window, cx).placeholder("命名空间映射（可选，如 src:dst）")),
            restore_preflight: None,
            sp_type: "SFTP".into(),
            sp_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("文件服务名称")),
            sp_host_input: cx.new(|cx| InputState::new(window, cx).placeholder("主机地址")),
            sp_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("端口")),
            sp_base_path_input: cx.new(|cx| InputState::new(window, cx).placeholder("基础路径 /backups")),
            sp_user_input: cx.new(|cx| InputState::new(window, cx).placeholder("用户名")),
            sp_pass_input: cx.new(|cx| InputState::new(window, cx).placeholder("密码").masked(true)),
            sp_share: cx.new(|cx| InputState::new(window, cx).placeholder("SMB 共享名")),
            sp_domain: cx.new(|cx| InputState::new(window, cx).placeholder("域（可选）")),
            sp_export: cx.new(|cx| InputState::new(window, cx).placeholder("NFS 导出路径，如 /exports")),
            sp_uid: cx.new(|cx| InputState::new(window, cx).placeholder("UID（65534）")),
            sp_gid: cx.new(|cx| InputState::new(window, cx).placeholder("GID（65534）")),
            sp_groups: cx.new(|cx| InputState::new(window, cx).placeholder("附加组，如 20,30")),
            busy: false,
            status_msg: None,
            _app_state_sub,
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

    fn create_backup_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            enabled: true,
            ..Default::default()
        };

        match self.services.ops.backup.create_task(&req, "desktop") {
            Ok(task) => {
                self.status_msg = Some((true, format!("已创建备份任务「{}」", task.name)));
                self.task_name_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.reload_all(window, cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn run_backup_now(&mut self, task_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services.ops.backup.run_task(task_id, "desktop").await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            rec.status == "SUCCESS",
                            format!(
                                "备份执行完成（{}）：{}",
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
                    .preflight(&PathBuf::from(&path), conn_id, None)
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(pf) => {
                        this.status_msg = Some((
                            pf.valid,
                            format!(
                                "预检完成：共约 {} 条语句，格式 {}",
                                pf.statement_count, pf.file_format
                            ),
                        ));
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

    fn start_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let source_kind = self.restore_source_kind.clone();
        let source_id = self.restore_source_id;
        let conflict_mode = self.restore_conflict_mode.clone();

        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("执行数据库恢复 ({source_name})"),
                Some("恢复操作将在目标数据库执行备份脚本，请谨慎核对预检结果。".into()),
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
                    .restore
                    .execute_restore(&RestoreStartRequest {
                        source_kind,
                        source_id,
                        source_name,
                        source_file_path: path,
                        target_connection_id: conn_id,
                        conflict_mode,
                        namespace_mapping: ns_map,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(job) => {
                        this.status_msg = Some((
                            job.status == "SUCCESS",
                            format!("恢复任务 #{} 状态：{}", job.id, job.status),
                        ));
                        this.reload_all(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_storage_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.sp_name_input.read(cx).value().trim().to_string();
        let host = self.sp_host_input.read(cx).value().trim().to_string();
        if name.is_empty() || host.is_empty() {
            self.status_msg = Some((false, "文件服务名称和主机地址不能为空。".into()));
            cx.notify();
            return;
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let mut req = StorageProfileRequest {
            name,
            storage_type: self.sp_type.clone(),
            host,
            base_path: opt(&self.sp_base_path_input),
            enabled: true,
            ..Default::default()
        };
        let number = |field, label| {
            opt(field).map(|v| v.parse::<i32>().ok().filter(|&n| n >= 0)
                .ok_or_else(|| format!("{label} 应为非负整数。"))).transpose()
        };
        let mut validate = || -> Result<(), String> {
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
                if self.sp_type == "SMB" {
                    req.smb_share = opt(&self.sp_share);
                    req.smb_domain = opt(&self.sp_domain);
                }
            }
            Ok(())
        };
        if let Err(msg) = validate() {
            self.status_msg = Some((false, msg));
            cx.notify();
            return;
        }
        match self.services.store.create_storage_profile(&req) {
            Ok(sp) => {
                self.status_msg = Some((true, format!("已保存文件服务「{}」", sp.name)));
                self.sp_name_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.sp_pass_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.reload_all(window, cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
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
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // Create task card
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
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("新建备份任务"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(Input::new(&self.task_name_input).xsmall()))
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
                                    .gap(px(8.0))
                                    .child(div().w(px(160.0)).child(Input::new(&self.task_schema_input).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.task_tables_input).xsmall()))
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
                                            .child(div().w(px(72.0)).child(Input::new(&self.task_retention_input).xsmall())),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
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
                                    .child(div().flex_1().child(Input::new(&self.task_remote_path_input).xsmall()))
                                    .child(
                                        Button::new("bk-create-btn")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("保存任务")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_backup_task(window, cx);
                                            })),
                                    ),
                            )
                            .when(!storage_profiles.is_empty(), |d| {
                                d.child(
                                    div().flex().items_center().gap(px(4.0)).flex_wrap().child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("目标存储："),
                                    )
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
                                        .text_size(px(FONT_XS))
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
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(tasks.into_iter().map(|t| {
                                let tid = t.id;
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
                                                            .child(t.name),
                                                    )
                                                    .child(pill_badge(t.scope, tokens.primary, tokens.primary_soft))
                                                    .child(pill_badge(t.backup_method, tokens.text_secondary, tokens.surface)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_XS))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                    .child(format!(
                                                        "Cron: {} · 保留 {} 份 · 上次状态: {}",
                                                        t.cron.as_deref().unwrap_or("手动"),
                                                        t.retention_count.unwrap_or(10),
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
                                                Button::new(("bk-run", tid as usize))
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::Play)
                                                    .label("立即备份")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.run_backup_now(tid, window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new(("bk-del", tid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Trash)
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        let _ = this.services.ops.backup.delete_task(tid, "desktop");
                                                        this.reload_all(window, cx);
                                                    })),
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
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when_some(verify, |d, v| {
                        let c = if v.valid { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(c, 0.35))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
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
                                        .text_size(px(FONT_XS))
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
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(history.into_iter().map(|h| {
                                let hid = h.id;
                                let h_verify = h.clone();
                                let fp = h.file_path.clone().unwrap_or_default();
                                let fp_copy = fp.clone();
                                let fp_restore = fp.clone();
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
                                            .gap(px(2.0))
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(pill_badge(
                                                        h.status.clone(),
                                                        if h.status == "SUCCESS" {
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
                                                            .truncate()
                                                            .child(fp),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(FONT_XS))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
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
                                            .gap(px(4.0))
                                            .child(
                                                Button::new(("bkh-verify", hid as usize))
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::CircleCheck)
                                                    .label("校验 SHA-256")
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.verify_history(h_verify.clone(), window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new(("bkh-restore", hid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("用于恢复")
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.restore_source_kind = "BACKUP_HISTORY".into();
                                                        this.restore_source_id = hid;
                                                        this.restore_file_input.update(cx, |i, cx| {
                                                            i.set_value(fp_restore.clone(), window, cx);
                                                        });
                                                        this.sub_tab = BackupSubTab::Restore;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new(("bkh-copy", hid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Copy)
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                                            fp_copy.clone(),
                                                        ));
                                                    }),
                                            )
                                            .child(
                                                Button::new(("bkh-del", hid as usize))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Trash)
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        let _ = delete_backup_history(&this.services.store, hid);
                                                        this.reload_all(window, cx);
                                                    })),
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
        div()
            .id("bk-restore-scroll")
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
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("恢复中心 — 本地备份文件或历史备份恢复"),
                            )
                            .child(Input::new(&self.restore_file_input).small())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(Input::new(&self.restore_ns_map_input).xsmall()))
                                    .children(["FAIL", "SKIP", "OVERWRITE"].into_iter().enumerate().map(
                                        |(i, cm)| {
                                            let active = self.restore_conflict_mode == cm;
                                            Button::new(("rst-cm", i))
                                                .xsmall()
                                                .label(cm)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.restore_conflict_mode = cm.into();
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.0))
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
                                        Button::new("rst-start-btn")
                                            .danger()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("开始执行恢复")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_restore(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(pf, |d, p| {
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(
                                    if p.ddl_commits_implicitly {
                                        tokens.warning
                                    } else {
                                        tokens.primary
                                    },
                                    0.10,
                                ))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "预检摘要：目标 {} · {} 条语句 · 令牌 {}",
                                            p.target_db_type,
                                            p.statement_count,
                                            &p.plan_token[..p.plan_token.len().min(12)]
                                        )),
                                )
                                .when(p.ddl_commits_implicitly, |d2| {
                                    d2.child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.warning))
                                            .child("⚠ 目标数据库方言中 DDL 会触发隐式事务提交，失败后可能无法完全回滚！"),
                                    )
                                })
                                .children(p.warnings.into_iter().map(|w| {
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!("• {w}"))
                                })),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(format!("恢复任务历史 ({})", jobs.len())),
                    )
                    .children(jobs.into_iter().map(|j| {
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
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(format!(
                                        "#{} {} → {} ({}/{})",
                                        j.id, j.source_name, j.target_db_type, j.progress_current, j.progress_total
                                    )),
                            )
                            .child(pill_badge(
                                j.status.clone(),
                                if j.status == "SUCCESS" {
                                    tokens.success
                                } else {
                                    tokens.warning
                                },
                                tokens.surface,
                            ))
                    })),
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
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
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
                                    .gap(px(4.0))
                                    .children(["SFTP", "FTP", "SMB", "NFS"].into_iter().enumerate().map(
                                        |(i, st)| {
                                            let active = self.sp_type == st;
                                            Button::new(("sp-type", i))
                                                .xsmall()
                                                .label(st)
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    if this.sp_type == st { return; }
                                                    this.sp_type = st.into();
                                                    this.sp_port_input.update(cx, |i, cx| i.set_value("", window, cx));
                                                    this.sp_pass_input.update(cx, |i, cx| i.set_value("", window, cx));
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_name_input).xsmall()))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_host_input).xsmall()))
                                    .child(div().w(px(80.0)).child(Input::new(&self.sp_port_input).xsmall())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_base_path_input).xsmall()))
                                    .when(self.sp_type == "NFS", |row| row
                                        .child(div().w(px(120.0)).child(Input::new(&self.sp_uid).xsmall()))
                                        .child(div().w(px(120.0)).child(Input::new(&self.sp_gid).xsmall()))
                                        .child(div().w(px(160.0)).child(Input::new(&self.sp_groups).xsmall())))
                                    .when(self.sp_type != "NFS", |row| row
                                        .child(div().w(px(140.0)).child(Input::new(&self.sp_user_input).xsmall()))
                                        .child(div().w(px(140.0)).child(Input::new(&self.sp_pass_input).xsmall()))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(self.sp_type == "SMB", |row| row
                                        .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_share).xsmall()))
                                        .child(div().w(px(140.0)).child(Input::new(&self.sp_domain).xsmall())))
                                    .when(self.sp_type == "NFS", |row| row
                                        .child(div().flex_1().min_w_0().overflow_hidden().child(Input::new(&self.sp_export).xsmall())))
                                    .child(
                                        Button::new("sp-add-btn")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("添加文件服务")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_storage_profile(window, cx);
                                            })),
                                    ),
                            )
                            .when(matches!(self.sp_type.as_str(), "SMB" | "NFS"), |form| {
                                let hint = if self.sp_type == "SMB" {
                                    "SMB 默认端口 445。填写共享名后，基础路径指共享内目录。共享名留空时仅访问本机挂载目录。"
                                } else {
                                    "NFSv3 默认端口 2049。填写导出路径后，基础路径指导出内目录。导出路径留空时仅访问本机挂载目录。"
                                };
                                form.child(div().text_size(px(FONT_SM)).text_color(ThemeTokens::color(tokens.text_secondary)).child(hint))
                            }),
                    )
                    .children(profiles.into_iter().map(|sp| {
                        let spid = sp.id;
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
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(pill_badge(sp.storage_type, tokens.primary, tokens.primary_soft))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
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
                                    .gap(px(4.0))
                                    .child(
                                        Button::new(("sp-test", spid as usize))
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Plug)
                                            .label("测试连接")
                                            .loading(self.busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.test_storage_profile(spid, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("sp-del", spid as usize))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Trash)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let _ = this.services.store.delete_storage_profile(spid);
                                                this.reload_all(window, cx);
                                            })),
                                    ),
                            )
                    })),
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
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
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
                                    .child("本地原生备份/恢复 CLI 工具探测"),
                            )
                            .child(
                                Button::new("bk-redetect")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .label("重新探测")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.detect_native_tools(window, cx);
                                    })),
                            ),
                    )
                    .children(tools.into_iter().map(|t| {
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
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(t.display_name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "路径: {} · 版本: {}",
                                                t.resolved_path.as_deref().unwrap_or("未找到"),
                                                t.version.as_deref().unwrap_or("-")
                                            )),
                                    ),
                            )
                            .child(pill_badge(
                                if t.available { "可用" } else { "未安装" },
                                if t.available { tokens.success } else { tokens.text_secondary },
                                tokens.surface,
                            ))
                    })),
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
            .gap(px(10.0))
            .child(div().flex_shrink_0().child(sub_bar))
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                let c = if ok { tokens.success } else { tokens.danger };
                d.child(
                    div()
                        .flex_shrink_0()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(ThemeTokens::radius_sm())
                        .bg(ThemeTokens::color_alpha(c, 0.12))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(c))
                        .child(msg),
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
}
