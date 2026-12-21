use crate::runtime::{request_confirmation, run_on_tokio, update_weak};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, DriverRuntimeOverview,
    DriverRuntimeStatus, DriverTier, Environment, PASSWORD_MASK, SshAuthMode, SshTunnelConfig,
    StatusKind, WorkspaceStatus,
};
use zql_engine::TestConnectionRequest;
use zql_ops::{
    AppServices, ConfigArchiveConflictStrategy, ConfigArchiveExportOptions,
    ConfigArchiveImportOptions,
};
use zql_store::{ConfigArchiveImportSummary, EncryptedConfigArchive};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, FONT_MD, FONT_SM, FONT_XS, PanelEmpty, ThemeTokens,
    db_type_badge, env_badge, inline_feedback_banner, matched_text, pill_badge, readonly_badge,
    status_dot,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Build a dialect-appropriate JDBC connection URL from structured host/port/database fields.
pub fn build_structured_jdbc_url(
    db_type: DbType,
    host: &str,
    port: &str,
    database: &str,
) -> String {
    let h = if host.trim().is_empty() { "localhost" } else { host.trim() };
    let db = database.trim();
    let p = port.trim();
    match db_type {
        DbType::Sqlite => {
            if db.is_empty() {
                "jdbc:sqlite:/tmp/demo.db".into()
            } else {
                format!("jdbc:sqlite:{db}")
            }
        }
        DbType::H2 => {
            let target = if db.is_empty() { "mem:testdb" } else { db };
            format!("jdbc:h2:{target}")
        }
        DbType::MySql => format!(
            "jdbc:mysql://{h}:{}/{}",
            if p.is_empty() { "3306" } else { p },
            if db.is_empty() { "demo" } else { db }
        ),
        DbType::MariaDb => format!(
            "jdbc:mariadb://{h}:{}/{}",
            if p.is_empty() { "3306" } else { p },
            if db.is_empty() { "demo" } else { db }
        ),
        DbType::PostgreSql => format!(
            "jdbc:postgresql://{h}:{}/{}",
            if p.is_empty() { "5432" } else { p },
            if db.is_empty() { "demo" } else { db }
        ),
        DbType::Oracle => format!(
            "jdbc:oracle:thin:@//{h}:{}/{}",
            if p.is_empty() { "1521" } else { p },
            if db.is_empty() { "ORCLPDB1" } else { db }
        ),
        DbType::Dameng => format!(
            "jdbc:dm://{h}:{}",
            if p.is_empty() { "5236" } else { p }
        ),
        DbType::OceanBaseMySql | DbType::OceanBaseOracle => format!(
            "jdbc:oceanbase://{h}:{}/{}",
            if p.is_empty() { "2881" } else { p },
            if db.is_empty() { "demo" } else { db }
        ),
        DbType::SqlServer => format!(
            "jdbc:sqlserver://{h}:{};databaseName={}",
            if p.is_empty() { "1433" } else { p },
            if db.is_empty() { "demo" } else { db }
        ),
        DbType::ClickHouse => format!(
            "jdbc:clickhouse://{h}:{}/{}",
            if p.is_empty() { "8123" } else { p },
            if db.is_empty() { "default" } else { db }
        ),
    }
}

/// Filter connections by search keyword, optional environment, and optional group/tag filter.
pub fn filter_connections<'a>(
    connections: &'a [ConnectionProfile],
    keyword: &str,
    env_filter: Option<Environment>,
    group_filter: &str,
) -> Vec<&'a ConnectionProfile> {
    let kw = keyword.trim().to_lowercase();
    let gf = group_filter.trim().to_lowercase();
    connections
        .iter()
        .filter(|c| {
            let env_ok = env_filter.map(|e| c.environment == e).unwrap_or(true);
            let kw_ok = kw.is_empty()
                || c.name.to_lowercase().contains(&kw)
                || c.jdbc_url.to_lowercase().contains(&kw)
                || c.tags.iter().any(|t| t.to_lowercase().contains(&kw))
                || c.group_name
                    .as_deref()
                    .is_some_and(|g| g.to_lowercase().contains(&kw));
            let group_ok = gf.is_empty()
                || c.group_name
                    .as_deref()
                    .is_some_and(|g| g.to_lowercase().contains(&gf))
                || c.tags.iter().any(|t| t.to_lowercase().contains(&gf));
            env_ok && kw_ok && group_ok
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnPanelTab {
    List,
    Form,
    Archive,
    Drivers,
}

/// Connections CRUD + SSH Tunnel editor + Encrypted Config Archive Export/Import + Tiered Driver Runtime panel.
pub struct ConnectionsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    sub_tab: ConnPanelTab,
    driver_overview: DriverRuntimeOverview,

    // List filters
    search_input: Entity<InputState>,
    group_filter_input: Entity<InputState>,
    env_filter: Option<Environment>,
    favorites_only: bool,

    // Add / Edit connection form
    editing_id: Option<i64>,
    db_type: DbType,
    driver_mode: DriverMode,
    environment: Environment,
    readonly: bool,
    name_input: Entity<InputState>,
    host_input: Entity<InputState>,
    port_input: Entity<InputState>,
    db_name_input: Entity<InputState>,
    jdbc_url_input: Entity<InputState>,
    username_input: Entity<InputState>,
    password_input: Entity<InputState>,
    group_input: Entity<InputState>,
    tags_input: Entity<InputState>,
    default_schema_input: Entity<InputState>,
    init_sql_editor: Entity<EditorState>,
    desc_input: Entity<InputState>,

    // SSH Tunnel fields
    ssh_enabled: bool,
    ssh_auth_mode: SshAuthMode,
    ssh_skip_host_key: bool,
    ssh_host_input: Entity<InputState>,
    ssh_port_input: Entity<InputState>,
    ssh_user_input: Entity<InputState>,
    ssh_pass_input: Entity<InputState>,
    ssh_key_editor: Entity<EditorState>,
    ssh_passphrase_input: Entity<InputState>,
    ssh_fingerprint_input: Entity<InputState>,

    // Archive Export / Import fields
    archive_selected_ids: HashSet<i64>,
    archive_passphrase_input: Entity<InputState>,
    archive_path_input: Entity<InputState>,
    archive_include_mcp: bool,
    archive_conflict_strategy: ConfigArchiveConflictStrategy,

    // Feedback
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl ConnectionsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索连接名称 / URL / 标签...")
                .clean_on_escape()
        });
        let group_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("按分组或标签筛选...")
                .clean_on_escape()
        });
        let sub1 = cx.subscribe_in(&search_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub2 = cx.subscribe_in(&group_filter_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());

        let default_archive_path = std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Downloads").join("zql-connections.zql.json"))
            .unwrap_or_else(|_| PathBuf::from("/tmp/zql-connections.zql.json"));

        let driver_overview = services.engine.driver_overview();

        Self {
            services,
            app_state,
            sub_tab: ConnPanelTab::List,
            driver_overview,
            search_input,
            group_filter_input,
            env_filter: None,
            favorites_only: false,
            editing_id: None,
            db_type: DbType::PostgreSql,
            driver_mode: DriverMode::Auto,
            environment: Environment::Dev,
            readonly: false,
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 prod-orders-pg")),
            host_input: cx.new(|cx| InputState::new(window, cx).placeholder("主机地址").default_value("localhost")),
            port_input: cx.new(|cx| InputState::new(window, cx).placeholder("端口").default_value("5432")),
            db_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("数据库/路径").default_value("demo")),
            jdbc_url_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("JDBC URL...")
                    .default_value(DbType::PostgreSql.default_url())
            }),
            username_input: cx.new(|cx| InputState::new(window, cx).placeholder("用户名")),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("密码（编辑时留空或保留 ****** 不修改）")
                    .masked(true)
            }),
            group_input: cx.new(|cx| InputState::new(window, cx).placeholder("分组名称（可选）")),
            tags_input: cx.new(|cx| InputState::new(window, cx).placeholder("标签（英文逗号分隔）")),
            default_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("默认 Schema（可选）")),
            init_sql_editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(false)
                    .soft_wrap(true)
                    .default_value("")
            }),
            desc_input: cx.new(|cx| InputState::new(window, cx).placeholder("连接备注说明")),
            ssh_enabled: false,
            ssh_auth_mode: SshAuthMode::Password,
            ssh_skip_host_key: false,
            ssh_host_input: cx.new(|cx| InputState::new(window, cx).placeholder("SSH 跳板机主机")),
            ssh_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("22").default_value("22")),
            ssh_user_input: cx.new(|cx| InputState::new(window, cx).placeholder("SSH 用户名")),
            ssh_pass_input: cx.new(|cx| InputState::new(window, cx).placeholder("SSH 密码").masked(true)),
            ssh_key_editor: cx.new(|cx| EditorState::new(window, cx).soft_wrap(true).default_value("")),
            ssh_passphrase_input: cx.new(|cx| InputState::new(window, cx).placeholder("私钥口令（可选）").masked(true)),
            ssh_fingerprint_input: cx.new(|cx| InputState::new(window, cx).placeholder("主机 SHA256 指纹（可选）")),
            archive_selected_ids: HashSet::new(),
            archive_passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档加密口令（至少 12 位字符）")
                    .masked(true)
            }),
            archive_path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档文件路径 (.json)")
                    .default_value(default_archive_path.display().to_string())
            }),
            archive_include_mcp: false,
            archive_conflict_strategy: ConfigArchiveConflictStrategy::Skip,
            busy: false,
            status_msg: None,
            _subs: vec![sub1, sub2, sub_app_state],
        }
    }

    fn refresh_connections_in_state(&self, cx: &mut Context<Self>) {
        if let Ok(list) = self.services.engine.list_connections() {
            self.app_state.update(cx, |s, cx| s.set_connections(list, cx));
        }
    }

    fn refresh_driver_overview(&mut self, cx: &mut Context<Self>) {
        self.driver_overview = self.services.engine.driver_overview();
        cx.notify();
    }

    fn start_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.db_type = DbType::PostgreSql;
        self.driver_mode = DriverMode::Auto;
        self.environment = Environment::Dev;
        self.readonly = false;
        self.driver_overview = self.services.engine.driver_overview();
        self.ssh_enabled = false;
        self.ssh_auth_mode = SshAuthMode::Password;
        self.ssh_skip_host_key = false;
        self.status_msg = None;

        self.name_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.host_input.update(cx, |i, cx| i.set_value("localhost", window, cx));
        self.port_input.update(cx, |i, cx| i.set_value("5432", window, cx));
        self.db_name_input.update(cx, |i, cx| i.set_value("demo", window, cx));
        self.jdbc_url_input
            .update(cx, |i, cx| i.set_value(DbType::PostgreSql.default_url(), window, cx));
        self.username_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.password_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.group_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.default_schema_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.init_sql_editor.update(cx, |e, cx| e.set_value("", window, cx));
        self.desc_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_host_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_port_input.update(cx, |i, cx| i.set_value("22", window, cx));
        self.ssh_user_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_pass_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_key_editor.update(cx, |e, cx| e.set_value("", window, cx));
        self.ssh_passphrase_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_fingerprint_input.update(cx, |i, cx| i.set_value("", window, cx));

        self.sub_tab = ConnPanelTab::Form;
        cx.notify();
    }

    fn load_into_form(
        &mut self,
        conn: &ConnectionProfile,
        as_clone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_id = if as_clone { None } else { Some(conn.id) };
        self.db_type = conn.db_type;
        self.driver_mode = conn.driver_mode;
        self.environment = conn.environment;
        self.readonly = conn.readonly;
        self.driver_overview = self.services.engine.driver_overview();
        self.ssh_enabled = conn.ssh.enabled;
        self.ssh_auth_mode = conn.ssh.auth_mode;
        self.ssh_skip_host_key = conn.ssh.skip_host_key_check;
        self.status_msg = None;

        let name = if as_clone {
            format!("{} (副本)", conn.name)
        } else {
            conn.name.clone()
        };
        self.name_input.update(cx, |i, cx| i.set_value(name, window, cx));
        self.jdbc_url_input
            .update(cx, |i, cx| i.set_value(conn.jdbc_url.clone(), window, cx));
        self.username_input
            .update(cx, |i, cx| i.set_value(conn.username.clone(), window, cx));
        // Show PASSWORD_MASK on edit so untouched secrets are preserved
        let pass_placeholder = if as_clone { "" } else { PASSWORD_MASK };
        self.password_input
            .update(cx, |i, cx| i.set_value(pass_placeholder, window, cx));
        self.group_input.update(cx, |i, cx| {
            i.set_value(conn.group_name.clone().unwrap_or_default(), window, cx);
        });
        self.tags_input
            .update(cx, |i, cx| i.set_value(conn.tags.join(", "), window, cx));
        self.default_schema_input.update(cx, |i, cx| {
            i.set_value(conn.default_schema.clone().unwrap_or_default(), window, cx);
        });
        self.init_sql_editor.update(cx, |e, cx| {
            e.set_value(conn.init_sql.clone().unwrap_or_default(), window, cx);
        });
        self.desc_input.update(cx, |i, cx| {
            i.set_value(conn.description.clone().unwrap_or_default(), window, cx);
        });
        self.ssh_host_input
            .update(cx, |i, cx| i.set_value(conn.ssh.host.clone(), window, cx));
        self.ssh_port_input
            .update(cx, |i, cx| i.set_value(conn.ssh.port.to_string(), window, cx));
        self.ssh_user_input
            .update(cx, |i, cx| i.set_value(conn.ssh.username.clone(), window, cx));
        self.ssh_pass_input.update(cx, |i, cx| {
            i.set_value(
                if !as_clone && conn.ssh.has_password {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.ssh_key_editor.update(cx, |e, cx| {
            e.set_value(
                if !as_clone && conn.ssh.has_private_key {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.ssh_passphrase_input.update(cx, |i, cx| {
            i.set_value(
                if !as_clone && conn.ssh.has_passphrase {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.ssh_fingerprint_input.update(cx, |i, cx| {
            i.set_value(conn.ssh.server_fingerprint.clone().unwrap_or_default(), window, cx);
        });

        self.sub_tab = ConnPanelTab::Form;
        cx.notify();
    }

    fn apply_url_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host_input.read(cx).value().to_string();
        let port = self.port_input.read(cx).value().to_string();
        let db = self.db_name_input.read(cx).value().to_string();
        let url = build_structured_jdbc_url(self.db_type, &host, &port, &db);
        self.jdbc_url_input
            .update(cx, |i, cx| i.set_value(url, window, cx));
        cx.notify();
    }

    fn build_connection_request(&self, cx: &Context<Self>) -> Result<ConnectionRequest, String> {
        let name = self.name_input.read(cx).value().trim().to_string();
        let jdbc_url = self.jdbc_url_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err("连接名称不能为空。".into());
        }
        if jdbc_url.is_empty() {
            return Err("连接 URL 不能为空。".into());
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let raw_pass = self.password_input.read(cx).value().to_string();
        let password = if raw_pass.is_empty() || raw_pass == PASSWORD_MASK {
            if self.editing_id.is_some() {
                Some(PASSWORD_MASK.to_string())
            } else {
                None
            }
        } else {
            Some(raw_pass)
        };
        let init_sql_raw = self.init_sql_editor.read(cx).value().trim().to_string();
        let init_sql = if init_sql_raw.is_empty() {
            None
        } else {
            Some(init_sql_raw)
        };

        let ssh = if self.ssh_enabled {
            let ssh_pass = self.ssh_pass_input.read(cx).value().to_string();
            let ssh_key = self.ssh_key_editor.read(cx).value().to_string();
            let ssh_pp = self.ssh_passphrase_input.read(cx).value().to_string();
            Some(SshTunnelConfig {
                enabled: true,
                host: self.ssh_host_input.read(cx).value().trim().to_string(),
                port: self
                    .ssh_port_input
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .unwrap_or(22),
                username: self.ssh_user_input.read(cx).value().trim().to_string(),
                auth_mode: self.ssh_auth_mode,
                password: if ssh_pass.is_empty() { None } else { Some(ssh_pass) },
                private_key: if ssh_key.is_empty() { None } else { Some(ssh_key) },
                passphrase: if ssh_pp.is_empty() { None } else { Some(ssh_pp) },
                server_fingerprint: opt(&self.ssh_fingerprint_input),
                skip_host_key_check: self.ssh_skip_host_key,
            })
        } else {
            Some(SshTunnelConfig::default())
        };

        Ok(ConnectionRequest {
            name,
            db_type: self.db_type,
            jdbc_url,
            username: self.username_input.read(cx).value().trim().to_string(),
            password,
            environment: self.environment,
            readonly: self.readonly,
            driver_mode: self.driver_mode,
            group_name: opt(&self.group_input),
            tags: opt(&self.tags_input),
            default_schema: opt(&self.default_schema_input),
            init_sql,
            description: opt(&self.desc_input),
            ssh,
        })
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let req = match self.build_connection_request(cx) {
            Ok(r) => r,
            Err(e) => {
                self.status_msg = Some((false, e));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let editing_id = self.editing_id;
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                if let Some(id) = editing_id {
                    services.engine.update_connection(id, &req, "desktop").await
                } else {
                    services.engine.create_connection(&req, "desktop")
                }
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(profile) => {
                        this.refresh_connections_in_state(cx);
                        this.status_msg = Some((true, format!("已保存连接「{}」", profile.name)));
                        this.sub_tab = ConnPanelTab::List;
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

    fn test_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = match self.build_connection_request(cx) {
            Ok(r) => r,
            Err(e) => {
                self.status_msg = Some((false, e));
                cx.notify();
                return;
            }
        };
        let editing_id = self.editing_id;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let resp = run_on_tokio(async move {
                // Resolve untouched PASSWORD_MASK secrets from store when testing an edited connection
                if let Some(id) = editing_id
                    && let Ok(secrets) = services.store.get_connection_secrets(id)
                {
                    if req.password.as_deref() == Some(PASSWORD_MASK) {
                        req.password = secrets.password;
                    }
                    if let Some(ref mut ssh) = req.ssh {
                        if ssh.password.as_deref() == Some(PASSWORD_MASK) {
                            ssh.password = secrets.ssh_password;
                        }
                        if ssh.private_key.as_deref() == Some(PASSWORD_MASK) {
                            ssh.private_key = secrets.ssh_private_key;
                        }
                        if ssh.passphrase.as_deref() == Some(PASSWORD_MASK) {
                            ssh.passphrase = secrets.ssh_passphrase;
                        }
                    }
                }
                services
                    .engine
                    .test_draft_connection(&TestConnectionRequest {
                        db_type: req.db_type,
                        jdbc_url: req.jdbc_url,
                        username: req.username,
                        password: req.password,
                        driver_mode: req.driver_mode,
                        ssh: req.ssh,
                    })
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                this.status_msg = Some((
                    resp.ok,
                    format!("{} ({} ms)", resp.message, resp.elapsed_ms),
                ));
                cx.notify();
            });
        })
        .detach();
    }

    fn test_saved(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.engine.test_saved_connection(id).await }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.status_msg = Some((
                            resp.ok,
                            format!("{} ({} ms)", resp.message, resp.elapsed_ms),
                        ));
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

    fn delete_connection(
        &mut self,
        id: i64,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::DangerAction {
                    title: format!("删除连接 — {name}"),
                    description: format!("删除连接「{name}」将同时关闭其连接池。请输入连接名称确认："),
                    confirm_text: name.clone(),
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = run_on_tokio(async move {
                services.engine.delete_connection(id, true, "desktop").await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| match res {
                Ok(_) => {
                    this.refresh_connections_in_state(cx);
                    this.status_msg = Some((true, format!("已删除连接「{name}」")));
                    cx.notify();
                }
                Err(err) => {
                    this.status_msg = Some((false, err.message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn export_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pass = self.archive_passphrase_input.read(cx).value().to_string();
        if pass.len() < 12 {
            self.status_msg = Some((false, "归档加密口令长度至少需要 12 位字符。".into()));
            cx.notify();
            return;
        }
        let path = self.archive_path_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.status_msg = Some((false, "请填写归档文件保存路径。".into()));
            cx.notify();
            return;
        }
        let ids: Option<Vec<i64>> = if self.archive_selected_ids.is_empty() {
            None
        } else {
            Some(self.archive_selected_ids.iter().copied().collect())
        };
        let include_mcp = self.archive_include_mcp;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let opts = ConfigArchiveExportOptions {
                    connection_ids: ids,
                    include_mcp,
                    actor: Some("desktop".into()),
                };
                let archive = services.export_config_archive_with_options(&pass, &opts)?;
                let json = serde_json::to_vec_pretty(&archive)
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                if let Some(parent) = PathBuf::from(&path).parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                tokio::fs::write(&path, json)
                    .await
                    .map_err(|e| zql_core::ZqlError::internal(format!("写入归档失败：{e}")))?;
                Ok::<_, zql_core::ZqlError>((path, include_mcp))
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok((p, with_mcp)) => {
                        let suffix = if with_mcp { "（含 MCP 设置与 Agent 配置）" } else { "" };
                        this.status_msg = Some((
                            true,
                            format!("已导出加密配置归档（PBKDF2+AES-256-GCM）{suffix}至 {p}"),
                        ));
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

    fn import_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pass = self.archive_passphrase_input.read(cx).value().to_string();
        let path = self.archive_path_input.read(cx).value().trim().to_string();
        if pass.len() < 12 || path.is_empty() {
            self.status_msg = Some((false, "请填写有效归档路径及至少 12 位解密口令。".into()));
            cx.notify();
            return;
        }
        let conflict_strategy = self.archive_conflict_strategy;
        let include_mcp = self.archive_include_mcp;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let bytes = tokio::fs::read(&path)
                    .await
                    .map_err(|e| zql_core::ZqlError::bad_request(format!("读取归档失败：{e}")))?;
                let archive: EncryptedConfigArchive = serde_json::from_slice(&bytes)
                    .map_err(|e| zql_core::ZqlError::bad_request(format!("归档格式无效：{e}")))?;
                let opts = ConfigArchiveImportOptions {
                    conflict_strategy,
                    include_mcp,
                    actor: Some("desktop".into()),
                };
                services.import_config_archive_with_options(&archive, &pass, &opts)
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(summary) => {
                        this.refresh_connections_in_state(cx);
                        let msg = format_archive_import_summary(&summary);
                        this.status_msg = Some((true, msg.clone()));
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
                        this.status_msg = Some((false, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_list(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (connections, active_id, favs) = {
            let st = self.app_state.read(cx);
            (
                st.connections.clone(),
                st.active_connection_id,
                st.favorite_connection_ids.clone(),
            )
        };
        let kw = self.search_input.read(cx).value().to_string();
        let gf = self.group_filter_input.read(cx).value().to_string();
        let filtered: Vec<ConnectionProfile> =
            filter_connections(&connections, &kw, self.env_filter, &gf)
                .into_iter()
                .filter(|c| !self.favorites_only || favs.contains(&c.id))
                .cloned()
                .collect();
        let entity = cx.entity().clone();
        let env_label = match self.env_filter {
            None => "全部环境",
            Some(Environment::Dev) => "开发环境",
            Some(Environment::Test) => "测试环境",
            Some(Environment::Prod) => "生产环境",
        };

        let cards = filtered.into_iter().map(|conn| {
            let cid = conn.id;
            let is_active = active_id == Some(cid);
            let is_fav = favs.contains(&cid);
            let c_edit = conn.clone();
            let c_clone = conn.clone();
            let c_del_name = conn.name.clone();

            div()
                .relative()
                .p(px(12.0))
                .pl(if is_active { px(15.0) } else { px(12.0) })
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(if is_active {
                    tokens.primary_soft
                } else {
                    tokens.surface
                }))
                .border_1()
                .border_color(ThemeTokens::color(if is_active {
                    tokens.primary
                } else {
                    tokens.border_subtle
                }))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                // 3px primary left accent indicator on active/selected connection card
                .when(is_active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(8.0))
                            .bottom(px(8.0))
                            .w(px(3.0))
                            .rounded_r(px(2.0))
                            .bg(ThemeTokens::color(tokens.primary)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_wrap()
                                .child(
                                    Button::new(("conn-fav", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Star)
                                        .when(is_fav, |b| b.warning())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.app_state.update(cx, |s, cx| {
                                                s.toggle_favorite_connection(cid, cx);
                                            });
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(conn.name.clone()),
                                )
                                .child(db_type_badge(conn.db_type, tokens))
                                .when(conn.driver_mode != DriverMode::Auto, |d| {
                                    d.child(pill_badge(
                                        conn.driver_mode.label(),
                                        tokens.primary,
                                        tokens.surface_subtle,
                                    ))
                                })
                                .when(
                                    conn.driver_mode == DriverMode::Auto
                                        && conn.db_type.default_driver_tier() != DriverTier::Native,
                                    |d| {
                                        d.child(pill_badge(
                                            conn.db_type.default_driver_tier().short_badge(),
                                            tokens.text_secondary,
                                            tokens.surface_subtle,
                                        ))
                                    },
                                )
                                .child(env_badge(conn.environment, tokens))
                                .when(conn.readonly, |d| d.child(readonly_badge(tokens)))
                                .when(conn.ssh.enabled, |d| {
                                    d.child(pill_badge("SSH 隧道", tokens.primary, tokens.surface))
                                })
                                .when_some(conn.group_name.clone(), |d, g| {
                                    d.child(pill_badge(g, tokens.text_secondary, tokens.surface))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .truncate()
                                .child(format_connection_subtitle(&conn.jdbc_url, &conn.username)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new(("conn-use", cid as usize))
                                .ghost()
                                .xsmall()
                                .label(if is_active { "当前连接" } else { "切换" })
                                .disabled(is_active)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app_state
                                        .update(cx, |s, cx| s.select_connection(cid, cx));
                                })),
                        )
                        .child(
                            Button::new(("conn-test", cid as usize))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Plug)
                                .label("测试")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.test_saved(cid, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("conn-edit", cid as usize))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Pencil)
                                .label("编辑")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_into_form(&c_edit, false, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("conn-clone", cid as usize))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Copy)
                                .tooltip("克隆连接")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_into_form(&c_clone, true, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("conn-del", cid as usize))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Trash)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_connection(cid, c_del_name.clone(), window, cx);
                                })),
                        ),
                )
        });

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Single-row 5-column filter bar matching original ConnectionList.tsx
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search_input).xsmall().cleanable(true)),
                    )
                    .child(
                        div().w(px(112.0)).flex_shrink_0().child(
                            Button::new("conn-env-filter")
                                .outline()
                                .xsmall()
                                .w_full()
                                .label(env_label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    for (ef, lbl) in [
                                        (None, "全部环境"),
                                        (Some(Environment::Dev), "开发环境"),
                                        (Some(Environment::Test), "测试环境"),
                                        (Some(Environment::Prod), "生产环境"),
                                    ] {
                                        let e = entity.clone();
                                        menu = menu.item(PopupMenuItem::new(lbl).on_click(
                                            move |_, _, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.env_filter = ef;
                                                    cx.notify();
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        ),
                    )
                    .child(
                        div()
                            .w(px(136.0))
                            .flex_shrink_0()
                            .child(Input::new(&self.group_filter_input).xsmall().cleanable(true)),
                    )
                    .child(
                        Button::new("conn-fav-only")
                            .xsmall()
                            .icon(IconName::Star)
                            .label("收藏")
                            .when(self.favorites_only, |b| b.secondary())
                            .when(!self.favorites_only, |b| b.outline())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.favorites_only = !this.favorites_only;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("conn-refresh-list")
                            .outline()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip("刷新连接列表")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_connections_in_state(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(if connections.is_empty() {
                PanelEmpty::render(
                    IconName::Database,
                    "尚未配置数据库连接",
                    Some("点击右上角「新建连接」添加你的第一个数据库连接。".into()),
                    tokens,
                )
                .into_any_element()
            } else {
                div()
                    .id("conn-list-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().gap(px(8.0)).children(cards))
                    .into_any_element()
            })
    }

    fn render_form(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(label),
                )
                .child(Input::new(input).small())
        };

        div()
            .id("conn-form-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .pb(px(16.0))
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
                                    .child(if self.editing_id.is_some() {
                                        "编辑数据库连接"
                                    } else {
                                        "新建数据库连接"
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("cf-test-draft")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Plug)
                                            .label("测试连接")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.test_draft(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("cf-save")
                                            .primary()
                                            .small()
                                            .icon(IconName::Save)
                                            .label("保存连接")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_form(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    // 11 DB types selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("数据库类型（支持全部 11 种方言）："),
                            )
                            .child(div().flex().flex_wrap().gap(px(4.0)).children(
                                DbType::ALL.iter().enumerate().map(|(i, &dt)| {
                                    let active = self.db_type == dt;
                                    Button::new(("cf-dbtype", i))
                                        .xsmall()
                                        .label(dt.label())
                                        .when(active, |b| b.secondary())
                                        .when(!active, |b| b.ghost())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.db_type = dt;
                                            this.jdbc_url_input.update(cx, |inp, cx| {
                                                inp.set_value(dt.default_url(), window, cx);
                                            });
                                            cx.notify();
                                        }))
                                }),
                            )),
                    )
                    // Tiered driver mode selector + live readiness banner
                    .child({
                        let entry = self
                            .driver_overview
                            .entries
                            .iter()
                            .find(|e| e.db_type == self.db_type);
                        let (status_color, status_text, hint_text) = match entry {
                            Some(e) => {
                                let c = match e.status {
                                    DriverRuntimeStatus::Ready => tokens.success,
                                    DriverRuntimeStatus::MissingDriverJar
                                    | DriverRuntimeStatus::MissingAgent => tokens.warning,
                                    DriverRuntimeStatus::MissingRuntime => tokens.danger,
                                };
                                (
                                    c,
                                    format!(
                                        "{} · {} — {}",
                                        e.tier.short_badge(),
                                        e.status.label(),
                                        e.summary
                                    ),
                                    e.action_hint.clone(),
                                )
                            }
                            None => (
                                tokens.text_secondary,
                                self.db_type.default_driver_tier().label().to_string(),
                                None,
                            ),
                        };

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
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("驱动执行模式（按数据库成熟度分级路由）："),
                                    )
                                    .child(
                                        Button::new("cf-open-driver-runtime")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Layers)
                                            .label("驱动运行时状态")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.refresh_driver_overview(cx);
                                                this.sub_tab = ConnPanelTab::Drivers;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(div().flex().flex_wrap().gap(px(4.0)).children(
                                DriverMode::ALL.iter().enumerate().map(|(i, &mode)| {
                                    let active = self.driver_mode == mode;
                                    Button::new(("cf-drv-mode", i))
                                        .xsmall()
                                        .label(mode.label())
                                        .when(active, |b| b.secondary())
                                        .when(!active, |b| b.ghost())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.driver_mode = mode;
                                            cx.notify();
                                        }))
                                }),
                            ))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(status_color))
                                    .child(status_text),
                            )
                            .when_some(hint_text, |d, hint| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(hint),
                                )
                            })
                    })
                    .child(field("连接名称 *", &self.name_input))
                    // Structured host/port/db builder -> raw URL
                    .child(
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
                                    .gap(px(8.0))
                                    .child(div().flex_1().child(field("主机 Host", &self.host_input)))
                                    .child(div().w(px(100.0)).child(field("端口 Port", &self.port_input)))
                                    .child(div().flex_1().child(field("数据库 / 文件路径", &self.db_name_input)))
                                    .child(
                                        Button::new("cf-build-url")
                                            .secondary()
                                            .small()
                                            .label("生成 URL")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply_url_builder(window, cx);
                                            })),
                                    ),
                            )
                            .child(field("原始连接 URL (JDBC URI) *", &self.jdbc_url_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(field("用户名", &self.username_input)))
                            .child(div().flex_1().child(field("密码", &self.password_input))),
                    )
                    // Environment & Readonly
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div().flex().items_center().gap(px(4.0)).children(
                                    [
                                        (Environment::Dev, "开发 (dev)"),
                                        (Environment::Test, "测试 (test)"),
                                        (Environment::Prod, "生产 (prod)"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, (env, lbl))| {
                                        let active = self.environment == env;
                                        Button::new(("cf-env", i))
                                            .xsmall()
                                            .label(lbl)
                                            .when(active && env == Environment::Prod, |b| b.danger())
                                            .when(active && env != Environment::Prod, |b| b.secondary())
                                            .when(!active, |b| b.ghost())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.environment = env;
                                                cx.notify();
                                            }))
                                    }),
                                ),
                            )
                            .child(
                                Button::new("cf-ro-toggle")
                                    .xsmall()
                                    .icon(if self.readonly { IconName::Lock } else { IconName::Square })
                                    .label(if self.readonly { "只读连接（已启用）" } else { "允许写入" })
                                    .when(self.readonly, |b| b.warning())
                                    .when(!self.readonly, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.readonly = !this.readonly;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(field("分组", &self.group_input)))
                            .child(div().flex_1().child(field("标签", &self.tags_input)))
                            .child(div().flex_1().child(field("默认 Schema", &self.default_schema_input))),
                    )
                    .child(field("备注描述", &self.desc_input))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("初始化 SQL (initSql — 新建物理连接时自动执行)"),
                            )
                            .child(div().h(px(72.0)).child(Editor::new(&self.init_sql_editor).h_full().bordered(true))),
                    )
                    // SSH Tunnel section
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("SSH 隧道配置"),
                                    )
                                    .child(
                                        Button::new("cf-ssh-toggle")
                                            .xsmall()
                                            .label(if self.ssh_enabled { "已启用 SSH 隧道" } else { "启用 SSH 隧道" })
                                            .when(self.ssh_enabled, |b| b.secondary())
                                            .when(!self.ssh_enabled, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.ssh_enabled = !this.ssh_enabled;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(self.ssh_enabled, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(div().flex_1().child(field("SSH 主机", &self.ssh_host_input)))
                                        .child(div().w(px(90.0)).child(field("SSH 端口", &self.ssh_port_input)))
                                        .child(div().flex_1().child(field("SSH 用户名", &self.ssh_user_input))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            Button::new("cf-ssh-auth-pwd")
                                                .xsmall()
                                                .label("密码认证")
                                                .when(self.ssh_auth_mode == SshAuthMode::Password, |b| b.secondary())
                                                .when(self.ssh_auth_mode != SshAuthMode::Password, |b| b.ghost())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.ssh_auth_mode = SshAuthMode::Password;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("cf-ssh-auth-key")
                                                .xsmall()
                                                .label("私钥认证")
                                                .when(self.ssh_auth_mode == SshAuthMode::PrivateKey, |b| b.secondary())
                                                .when(self.ssh_auth_mode != SshAuthMode::PrivateKey, |b| b.ghost())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.ssh_auth_mode = SshAuthMode::PrivateKey;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("cf-ssh-skip-host")
                                                .xsmall()
                                                .label("跳过主机指纹校验")
                                                .when(self.ssh_skip_host_key, |b| b.warning())
                                                .when(!self.ssh_skip_host_key, |b| b.ghost())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.ssh_skip_host_key = !this.ssh_skip_host_key;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .when(self.ssh_auth_mode == SshAuthMode::Password, |d2| {
                                    d2.child(field("SSH 密码", &self.ssh_pass_input))
                                })
                                .when(self.ssh_auth_mode == SshAuthMode::PrivateKey, |d2| {
                                    d2.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_XS))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                    .child("PEM / OpenSSH 私钥内容"),
                                            )
                                            .child(div().h(px(76.0)).child(Editor::new(&self.ssh_key_editor).h_full().bordered(true))),
                                    )
                                    .child(field("私钥口令 (Passphrase)", &self.ssh_passphrase_input))
                                })
                                .child(field("预期服务器指纹 (SHA256)", &self.ssh_fingerprint_input))
                            }),
                    ),
            )
    }

    fn render_archive(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        div()
            .id("conn-archive-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child("使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密导出/导入连接配置（含数据库密码与 SSH 凭证）。口令至少 12 位字符。"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("选择要导出的连接（留空则导出全部）："),
                            )
                            .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                connections.into_iter().map(|c| {
                                    let cid = c.id;
                                    let sel = self.archive_selected_ids.contains(&cid);
                                    Button::new(("arch-sel", cid as usize))
                                        .xsmall()
                                        .label(c.name)
                                        .when(sel, |b| b.secondary())
                                        .when(!sel, |b| b.ghost())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.archive_selected_ids.remove(&cid) {
                                                this.archive_selected_ids.insert(cid);
                                            }
                                            cx.notify();
                                        }))
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("加密 / 解密口令（至少 12 位）"),
                            )
                            .child(Input::new(&self.archive_passphrase_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("归档文件路径 (.json)"),
                            )
                            .child(Input::new(&self.archive_path_input).small()),
                    )
                    .child(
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
                                        Button::new("arch-include-mcp")
                                            .ghost()
                                            .xsmall()
                                            .icon(if self.archive_include_mcp {
                                                IconName::CircleCheck
                                            } else {
                                                IconName::Square
                                            })
                                            .label("包含 MCP 设置与 Agent 配置 (include_mcp)")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.archive_include_mcp =
                                                    !this.archive_include_mcp;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("导入同名连接冲突策略："),
                                    )
                                    .children(
                                        [
                                            (ConfigArchiveConflictStrategy::Skip, "跳过 Skip"),
                                            (ConfigArchiveConflictStrategy::Rename, "重命名 Rename"),
                                            (
                                                ConfigArchiveConflictStrategy::Overwrite,
                                                "覆盖 Overwrite",
                                            ),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, (strategy, lbl))| {
                                            let active = self.archive_conflict_strategy == strategy;
                                            Button::new(("arch-conflict", i))
                                                .xsmall()
                                                .label(lbl)
                                                .when(
                                                    active
                                                        && strategy
                                                            == ConfigArchiveConflictStrategy::Overwrite,
                                                    |b| b.warning(),
                                                )
                                                .when(
                                                    active
                                                        && strategy
                                                            != ConfigArchiveConflictStrategy::Overwrite,
                                                    |b| b.secondary(),
                                                )
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.archive_conflict_strategy = strategy;
                                                    cx.notify();
                                                }))
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                Button::new("arch-export-btn")
                                    .primary()
                                    .small()
                                    .icon(IconName::Download)
                                    .label("导出加密归档")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_archive(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("arch-import-btn")
                                    .secondary()
                                    .small()
                                    .icon(IconName::Upload)
                                    .label("导入加密归档")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_archive(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_drivers(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ov = &self.driver_overview;
        let jdbc_dir_copy = ov.jdbc_drivers_dir.clone();
        let agents_dir_copy = ov.agents_dir.clone();

        let java_label = match (&ov.java_bin, &ov.java_version) {
            (Some(_), Some(ver)) => format!("已就绪（{ver}）"),
            (Some(bin), None) => format!("已检测到（{bin}）"),
            (None, _) => "未检测到 Java 17+ 运行时".to_string(),
        };
        let agent_label = match &ov.jdbc_agent_jar {
            Some(jar) => format!("已就绪（{jar}）"),
            None => "未找到 zql-jdbc-agent.jar（可通过 ./agents/jdbc-agent/build.sh 构建）".to_string(),
        };

        let entry_cards = ov.entries.iter().map(|entry| {
            let status_color = match entry.status {
                DriverRuntimeStatus::Ready => tokens.success,
                DriverRuntimeStatus::MissingDriverJar | DriverRuntimeStatus::MissingAgent => {
                    tokens.warning
                }
                DriverRuntimeStatus::MissingRuntime => tokens.danger,
            };
            let tier_color = match entry.tier {
                DriverTier::Native => tokens.primary,
                DriverTier::SidecarNative => tokens.warning,
                DriverTier::JdbcAgent => tokens.text_secondary,
            };

            div()
                .p(px(10.0))
                .rounded(ThemeTokens::radius_md())
                .bg(ThemeTokens::color(tokens.surface))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(entry.label.clone()),
                                )
                                .child(pill_badge(
                                    entry.tier.short_badge(),
                                    tier_color,
                                    tokens.surface_subtle,
                                )),
                        )
                        .child(pill_badge(
                            entry.status.label(),
                            status_color,
                            tokens.surface_subtle,
                        )),
                )
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(entry.summary.clone()),
                )
                .when_some(entry.action_hint.clone(), |d, hint| {
                    d.child(
                        div()
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(status_color))
                            .child(hint),
                    )
                })
        });

        div()
            .id("conn-drivers-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .pb(px(16.0))
                    // Runtime environment summary card
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface))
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
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("外置驱动代理运行时（主程序保持纯 Rust 零外部编译依赖）"),
                                    )
                                    .child(pill_badge(
                                        if ov.jdbc_agent_ready {
                                            "JDBC 代理可用"
                                        } else {
                                            "JDBC 代理未就绪"
                                        },
                                        if ov.jdbc_agent_ready {
                                            tokens.success
                                        } else {
                                            tokens.warning
                                        },
                                        tokens.surface_subtle,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!("Java 运行时：{java_label}")),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .truncate()
                                    .child(format!("通用 JDBC 代理包：{agent_label}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .truncate()
                                            .child(format!(
                                                "厂商 JDBC JAR 目录：{}（已扫描 {} 个 JAR）",
                                                ov.jdbc_drivers_dir,
                                                ov.installed_jdbc_jars.len()
                                            )),
                                    )
                                    .child(
                                        Button::new("drv-copy-jdbc-dir")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Copy)
                                            .label("复制路径")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    jdbc_dir_copy.clone(),
                                                ));
                                                this.status_msg =
                                                    Some((true, "已复制 JDBC 驱动目录路径".into()));
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .truncate()
                                            .child(format!(
                                                "独立原生 Agent 目录：{}（已发现 {} 个）",
                                                ov.agents_dir,
                                                ov.installed_external_agents.len()
                                            )),
                                    )
                                    .child(
                                        Button::new("drv-copy-agents-dir")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Copy)
                                            .label("复制路径")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    agents_dir_copy.clone(),
                                                ));
                                                this.status_msg = Some((
                                                    true,
                                                    "已复制独立原生 Agent 目录路径".into(),
                                                ));
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(div().flex().flex_col().gap(px(6.0)).children(entry_cards)),
            )
    }
    fn render_master_detail(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (all_conns, active_conn_id, fav_ids) = {
            let s = self.app_state.read(cx);
            (
                s.connections.clone(),
                s.active_connection_id,
                s.favorite_connection_ids.clone(),
            )
        };
        let kw = self.search_input.read(cx).value().to_string();
        let gf = self.group_filter_input.read(cx).value().to_string();
        let mut filtered: Vec<ConnectionProfile> =
            filter_connections(&all_conns, &kw, self.env_filter, &gf)
                .into_iter()
                .cloned()
                .collect();
        if self.favorites_only {
            filtered.retain(|c| fav_ids.contains(&c.id));
        }
        filtered.sort_by(|a, b| {
            let af = fav_ids.contains(&a.id);
            let bf = fav_ids.contains(&b.id);
            bf.cmp(&af)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        let entity = cx.entity().clone();
        let env_label = match self.env_filter {
            None => "全部环境",
            Some(Environment::Dev) => "DEV",
            Some(Environment::Test) => "TEST",
            Some(Environment::Prod) => "PROD",
        };

        let mut list_items = div().flex().flex_col().gap(px(4.0)).p(px(6.0));
        for conn in filtered {
            let cid = conn.id;
            let is_editing = self.editing_id == Some(cid);
            let is_active = active_conn_id == Some(cid);
            let is_fav = fav_ids.contains(&cid);
            let c_select = conn.clone();
            let c_clone = conn.clone();
            let c_del_name = conn.name.clone();
            let dot_hex = match conn.environment {
                Environment::Prod => tokens.danger,
                Environment::Test => tokens.warning,
                Environment::Dev => tokens.success,
            };
            let hover_bg = if is_editing {
                ThemeTokens::color(tokens.surface_active)
            } else {
                ThemeTokens::color(tokens.surface_hover)
            };

            let mut card = div()
                .id(("conn-md-row", cid as usize))
                .relative()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(ThemeTokens::radius_md())
                .bg(if is_editing {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::color(tokens.surface)
                })
                .border_1()
                .border_color(ThemeTokens::color(if is_editing {
                    tokens.border_strong
                } else {
                    tokens.border_subtle
                }))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.load_into_form(&c_select, false, window, cx);
                    }),
                )
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .flex_1()
                                .child(status_dot(dot_hex))
                                .child(matched_text(
                                    &conn.name,
                                    &kw,
                                    tokens.text,
                                    tokens,
                                    FONT_SM,
                                    true,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .flex_shrink_0()
                                .when(is_active, |d| {
                                    d.child(pill_badge("当前", tokens.primary, tokens.primary_soft))
                                })
                                .child(env_badge(conn.environment, tokens))
                                .when(conn.readonly, |d| d.child(readonly_badge(tokens))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(format!(
                                    "{} · {}",
                                    conn.db_type.label(),
                                    format_connection_subtitle(&conn.jdbc_url, &conn.username)
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .flex_shrink_0()
                                .child(
                                    Button::new(("conn-md-fav", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Star)
                                        .text_color(ThemeTokens::color(if is_fav {
                                            tokens.warning
                                        } else {
                                            tokens.text_muted
                                        }))
                                        .tooltip(if is_fav { "取消收藏" } else { "收藏" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app_state.update(cx, |s, cx| {
                                                s.toggle_favorite_connection(cid, cx);
                                            });
                                        })),
                                )
                                .child(
                                    Button::new(("conn-md-use", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Play)
                                        .tooltip("切换并打开此连接")
                                        .disabled(is_active)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app_state.update(cx, |s, cx| {
                                                s.select_connection(cid, cx);
                                            });
                                        })),
                                )
                                .child(
                                    Button::new(("conn-md-test", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Plug)
                                        .tooltip("测试连通性")
                                        .disabled(self.busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.test_saved(cid, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(("conn-md-clone", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Copy)
                                        .tooltip("克隆连接")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.load_into_form(&c_clone, true, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(("conn-md-del", cid as usize))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Trash)
                                        .tooltip("删除连接")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.delete_connection(
                                                cid,
                                                c_del_name.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                );
            if is_editing {
                card = card.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(px(2.0))
                        .bg(ThemeTokens::color(tokens.primary)),
                );
            }
            list_items = list_items.child(card);
        }

        let left_pane = div()
            .w(px(336.0))
            .h_full()
            .flex_shrink_0()
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(Input::new(&self.search_input).xsmall().cleanable(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new("conn-md-env-filter")
                                    .outline()
                                    .xsmall()
                                    .label(env_label)
                                    .dropdown_caret(true)
                                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                        for (ef, lbl) in [
                                            (None, "全部环境"),
                                            (Some(Environment::Dev), "开发环境 (DEV)"),
                                            (Some(Environment::Test), "测试环境 (TEST)"),
                                            (Some(Environment::Prod), "生产环境 (PROD)"),
                                        ] {
                                            let e = entity.clone();
                                            menu = menu.item(PopupMenuItem::new(lbl).on_click(
                                                move |_, _, cx| {
                                                    e.update(cx, |this, cx| {
                                                        this.env_filter = ef;
                                                        cx.notify();
                                                    });
                                                },
                                            ));
                                        }
                                        menu
                                    }),
                            )
                            .child(
                                Button::new("conn-md-fav-only")
                                    .xsmall()
                                    .icon(IconName::Star)
                                    .label("仅收藏")
                                    .when(self.favorites_only, |b| b.secondary())
                                    .when(!self.favorites_only, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.favorites_only = !this.favorites_only;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div().flex_1(),
                            )
                            .child(
                                Button::new("conn-md-refresh")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("刷新列表")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_connections_in_state(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(if all_conns.is_empty() {
                PanelEmpty::render(
                    IconName::Database,
                    "暂无连接",
                    Some("在右侧填写并保存第一个数据库连接".into()),
                    tokens,
                )
                .into_any_element()
            } else {
                div()
                    .id("conn-md-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(list_items)
                    .into_any_element()
            });

        let right_header_title = match self.editing_id {
            Some(_) => format!("编辑连接 · {}", self.name_input.read(cx).value()),
            None => "新建数据库连接".to_string(),
        };

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .flex_shrink_0()
                    .px(px(12.0))
                    .bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(right_header_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .when_some(self.editing_id, |d, eid| {
                                d.child(
                                    Button::new("conn-md-activate-cur")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .label("切入工作台")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.app_state
                                                .update(cx, |s, cx| s.select_connection(eid, cx));
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(12.0))
                    .child(self.render_form(tokens, cx)),
            );

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .overflow_hidden()
            .child(left_pane)
            .child(right_pane)
    }
}

impl Render for ConnectionsPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let viewport_w: f32 = window.viewport_size().width.into();
        let use_master_detail = viewport_w >= 1100.0;

        // Compact single action strip (eliminates duplicate top-level "连接管理" title already in drawer section_bar)
        let action_bar = match self.sub_tab {
            ConnPanelTab::List | ConnPanelTab::Form if use_master_detail => div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child("点击左侧连接即可在右侧编辑或测试，修改立即生效"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("conn-open-drivers")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Layers)
                                .label("驱动运行时")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_driver_overview(cx);
                                    this.sub_tab = ConnPanelTab::Drivers;
                                    this.status_msg = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("conn-open-archive")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Download)
                                .label("导出 / 导入")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = ConnPanelTab::Archive;
                                    this.status_msg = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("conn-header-new")
                                .primary()
                                .xsmall()
                                .icon(IconName::Plus)
                                .label("新建连接")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_new_connection(window, cx);
                                })),
                        ),
                ),
            ConnPanelTab::List => div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("conn-open-drivers")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Layers)
                        .label("驱动运行时")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_driver_overview(cx);
                            this.sub_tab = ConnPanelTab::Drivers;
                            this.status_msg = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("conn-open-archive")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Download)
                        .label("导出 / 导入")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sub_tab = ConnPanelTab::Archive;
                            this.status_msg = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("conn-header-new")
                        .primary()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label("新建连接")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_new_connection(window, cx);
                        })),
                ),
            ConnPanelTab::Form => div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("conn-back-list-form")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .label("返回连接列表")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = ConnPanelTab::List;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(if self.editing_id.is_some() {
                                    "编辑连接"
                                } else {
                                    "新建连接"
                                }),
                        ),
                ),
            ConnPanelTab::Archive => div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("conn-back-list-arch")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .label("返回连接列表")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = ConnPanelTab::List;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child("导出 / 导入加密配置归档"),
                        ),
                ),
            ConnPanelTab::Drivers => div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            Button::new("conn-back-list-drv")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .label("返回连接列表")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = ConnPanelTab::List;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child("分级驱动运行时与 JDBC 代理状态"),
                        ),
                )
                .child(
                    Button::new("conn-refresh-drivers")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("刷新检测")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_driver_overview(cx);
                            this.status_msg = Some((true, "已重新扫描驱动运行时与 JDBC 目录".into()));
                            cx.notify();
                        })),
                ),
        };

        let content = match self.sub_tab {
            ConnPanelTab::List | ConnPanelTab::Form if use_master_detail => {
                self.render_master_detail(&tokens, cx).into_any_element()
            }
            ConnPanelTab::List => self.render_list(&tokens, cx).into_any_element(),
            ConnPanelTab::Form => self.render_form(&tokens, cx).into_any_element(),
            ConnPanelTab::Archive => self.render_archive(&tokens, cx).into_any_element(),
            ConnPanelTab::Drivers => self.render_drivers(&tokens, cx).into_any_element(),
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(action_bar)
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(inline_feedback_banner(ok, msg, &tokens))
            })
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(content))
    }
}

trait ConnWhenExt: Sized {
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

/// Format connection card subtitle without a trailing `· 用户:` when username is blank (e.g. SQLite).
pub fn format_connection_subtitle(jdbc_url: &str, username: &str) -> String {
    if username.trim().is_empty() {
        jdbc_url.to_string()
    } else {
        format!("{jdbc_url}  ·  用户: {username}")
    }
}

/// Format config archive import summary including rename and MCP/Agent import statistics.
pub fn format_archive_import_summary(summary: &ConfigArchiveImportSummary) -> String {
    let mut parts = vec![format!(
        "导入完成：连接新增 {}，更新 {}，重命名 {}，跳过 {}",
        summary.imported, summary.updated, summary.renamed, summary.skipped
    )];
    let has_mcp = summary.mcp_settings_imported
        || summary.mcp_origins_imported > 0
        || summary.mcp_agents_imported > 0
        || summary.mcp_agents_updated > 0
        || summary.mcp_agents_skipped > 0
        || summary.mcp_agent_grants_remapped > 0;
    if has_mcp {
        parts.push(format!(
            "MCP：设置{}，允许来源 {}，Agent 新增 {}/更新 {}/跳过 {}，连接授权重映射 {}",
            if summary.mcp_settings_imported {
                "已导入"
            } else {
                "未变更"
            },
            summary.mcp_origins_imported,
            summary.mcp_agents_imported,
            summary.mcp_agents_updated,
            summary.mcp_agents_skipped,
            summary.mcp_agent_grants_remapped
        ));
    }
    parts.join("；")
}

impl ConnWhenExt for gpui_kit::Div {}
impl ConnWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::SshTunnelSummary;

    #[test]
    fn builds_structured_jdbc_urls_for_major_dialects() {
        assert_eq!(
            build_structured_jdbc_url(DbType::PostgreSql, "db.local", "5432", "app"),
            "jdbc:postgresql://db.local:5432/app"
        );
        assert_eq!(
            build_structured_jdbc_url(DbType::SqlServer, "ms.local", "1433", "sales"),
            "jdbc:sqlserver://ms.local:1433;databaseName=sales"
        );
        assert_eq!(
            build_structured_jdbc_url(DbType::Sqlite, "", "", "/tmp/my.db"),
            "jdbc:sqlite:/tmp/my.db"
        );
    }

    #[test]
    fn filters_connections_by_keyword_env_and_group() {
        let p = ConnectionProfile {
            id: 1,
            name: "prod-pg".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://10.0.0.1:5432/shop".into(),
            username: "admin".into(),
            environment: Environment::Prod,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: Some("核心业务".into()),
            tags: vec!["orders".into()],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let list = vec![p];
        assert_eq!(filter_connections(&list, "shop", Some(Environment::Prod), "核心").len(), 1);
        assert_eq!(filter_connections(&list, "shop", Some(Environment::Dev), "").len(), 0);
        assert_eq!(filter_connections(&list, "", None, "orders").len(), 1);
    }

    #[test]
    fn connection_subtitle_omits_empty_username() {
        assert_eq!(
            format_connection_subtitle("jdbc:sqlite:/tmp/demo.db", ""),
            "jdbc:sqlite:/tmp/demo.db"
        );
        assert_eq!(
            format_connection_subtitle("jdbc:sqlite:/tmp/demo.db", "   "),
            "jdbc:sqlite:/tmp/demo.db"
        );
        assert_eq!(
            format_connection_subtitle("jdbc:postgresql://localhost:5432/app", "postgres"),
            "jdbc:postgresql://localhost:5432/app  ·  用户: postgres"
        );
    }

    #[test]
    fn archive_import_summary_includes_rename_and_mcp_stats() {
        let plain = ConfigArchiveImportSummary {
            imported: 2,
            updated: 1,
            skipped: 3,
            renamed: 4,
            ..Default::default()
        };
        let plain_msg = format_archive_import_summary(&plain);
        assert!(plain_msg.contains("重命名 4"));
        assert!(!plain_msg.contains("MCP："));

        let with_mcp = ConfigArchiveImportSummary {
            imported: 1,
            updated: 0,
            skipped: 0,
            renamed: 1,
            mcp_settings_imported: true,
            mcp_origins_imported: 2,
            mcp_agents_imported: 3,
            mcp_agents_updated: 1,
            mcp_agents_skipped: 0,
            mcp_agent_grants_remapped: 5,
        };
        let mcp_msg = format_archive_import_summary(&with_mcp);
        assert!(mcp_msg.contains("重命名 1"));
        assert!(mcp_msg.contains("设置已导入"));
        assert!(mcp_msg.contains("允许来源 2"));
        assert!(mcp_msg.contains("Agent 新增 3/更新 1/跳过 0"));
        assert!(mcp_msg.contains("连接授权重映射 5"));
    }
}
