use crate::drawer::MGMT_NAV_WIDTH;
use crate::runtime::{request_confirmation, run_on_tokio, update_weak};
use crate::style::{
    MGMT_CONTENT_MAX_W, action_bar, centered_content, control_well_bg, field_label, flat_row,
    form_cell, form_row, form_section, labeled_field, labeled_field_with_action, mono_code_pill,
    neutral_pill, panel_toolbar, segmented_tone_item, settings_card, soft_pill,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
        switch::Switch,
    },
    div, px,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, DriverRuntimeOverview, Environment,
    PASSWORD_MASK, SshAuthMode, SshTunnelConfig, StatusKind, WorkspaceStatus,
};
use zql_engine::TestConnectionRequest;
use zql_engine::drivers::components::{
    companion_maven_artifacts, default_maven_artifact, import_local_driver,
};
use zql_engine::drivers::registry::{matches_companion_jdbc_jar, matches_jdbc_jar};
use zql_ops::{
    AppServices, ConfigArchiveConflictStrategy, ConfigArchiveExportOptions,
    ConfigArchiveImportOptions,
};
use zql_store::{ConfigArchiveImportSummary, EncryptedConfigArchive};
use zql_ui_shell::{
    AppState, CONTROL_MD, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_LG,
    ICON_SM, PanelEmpty, PanelLoading, ROW_LIST_TWO_LINE, SHELL_INSET, SPACE_2XS,
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeMode, ThemeTokens,
    connection_avatar_with_dot, connection_env_badge, db_type_badge, db_type_monogram,
    inline_feedback_banner, matched_text, readonly_badge, segmented_text_item, segmented_trough,
    tinted_badge,
};

const MASTER_LIST_PANE_WIDTH: f32 = 312.0;
const MASTER_DETAIL_MIN_PANEL_WIDTH: f32 = 760.0;

/// Default port string for each database dialect (empty for file/embedded dialects).
pub fn default_port_for_db(db_type: DbType) -> &'static str {
    match db_type {
        DbType::Sqlite | DbType::H2 => "",
        DbType::MySql | DbType::MariaDb => "3306",
        DbType::PostgreSql => "5432",
        DbType::Oracle => "1521",
        DbType::Dameng => "5236",
        DbType::OceanBaseMySql | DbType::OceanBaseOracle => "2881",
        DbType::SqlServer => "1433",
        DbType::ClickHouse => "8123",
    }
}

/// Default database / path placeholder value when creating a fresh connection for `db_type`.
fn default_database_for_db(db_type: DbType) -> &'static str {
    match db_type {
        DbType::Sqlite => "/tmp/demo.db",
        DbType::H2 => "mem:testdb",
        DbType::Oracle => "ORCLPDB1",
        DbType::Dameng => "",
        DbType::ClickHouse => "default",
        DbType::MySql
        | DbType::MariaDb
        | DbType::PostgreSql
        | DbType::OceanBaseMySql
        | DbType::OceanBaseOracle
        | DbType::SqlServer => "demo",
    }
}

fn is_embedded_path_db(db_type: DbType) -> bool {
    matches!(db_type, DbType::Sqlite | DbType::H2)
}

/// Build a dialect-appropriate JDBC connection URL from structured host/port/database fields.
pub fn build_structured_jdbc_url(
    db_type: DbType,
    host: &str,
    port: &str,
    database: &str,
) -> String {
    let h = if host.trim().is_empty() {
        "localhost"
    } else {
        host.trim()
    };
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

fn split_host_and_port(host_port: &str) -> (String, String) {
    let trimmed = host_port.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((ipv6, after)) = rest.split_once(']')
    {
        let port = after.strip_prefix(':').unwrap_or("").trim().to_string();
        return (format!("[{ipv6}]"), port);
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && !p.is_empty()
        && p.chars().all(|c| c.is_ascii_digit())
    {
        return (h.trim().to_string(), p.to_string());
    }
    (trimmed.to_string(), String::new())
}

/// Extract structured `(host, port, database)` fields from a stored JDBC URL so loading an existing
/// connection fills the structured fields without mutating the original URL.
pub fn parse_structured_jdbc_fields(db_type: DbType, jdbc_url: &str) -> (String, String, String) {
    let raw = jdbc_url.trim();
    let without_jdbc = raw.strip_prefix("jdbc:").unwrap_or(raw);
    match db_type {
        DbType::Sqlite => {
            let path = without_jdbc
                .strip_prefix("sqlite:")
                .unwrap_or(without_jdbc)
                .trim();
            (String::new(), String::new(), path.to_string())
        }
        DbType::H2 => {
            let target = without_jdbc
                .strip_prefix("h2:")
                .unwrap_or(without_jdbc)
                .trim();
            (String::new(), String::new(), target.to_string())
        }
        DbType::Oracle => {
            let rest = without_jdbc
                .split_once('@')
                .map(|(_, r)| r)
                .unwrap_or(without_jdbc);
            let rest = rest.strip_prefix("//").unwrap_or(rest);
            let clean = rest.split('?').next().unwrap_or(rest);
            if let Some((hp, svc)) = clean.split_once('/') {
                let (h, p) = split_host_and_port(hp);
                (h, p, svc.trim().to_string())
            } else {
                let parts: Vec<&str> = clean.split(':').collect();
                if parts.len() >= 3 {
                    (
                        parts[0].trim().to_string(),
                        parts[1].trim().to_string(),
                        parts[2..].join(":"),
                    )
                } else {
                    let (h, p) = split_host_and_port(clean);
                    (h, p, String::new())
                }
            }
        }
        DbType::SqlServer => {
            let rest = without_jdbc
                .split_once("://")
                .map(|(_, r)| r)
                .unwrap_or(without_jdbc);
            let mut segments = rest.split(';');
            let hp = segments.next().unwrap_or("");
            let (h, p) = split_host_and_port(hp);
            let mut db = String::new();
            for seg in segments {
                if let Some((k, v)) = seg.split_once('=')
                    && (k.trim().eq_ignore_ascii_case("databaseName")
                        || k.trim().eq_ignore_ascii_case("database"))
                {
                    db = v.trim().to_string();
                    break;
                }
            }
            (h, p, db)
        }
        _ => {
            let rest = without_jdbc
                .split_once("://")
                .map(|(_, r)| r)
                .unwrap_or(without_jdbc);
            let clean = rest.split(['?', ';']).next().unwrap_or(rest);
            let (hp, db) = clean.split_once('/').unwrap_or((clean, ""));
            let (h, p) = split_host_and_port(hp);
            (h, p, db.trim().to_string())
        }
    }
}

/// Concise `host:port/db` (or filename for SQLite / H2 file paths) extracted from a JDBC URL for
/// two-line list rows (`gpui.md` §1.1 #10 & M4).
pub fn summarize_connection_endpoint(db_type: DbType, jdbc_url: &str) -> String {
    let raw = jdbc_url.trim();
    if raw.is_empty() {
        return "-".into();
    }
    match db_type {
        DbType::Sqlite => {
            let (_, _, path) = parse_structured_jdbc_fields(db_type, raw);
            let clean = path.split('?').next().unwrap_or(&path).trim();
            if clean.is_empty() {
                return raw.to_string();
            }
            if clean == ":memory:" || clean.starts_with("file::memory:") {
                return ":memory:".into();
            }
            let stripped = clean.strip_prefix("file:").unwrap_or(clean);
            Path::new(stripped)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| stripped.to_string())
        }
        DbType::H2 => {
            let (_, _, target) = parse_structured_jdbc_fields(db_type, raw);
            let clean = target.split(';').next().unwrap_or(&target).trim();
            if clean.starts_with("tcp://") || clean.starts_with("ssl://") {
                return clean
                    .split_once("://")
                    .map(|(_, r)| r.to_string())
                    .unwrap_or_else(|| clean.to_string());
            }
            if clean.contains('/') && !clean.starts_with("mem:") {
                return Path::new(clean)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| clean.to_string());
            }
            if clean.is_empty() {
                raw.to_string()
            } else {
                clean.to_string()
            }
        }
        _ => {
            let (host, port, db) = parse_structured_jdbc_fields(db_type, raw);
            if host.is_empty() {
                return raw.to_string();
            }
            let hp = if port.is_empty() {
                host
            } else {
                format!("{host}:{port}")
            };
            if db.is_empty() {
                hp
            } else {
                format!("{hp}/{db}")
            }
        }
    }
}

/// Detect whether a JDBC connection URL enables TLS / SSL transport encryption.
pub fn jdbc_url_has_tls(jdbc_url: &str) -> bool {
    let lower = jdbc_url.trim().to_ascii_lowercase();
    lower.contains("sslmode=require")
        || lower.contains("sslmode=verify-ca")
        || lower.contains("sslmode=verify-full")
        || lower.contains("sslmode=prefer")
        || lower.contains("usessl=true")
        || lower.contains("ssl=true")
        || lower.contains("encrypt=true")
        || lower.contains("ssl_mode=required")
        || lower.starts_with("jdbc:h2:ssl:")
        || lower.contains("tcps:")
}

/// Classify whether a failed connection test message represents an HTTP `501` capability boundary
/// or missing on-demand external JDBC driver / runtime component.
pub fn is_driver_or_501_diagnostic(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("501")
        || lower.contains("jdbc")
        || lower.contains("jar")
        || lower.contains("java")
        || lower.contains("agent")
        || message.contains("驱动")
        || message.contains("未安装")
        || message.contains("未就绪")
        || message.contains("外置")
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

#[derive(Clone, Debug)]
struct DbTypeSelectItem {
    db_type: DbType,
}

impl DbTypeSelectItem {
    fn all() -> Vec<Self> {
        DbType::ALL
            .iter()
            .copied()
            .map(|db_type| Self { db_type })
            .collect()
    }

    fn index_of(db_type: DbType) -> usize {
        DbType::ALL
            .iter()
            .position(|&d| d == db_type)
            .unwrap_or(0)
    }
}

impl SearchableListItem for DbTypeSelectItem {
    type Value = DbType;

    fn title(&self) -> SharedString {
        self.db_type.label().into()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_dark = cx.theme().mode.is_dark();
        let tokens = ThemeTokens::for_mode(if is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        });
        let (fg, bg, border) = tokens.badge_tint(tokens.dialect_accent(self.db_type));
        div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .min_w(px(32.0))
                    .h(px(18.0))
                    .px(px(SPACE_XS))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family("monospace")
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .flex_shrink_0()
                    .child(db_type_monogram(self.db_type)),
            )
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .text_color(cx.theme().foreground)
                    .child(self.db_type.label()),
            )
    }

    fn value(&self) -> &Self::Value {
        &self.db_type
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty()
            || self.db_type.label().to_lowercase().contains(&q)
            || self.db_type.code().to_lowercase().contains(&q)
            || db_type_monogram(self.db_type).to_lowercase().contains(&q)
    }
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
    driver_overview: Option<DriverRuntimeOverview>,
    driver_return_tab: ConnPanelTab,
    driver_refreshing: bool,
    driver_install: Option<(DbType, String)>,
    driver_errors: std::collections::HashMap<DbType, String>,
    driver_importing: bool,
    driver_feedback: Option<(bool, String)>,

    // List filters
    search_input: Entity<InputState>,
    group_filter_input: Entity<InputState>,
    env_filter: Option<Environment>,
    favorites_only: bool,

    // Add / Edit connection form
    editing_id: Option<i64>,
    db_type: DbType,
    db_type_select: Entity<SelectState<SearchableVec<DbTypeSelectItem>>>,
    driver_mode: DriverMode,
    environment: Environment,
    readonly: bool,
    manual_url: bool,
    last_synced_host: String,
    last_synced_port: String,
    last_synced_db: String,
    last_synced_url: String,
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

    // SSH Tunnel fields (collapsible)
    ssh_expanded: bool,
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

    // Live pool online indicator + Feedback
    pooled_conn_ids: HashSet<i64>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    last_test_elapsed_ms: Option<u64>,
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
                .placeholder("搜索名称 / URL / 标签…")
                .clean_on_escape()
        });
        let group_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("分组或标签筛选…")
                .clean_on_escape()
        });

        let initial_db_type = DbType::PostgreSql;
        let initial_db_ix = DbTypeSelectItem::index_of(initial_db_type);
        let db_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(DbTypeSelectItem::all()),
                Some(IndexPath::new(initial_db_ix)),
                window,
                cx,
            )
            .searchable(true)
        });

        let initial_host = "localhost".to_string();
        let initial_port = "5432".to_string();
        let initial_db = "demo".to_string();
        let initial_url =
            build_structured_jdbc_url(initial_db_type, &initial_host, &initial_port, &initial_db);

        let host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("主机地址，如 localhost")
                .default_value(initial_host.clone())
        });
        let port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("端口")
                .default_value(initial_port.clone())
        });
        let db_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("数据库名称或文件路径")
                .default_value(initial_db.clone())
        });
        let jdbc_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("jdbc:postgresql://localhost:5432/demo")
                .default_value(initial_url.clone())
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
        let sub_db_type = cx.subscribe_in(
            &db_type_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<DbTypeSelectItem>>, window, cx| {
                let SelectEvent::Confirm(Some(new_dt)) = ev else {
                    return;
                };
                this.on_db_type_selected(*new_dt, window, cx);
            },
        );
        let sub_host = cx.subscribe_in(
            &host_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let cur = this.host_input.read(cx).value().to_string();
                if cur == this.last_synced_host {
                    return;
                }
                this.last_synced_host = cur;
                if !this.manual_url {
                    this.sync_url_from_structured_fields(window, cx);
                }
            },
        );
        let sub_port = cx.subscribe_in(
            &port_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let cur = this.port_input.read(cx).value().to_string();
                if cur == this.last_synced_port {
                    return;
                }
                this.last_synced_port = cur;
                if !this.manual_url {
                    this.sync_url_from_structured_fields(window, cx);
                }
            },
        );
        let sub_db = cx.subscribe_in(
            &db_name_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let cur = this.db_name_input.read(cx).value().to_string();
                if cur == this.last_synced_db {
                    return;
                }
                this.last_synced_db = cur;
                if !this.manual_url {
                    this.sync_url_from_structured_fields(window, cx);
                }
            },
        );
        let sub_url = cx.subscribe_in(
            &jdbc_url_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let cur = this.jdbc_url_input.read(cx).value().to_string();
                if cur == this.last_synced_url {
                    return;
                }
                this.last_synced_url = cur;
                if !this.manual_url {
                    this.manual_url = true;
                    cx.notify();
                }
            },
        );
        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());

        let default_archive_path = std::env::var("ZQL_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|h| PathBuf::from(h).join("zql-connections.zql.json"))
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join("Downloads").join("zql-connections.zql.json"))
            })
            .unwrap_or_else(|| PathBuf::from("/tmp/zql-connections.zql.json"));

        let view = Self {
            services,
            app_state,
            sub_tab: ConnPanelTab::List,
            driver_overview: None,
            driver_return_tab: ConnPanelTab::List,
            driver_refreshing: false,
            driver_install: None,
            driver_errors: Default::default(),
            driver_importing: false,
            driver_feedback: None,
            search_input,
            group_filter_input,
            env_filter: None,
            favorites_only: false,
            editing_id: None,
            db_type: initial_db_type,
            db_type_select,
            driver_mode: DriverMode::Auto,
            environment: Environment::Dev,
            readonly: false,
            manual_url: false,
            last_synced_host: initial_host,
            last_synced_port: initial_port,
            last_synced_db: initial_db,
            last_synced_url: initial_url,
            name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 prod-orders-pg")),
            host_input,
            port_input,
            db_name_input,
            jdbc_url_input,
            username_input: cx.new(|cx| InputState::new(window, cx).placeholder("数据库用户名")),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("密码（编辑留空不修改）")
                    .masked(true)
            }),
            group_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 核心交易（可选）")),
            tags_input: cx.new(|cx| InputState::new(window, cx).placeholder("英文逗号分隔，如 orders, core")),
            default_schema_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 public（可选）")),
            init_sql_editor: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(false)
                    .soft_wrap(true)
                    .default_value("")
            }),
            desc_input: cx.new(|cx| InputState::new(window, cx).placeholder("用途或责任团队说明（可选）")),
            ssh_expanded: false,
            ssh_enabled: false,
            ssh_auth_mode: SshAuthMode::Password,
            ssh_skip_host_key: false,
            ssh_host_input: cx.new(|cx| InputState::new(window, cx).placeholder("跳板机主机地址")),
            ssh_port_input: cx.new(|cx| InputState::new(window, cx).placeholder("22").default_value("22")),
            ssh_user_input: cx.new(|cx| InputState::new(window, cx).placeholder("SSH 登录用户名")),
            ssh_pass_input: cx.new(|cx| InputState::new(window, cx).placeholder("SSH 密码").masked(true)),
            ssh_key_editor: cx.new(|cx| EditorState::new(window, cx).soft_wrap(true).default_value("")),
            ssh_passphrase_input: cx.new(|cx| InputState::new(window, cx).placeholder("私钥口令（可选）").masked(true)),
            ssh_fingerprint_input: cx.new(|cx| InputState::new(window, cx).placeholder("SHA256:...（可选）")),
            archive_selected_ids: HashSet::new(),
            archive_passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档加密/解密口令（至少 12 位）")
                    .masked(true)
            }),
            archive_path_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("归档文件路径 (.json)")
                    .default_value(default_archive_path.display().to_string())
            }),
            archive_include_mcp: false,
            archive_conflict_strategy: ConfigArchiveConflictStrategy::Skip,
            pooled_conn_ids: HashSet::new(),
            busy: false,
            status_msg: None,
            last_test_elapsed_ms: None,
            _subs: vec![
                sub1,
                sub2,
                sub_db_type,
                sub_host,
                sub_port,
                sub_db,
                sub_url,
                sub_app_state,
            ],
        };
        view.refresh_pool_status(window, cx);
        view
    }

    fn set_structured_fields_programmatically(
        &mut self,
        host: String,
        port: String,
        db: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_synced_host = host.clone();
        self.last_synced_port = port.clone();
        self.last_synced_db = db.clone();
        self.host_input
            .update(cx, |i, cx| i.set_value(host, window, cx));
        self.port_input
            .update(cx, |i, cx| i.set_value(port, window, cx));
        self.db_name_input
            .update(cx, |i, cx| i.set_value(db, window, cx));
    }

    fn set_url_programmatically(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_synced_url = url.clone();
        self.jdbc_url_input
            .update(cx, |i, cx| i.set_value(url, window, cx));
    }

    fn sync_url_from_structured_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host_input.read(cx).value().to_string();
        let port = self.port_input.read(cx).value().to_string();
        let db = self.db_name_input.read(cx).value().to_string();
        let url = build_structured_jdbc_url(self.db_type, &host, &port, &db);
        self.set_url_programmatically(url, window, cx);
        cx.notify();
    }

    fn on_db_type_selected(
        &mut self,
        new_dt: DbType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.db_type == new_dt {
            return;
        }
        let prev_dt = self.db_type;
        self.db_type = new_dt;

        let cur_host = self.host_input.read(cx).value().to_string();
        let cur_port = self.port_input.read(cx).value().to_string();
        let cur_db = self.db_name_input.read(cx).value().to_string();

        let next_host = if is_embedded_path_db(new_dt) {
            String::new()
        } else if cur_host.trim().is_empty() {
            "localhost".into()
        } else {
            cur_host
        };
        let next_port = if is_embedded_path_db(new_dt) {
            String::new()
        } else if cur_port.trim().is_empty() || cur_port.trim() == default_port_for_db(prev_dt) {
            default_port_for_db(new_dt).to_string()
        } else {
            cur_port
        };
        let next_db = if cur_db.trim().is_empty()
            || cur_db.trim() == default_database_for_db(prev_dt)
            || is_embedded_path_db(prev_dt) != is_embedded_path_db(new_dt)
        {
            default_database_for_db(new_dt).to_string()
        } else {
            cur_db
        };

        self.set_structured_fields_programmatically(next_host, next_port, next_db, window, cx);
        if !self.manual_url {
            self.sync_url_from_structured_fields(window, cx);
        }
        cx.notify();
    }

    fn refresh_connections_in_state(&self, cx: &mut Context<Self>) {
        if let Ok(list) = self.services.engine.list_connections() {
            self.app_state.update(cx, |s, cx| s.set_connections(list, cx));
        }
    }

    fn refresh_pool_status(&self, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.services.engine.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let ov = run_on_tokio(async move { engine.pool_overview().await }).await;
            let ids: HashSet<i64> = ov.pools.into_iter().map(|p| p.connection_id).collect();
            update_weak(&weak, cx, |this, _, cx| {
                this.pooled_conn_ids = ids;
                cx.notify();
            });
        })
        .detach();
    }

    fn open_drivers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.driver_return_tab = self.sub_tab;
        self.sub_tab = ConnPanelTab::Drivers;
        self.status_msg = None;
        self.driver_feedback = None;
        self.refresh_driver_overview(window, cx);
        cx.notify();
    }

    fn driver_busy(&self) -> bool {
        self.driver_install.is_some() || self.driver_importing || self.driver_refreshing
    }

    fn refresh_driver_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.driver_busy() {
            return;
        }
        self.driver_refreshing = true;
        let engine = self.services.engine.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let overview = run_on_tokio(async move { engine.driver_overview() }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.driver_overview = Some(overview);
                this.driver_refreshing = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn prepare_driver(&mut self, db: DbType, window: &mut Window, cx: &mut Context<Self>) {
        if self.driver_busy() {
            return;
        }
        self.driver_feedback = None;
        self.driver_errors.remove(&db);
        let (tx, mut rx) = tokio::sync::watch::channel("正在检查组件…".to_owned());
        self.driver_install = Some((db, rx.borrow().clone()));
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        let job = crate::runtime::tokio_handle().spawn(async move {
            let guard = services
                .ops
                .coordinator
                .register_guarded(
                    format!("driver-{}", db.code()),
                    zql_ops::OperationKind::DriverInstall,
                    None,
                    format!("安装 {} JDBC 驱动", db.label()),
                    0,
                )
                .await?;
            let cancel = guard.cancel_token();
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(zql_core::ZqlError::bad_request("已取消安装")),
                result = services.engine.install_jdbc_driver(db, &tx) => result.map(|_| ()),
            }
        });
        cx.spawn_in(window, async move |_, cx| {
            while rx.changed().await.is_ok() {
                let phase = rx.borrow_and_update().clone();
                update_weak(&weak, cx, |this, _, cx| {
                    this.driver_install = Some((db, phase));
                    cx.notify();
                });
            }
            let result = job
                .await
                .unwrap_or_else(|_| Err(zql_core::ZqlError::internal("安装任务意外中断")));
            update_weak(&weak, cx, |this, window, cx| {
                this.driver_install = None;
                if let Err(err) = result {
                    this.driver_errors.insert(db, err.message);
                }
                this.refresh_driver_overview(window, cx);
            });
        })
        .detach();
    }

    fn import_driver_jar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.driver_busy() {
            return;
        }
        self.driver_importing = true;
        self.driver_feedback = None;
        cx.notify();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 JDBC 驱动 JAR".into()),
        });
        let root = self.services.store.home().drivers_dir();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let result = match paths.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    Some(run_on_tokio(async move { import_local_driver(&paths[0], &root) }).await)
                }
                Ok(Ok(_)) => None,
                _ => Some(Err(zql_core::ZqlError::internal("无法打开文件选择器"))),
            };
            update_weak(&weak, cx, |this, window, cx| {
                this.driver_importing = false;
                match result {
                    Some(Ok(db)) => {
                        this.driver_errors.remove(&db);
                        this.driver_feedback =
                            Some((true, format!("已导入 {} JDBC 驱动", db.label())));
                        this.refresh_driver_overview(window, cx);
                    }
                    Some(Err(err)) => this.driver_feedback = Some((false, err.message)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.db_type = DbType::PostgreSql;
        let pg_ix = DbTypeSelectItem::index_of(DbType::PostgreSql);
        self.db_type_select
            .update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(pg_ix)), window, cx));
        self.driver_mode = DriverMode::Auto;
        self.environment = Environment::Dev;
        self.readonly = false;
        self.manual_url = false;
        self.ssh_expanded = false;
        self.ssh_enabled = false;
        self.ssh_auth_mode = SshAuthMode::Password;
        self.ssh_skip_host_key = false;
        self.status_msg = None;

        self.name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.set_structured_fields_programmatically(
            "localhost".into(),
            "5432".into(),
            "demo".into(),
            window,
            cx,
        );
        self.set_url_programmatically(DbType::PostgreSql.default_url().into(), window, cx);
        self.username_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.password_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.group_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.tags_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.default_schema_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.init_sql_editor
            .update(cx, |e, cx| e.set_value("", window, cx));
        self.desc_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_host_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_port_input
            .update(cx, |i, cx| i.set_value("22", window, cx));
        self.ssh_user_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_pass_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_key_editor
            .update(cx, |e, cx| e.set_value("", window, cx));
        self.ssh_passphrase_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_fingerprint_input
            .update(cx, |i, cx| i.set_value("", window, cx));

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
        let dt_ix = DbTypeSelectItem::index_of(conn.db_type);
        self.db_type_select
            .update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(dt_ix)), window, cx));
        self.driver_mode = conn.driver_mode;
        self.environment = conn.environment;
        self.readonly = conn.readonly;
        self.manual_url = false;
        self.ssh_enabled = conn.ssh.enabled;
        self.ssh_expanded = conn.ssh.enabled;
        self.ssh_auth_mode = conn.ssh.auth_mode;
        self.ssh_skip_host_key = conn.ssh.skip_host_key_check;
        self.status_msg = None;

        let name = if as_clone {
            format!("{} (副本)", conn.name)
        } else {
            conn.name.clone()
        };
        self.name_input
            .update(cx, |i, cx| i.set_value(name, window, cx));

        // Populate structured fields from stored URL while keeping the original `conn.jdbc_url`
        // untouched unless the user later edits Host / Port / Database (`M7`).
        let (parsed_host, parsed_port, parsed_db) =
            parse_structured_jdbc_fields(conn.db_type, &conn.jdbc_url);
        self.set_structured_fields_programmatically(
            parsed_host,
            parsed_port,
            parsed_db,
            window,
            cx,
        );
        self.set_url_programmatically(conn.jdbc_url.clone(), window, cx);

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
            i.set_value(
                conn.ssh.server_fingerprint.clone().unwrap_or_default(),
                window,
                cx,
            );
        });

        self.sub_tab = ConnPanelTab::Form;
        cx.notify();
    }

    fn reset_or_cancel_form(
        &mut self,
        use_master_detail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !use_master_detail {
            self.status_msg = None;
            self.sub_tab = ConnPanelTab::List;
            cx.notify();
            return;
        }
        if let Some(eid) = self.editing_id {
            let existing = self.app_state.read(cx).connection_by_id(eid).cloned();
            if let Some(conn) = existing {
                self.load_into_form(&conn, false, window, cx);
                return;
            }
        }
        self.start_new_connection(window, cx);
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
                password: if ssh_pass.is_empty() {
                    None
                } else {
                    Some(ssh_pass)
                },
                private_key: if ssh_key.is_empty() {
                    None
                } else {
                    Some(ssh_key)
                },
                passphrase: if ssh_pp.is_empty() {
                    None
                } else {
                    Some(ssh_pp)
                },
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
        self.last_test_elapsed_ms = None;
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
                    services
                        .engine
                        .update_connection(id, &req, "desktop")
                        .await
                } else {
                    services.engine.create_connection(&req, "desktop")
                }
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(profile) => {
                        this.editing_id = Some(profile.id);
                        this.refresh_connections_in_state(cx);
                        this.status_msg =
                            Some((true, format!("已保存连接「{}」", profile.name)));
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
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                this.last_test_elapsed_ms = Some(resp.elapsed_ms);
                this.status_msg = Some((resp.ok, resp.message));
                this.refresh_pool_status(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn test_saved(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.status_msg = None;
        self.last_test_elapsed_ms = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.engine.test_saved_connection(id).await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        this.last_test_elapsed_ms = Some(resp.elapsed_ms);
                        this.status_msg = Some((resp.ok, resp.message));
                    }
                    Err(err) => {
                        this.last_test_elapsed_ms = None;
                        this.status_msg = Some((false, err.message));
                    }
                }
                this.refresh_pool_status(window, cx);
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
                    description: format!(
                        "删除连接「{name}」将同时关闭其连接池。请输入连接名称确认："
                    ),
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
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => {
                    if this.editing_id == Some(id) {
                        this.start_new_connection(window, cx);
                    }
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
        let cur_path = self.archive_path_input.read(cx).value().trim().to_string();
        let (default_dir, suggested_name) = if !cur_path.is_empty() {
            let pb = PathBuf::from(&cur_path);
            let dir = pb
                .parent()
                .filter(|p| p.is_dir())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.app_state.read(cx).default_export_dir());
            let name = pb
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("zql-connections-archive.json")
                .to_string();
            (dir, name)
        } else {
            (
                self.app_state.read(cx).default_export_dir(),
                "zql-connections-archive.json".to_string(),
            )
        };
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested_name));
        let ids: Option<Vec<i64>> = if self.archive_selected_ids.is_empty() {
            None
        } else {
            Some(self.archive_selected_ids.iter().copied().collect())
        };
        let include_mcp = self.archive_include_mcp;

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(chosen_path))) = rx.await else {
                return;
            };
            let path = chosen_path.display().to_string();
            update_weak(&weak, cx, |this, window, cx| {
                this.archive_path_input
                    .update(cx, |i, cx| i.set_value(path.clone(), window, cx));
                this.app_state
                    .update(cx, |s, cx| s.remember_export_dir(&chosen_path, cx));
                this.busy = true;
                this.status_msg = None;
                cx.notify();
            });
            let res = run_on_tokio(async move {
                let opts = ConfigArchiveExportOptions {
                    connection_ids: ids,
                    include_mcp,
                    actor: Some("desktop".into()),
                };
                let archive = services.export_config_archive_with_options(&pass, &opts)?;
                let json = serde_json::to_vec_pretty(&archive)
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                if let Some(parent) = chosen_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                tokio::fs::write(&chosen_path, json)
                    .await
                    .map_err(|e| zql_core::ZqlError::internal(format!("写入归档失败：{e}")))?;
                Ok::<_, zql_core::ZqlError>((path, include_mcp))
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok((p, with_mcp)) => {
                        let suffix = if with_mcp {
                            "（含 MCP 设置与 Agent 配置）"
                        } else {
                            ""
                        };
                        let msg = format!(
                            "已导出加密配置归档（PBKDF2+AES-256-GCM）{suffix}至 {p}"
                        );
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.push_notification(
                                zql_ui_shell::NotificationKind::Success,
                                "导出连接配置归档",
                                msg,
                                Some(p),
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
                services.import_config_archive_with_options(&archive, &pass, &opts).await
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

    /// Build one two-line connection row (`ROW_LIST_TWO_LINE`) shared by both the master-detail
    /// left pane and the narrow standalone list view (`M4`).
    #[allow(clippy::too_many_arguments)]
    fn render_connection_row(
        &self,
        conn: ConnectionProfile,
        kw: &str,
        is_selected: bool,
        is_active: bool,
        is_fav: bool,
        compact_pane: bool,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let cid = conn.id;
        let c_select = conn.clone();
        let c_menu_edit = conn.clone();
        let c_menu_clone = conn.clone();
        let c_del_name = conn.name.clone();
        let busy = self.busy;
        let entity = cx.entity().clone();

        let endpoint_summary = summarize_connection_endpoint(conn.db_type, &conn.jdbc_url);
        let second_line = if !compact_pane && !conn.username.trim().is_empty() {
            format!(
                "{} · {} · {}",
                conn.db_type.label(),
                endpoint_summary,
                conn.username.trim()
            )
        } else {
            format!("{} · {}", conn.db_type.label(), endpoint_summary)
        };

        let more_menu = Button::new(("conn-row-more", cid as usize))
            .ghost()
            .small()
            .compact()
            .icon(IconName::Ellipsis)
            .tooltip("更多操作")
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let e_use = entity.clone();
                let e_test = entity.clone();
                let e_edit = entity.clone();
                let e_clone = entity.clone();
                let e_del = entity.clone();
                let edit_profile = c_menu_edit.clone();
                let clone_profile = c_menu_clone.clone();
                let del_name = c_del_name.clone();

                menu.min_w(px(168.0))
                    .item(
                        PopupMenuItem::new("切换并打开连接")
                            .icon(IconName::Play)
                            .disabled(is_active)
                            .on_click(move |_, _, cx| {
                                e_use.update(cx, |this, cx| {
                                    this.app_state
                                        .update(cx, |s, cx| s.select_connection(cid, cx));
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("测试连接")
                            .icon(IconName::Plug)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                e_test.update(cx, |this, cx| {
                                    this.test_saved(cid, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("编辑连接")
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                let p = edit_profile.clone();
                                e_edit.update(cx, |this, cx| {
                                    this.load_into_form(&p, false, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("复制连接")
                            .icon(IconName::Copy)
                            .on_click(move |_, window, cx| {
                                let p = clone_profile.clone();
                                e_clone.update(cx, |this, cx| {
                                    this.load_into_form(&p, true, window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("删除连接…")
                            .icon(IconName::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                let nm = del_name.clone();
                                e_del.update(cx, |this, cx| {
                                    this.delete_connection(cid, nm, window, cx);
                                });
                            }),
                    )
            });

        let is_online = is_active || self.pooled_conn_ids.contains(&cid);
        let online_dot = if is_online {
            Some(tokens.success)
        } else {
            None
        };
        let has_tls = jdbc_url_has_tls(&conn.jdbc_url);
        let selected_bg = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.14 } else { 0.08 },
        );
        let hover_bg = if is_selected {
            selected_bg
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };

        div()
            .id(("conn-item-row", cid as usize))
            .relative()
            .w_full()
            .min_w_0()
            .min_h(px(ROW_LIST_TWO_LINE))
            .px(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(if is_selected {
                selected_bg
            } else {
                ThemeTokens::transparent()
            })
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.load_into_form(&c_select, false, window, cx);
            }))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(SPACE_XS))
            .when(is_selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(1.5))
                        .top(px(7.0))
                        .bottom(px(7.0))
                        .w(px(3.0))
                        .rounded(px(2.0))
                        .bg(ThemeTokens::color(tokens.primary)),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .child(connection_avatar_with_dot(
                                Some(conn.db_type),
                                Some(conn.environment),
                                online_dot,
                                ICON_LG,
                                tokens,
                            ))
                            .child(matched_text(
                                &conn.name,
                                kw,
                                tokens.text,
                                tokens,
                                FONT_MD,
                                true,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .flex_shrink_0()
                            .when(is_online && !is_active, |d| {
                                d.child(
                                    div()
                                        .size(px(6.0))
                                        .rounded(px(99.0))
                                        .bg(ThemeTokens::color(tokens.success))
                                        .flex_shrink_0(),
                                )
                            })
                            .when(is_active, |d| {
                                d.child(soft_pill("当前", tokens.primary, tokens))
                            })
                            .child(connection_env_badge(conn.environment, &conn.tags, tokens))
                            .when(conn.readonly, |d| d.child(readonly_badge(tokens)))
                            .when(conn.ssh.enabled, |d| {
                                d.child(soft_pill("SSH", tokens.primary, tokens))
                            })
                            .when(has_tls, |d| {
                                d.child(soft_pill("TLS", tokens.success, tokens))
                            })
                            .when(!compact_pane, |d| {
                                d.when_some(conn.group_name.clone(), |d2, g| {
                                    d2.child(neutral_pill(g, tokens))
                                })
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .truncate()
                            .pl(px(ICON_LG + SPACE_SM))
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(second_line),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2XS))
                            .flex_shrink_0()
                            .child(
                                Button::new(("conn-row-fav", cid as usize))
                                    .ghost()
                                    .small()
                                    .compact()
                                    .icon(IconName::Star)
                                    .text_color(ThemeTokens::color(if is_fav {
                                        tokens.warning
                                    } else {
                                        tokens.text_muted
                                    }))
                                    .tooltip(if is_fav { "取消收藏" } else { "收藏连接" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app_state.update(cx, |s, cx| {
                                            s.toggle_favorite_connection(cid, cx);
                                        });
                                    })),
                            )
                            .when(!compact_pane, |d| {
                                d.child(
                                    Button::new(("conn-row-test", cid as usize))
                                        .ghost()
                                        .small()
                                        .icon(IconName::Plug)
                                        .label("测试")
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.test_saved(cid, window, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new(("conn-row-use", cid as usize))
                                    .ghost()
                                    .small()
                                    .when(compact_pane, |b| {
                                        b.compact()
                                            .icon(IconName::Play)
                                            .tooltip("切换并打开此连接")
                                    })
                                    .when(!compact_pane, |b| {
                                        b.icon(IconName::Play)
                                            .label(if is_active { "已激活" } else { "连接" })
                                    })
                                    .disabled(is_active)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app_state
                                            .update(cx, |s, cx| s.select_connection(cid, cx));
                                    })),
                            )
                            .child(more_menu),
                    ),
            )
    }

    fn sorted_filtered_connections(
        &self,
        cx: &Context<Self>,
    ) -> (
        Vec<ConnectionProfile>,
        usize,
        Option<i64>,
        HashSet<i64>,
        String,
    ) {
        let (all_conns, active_conn_id, fav_ids) = {
            let s = self.app_state.read(cx);
            (
                s.connections.clone(),
                s.active_connection_id,
                s.favorite_connection_ids.clone(),
            )
        };
        let total = all_conns.len();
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
        (filtered, total, active_conn_id, fav_ids, kw)
    }

    fn render_list(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (filtered, total, active_id, favs, kw) = self.sorted_filtered_connections(cx);
        let entity = cx.entity().clone();
        let env_label = match self.env_filter {
            None => "全部环境",
            Some(Environment::Dev) => "开发环境",
            Some(Environment::Test) => "测试环境",
            Some(Environment::Prod) => "生产环境",
        };

        let rows: Vec<_> = filtered
            .into_iter()
            .map(|conn| {
                let cid = conn.id;
                let is_active = active_id == Some(cid);
                let is_fav = favs.contains(&cid);
                self.render_connection_row(
                    conn,
                    &kw,
                    self.editing_id == Some(cid),
                    is_active,
                    is_fav,
                    false,
                    tokens,
                    cx,
                )
            })
            .collect();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search_input).small().cleanable(true)),
                    )
                    .child(
                        div().w(px(112.0)).flex_shrink_0().child(
                            Button::new("conn-env-filter")
                                .outline()
                                .small()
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
                            .child(Input::new(&self.group_filter_input).small().cleanable(true)),
                    )
                    .child(
                        Button::new("conn-fav-only")
                            .small()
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
                            .small()
                            .icon(IconName::RefreshCw)
                            .tooltip("刷新连接列表")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_connections_in_state(cx);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(self.render_connection_feedback(ok, msg, tokens, cx))
            })
            .child(if total == 0 {
                PanelEmpty::render(
                    IconName::Database,
                    "尚未配置数据库连接",
                    Some("点击右上角「新建连接」添加第一个数据库连接。".into()),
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
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2XS))
                            .children(rows),
                    )
                    .into_any_element()
            })
    }

    /// Unified 2-column form pane with 6 ordered sections (`M5`–`M9`), independent scroll body,
    /// inline test/save feedback strip right above the sticky bottom `action_bar`.
    fn render_form_pane(
        &self,
        use_master_detail: bool,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_embedded = is_embedded_path_db(self.db_type);
        let active_conn_id = self.app_state.read(cx).active_connection_id;

        // 1. 基本 section: [连接名称 * | 数据库类型 Select] + 驱动模式 segmented control
        let db_type_control = Select::new(&self.db_type_select)
            .id("cf-dbtype-select")
            .title_prefix(format!("{} · ", db_type_monogram(self.db_type)))
            .into_any_element();

        let driver_mode_trough = segmented_trough(tokens).w_full().children(
            DriverMode::ALL.iter().enumerate().map(|(i, &mode)| {
                segmented_text_item(
                    ("cf-drv-mode", i),
                    mode.label(),
                    self.driver_mode == mode,
                    false,
                    tokens,
                )
                .flex_1()
                .px(px(SPACE_SM))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.driver_mode = mode;
                    cx.notify();
                }))
            }),
        );

        let basic_section = form_section("基本", None, tokens)
            .child(
                form_row()
                    .child(labeled_field(
                        "连接名称 *",
                        Input::new(&self.name_input).into_any_element(),
                        None,
                        tokens,
                    ))
                    .child(labeled_field("数据库类型", db_type_control, None, tokens)),
            )
            .child(labeled_field_with_action(
                "驱动模式",
                Button::new("cf-open-driver-runtime")
                    .ghost()
                    .small()
                    .icon(IconName::Layers)
                    .label("管理驱动")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_drivers(window, cx);
                    }))
                    .into_any_element(),
                driver_mode_trough.into_any_element(),
                None,
                tokens,
            ));

        // 2. 连接 section: [主机 | 端口] + [数据库/文件路径 | 默认 Schema] + URL (with 手动编辑 URL Switch)
        let db_field_control: AnyElement = if self.db_type == DbType::Sqlite {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(div().flex_1().min_w_0().child(Input::new(&self.db_name_input)))
                .child(
                    Button::new("cf-browse-sqlite")
                        .secondary()
                        .icon(IconName::FolderOpen)
                        .label("浏览…")
                        .on_click(cx.listener(|_this, _, window, cx| {
                            let rx = cx.prompt_for_paths(PathPromptOptions {
                                files: true,
                                directories: false,
                                multiple: false,
                                prompt: Some("选择 SQLite 数据库文件".into()),
                            });
                            let weak = cx.entity().downgrade();
                            cx.spawn_in(window, async move |_, cx| {
                                if let Ok(Ok(Some(paths))) = rx.await
                                    && let Some(first) = paths.into_iter().next()
                                {
                                    let p = first.to_string_lossy().to_string();
                                    update_weak(&weak, cx, |this, window, cx| {
                                        this.last_synced_db = p.clone();
                                        this.db_name_input.update(cx, |i, cx| {
                                            i.set_value(p, window, cx);
                                        });
                                        if !this.manual_url {
                                            this.sync_url_from_structured_fields(window, cx);
                                        }
                                    });
                                }
                            })
                            .detach();
                        })),
                )
                .into_any_element()
        } else {
            Input::new(&self.db_name_input).into_any_element()
        };

        let manual_url_switch = Switch::new("cf-manual-url-switch")
            .small()
            .checked(self.manual_url)
            .label("手动编辑 URL")
            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                this.manual_url = *checked;
                if !this.manual_url {
                    this.sync_url_from_structured_fields(window, cx);
                } else {
                    cx.notify();
                }
            }));

        let url_hint = if self.manual_url {
            (
                SharedString::from("已开启手动编辑：修改上方主机/端口/数据库不会覆盖当前自定义 URL"),
                tokens.text_muted,
            )
        } else {
            (
                SharedString::from("修改主机、端口或数据库时自动同步生成 JDBC URL；直接编辑输入框将自动转为手动模式"),
                tokens.text_muted,
            )
        };

        let connection_section = form_section("连接", None, tokens)
            .when(!is_embedded, |d| {
                d.child(
                    form_row()
                        .child(labeled_field(
                            "主机 Host",
                            Input::new(&self.host_input).into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            "端口 Port",
                            Input::new(&self.port_input).into_any_element(),
                            None,
                            tokens,
                        )),
                )
            })
            .child(
                form_row()
                    .child(labeled_field(
                        if self.db_type == DbType::Sqlite {
                            "数据库文件路径"
                        } else if self.db_type == DbType::H2 {
                            "H2 目标标识 / 路径"
                        } else {
                            "数据库 / 服务名"
                        },
                        db_field_control,
                        None,
                        tokens,
                    ))
                    .child(labeled_field(
                        "默认 Schema",
                        Input::new(&self.default_schema_input).into_any_element(),
                        None,
                        tokens,
                    )),
            )
            .child(labeled_field_with_action(
                "连接 URL (JDBC URI) *",
                manual_url_switch.into_any_element(),
                Input::new(&self.jdbc_url_input).into_any_element(),
                Some(url_hint),
                tokens,
            ));

        // 3. 认证 section: [用户名 | 密码]
        let auth_section = form_section("认证", None, tokens).child(
            form_row()
                .child(labeled_field(
                    "用户名",
                    Input::new(&self.username_input).into_any_element(),
                    None,
                    tokens,
                ))
                .child(labeled_field(
                    "密码",
                    Input::new(&self.password_input).into_any_element(),
                    if self.editing_id.is_some() {
                        Some("编辑已有连接时留空或保留掩码即不修改原密码".into())
                    } else {
                        None
                    },
                    tokens,
                )),
        );

        // 4. 安全 section (`M8`): 运行环境 semantic 3-tone segmented control + 只读连接 explicit Switch
        let env_trough = segmented_trough(tokens).w_full().children(
            [
                (Environment::Dev, "开发 (DEV)", Some(tokens.success)),
                (Environment::Test, "测试 (TEST)", Some(tokens.env_test)),
                (Environment::Prod, "生产 (PROD)", Some(tokens.danger)),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (env, lbl, tone))| {
                segmented_tone_item(
                    ("cf-env-seg", i),
                    lbl,
                    self.environment == env,
                    tone,
                    tokens,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.environment = env;
                    cx.notify();
                }))
            }),
        );

        let env_hint_color = match self.environment {
            Environment::Prod => tokens.danger,
            Environment::Test => tokens.env_test,
            Environment::Dev => tokens.text_muted,
        };

        let readonly_control = div()
            .h(px(CONTROL_MD))
            .px(px(SPACE_MD))
            .rounded(ThemeTokens::radius_md())
            .bg(if self.readonly {
                ThemeTokens::color_alpha(
                    tokens.readonly_accent,
                    if tokens.mode.is_dark() { 0.14 } else { 0.08 },
                )
            } else {
                control_well_bg(tokens)
            })
            .border_1()
            .border_color(ThemeTokens::color(if self.readonly {
                tokens.readonly_accent
            } else {
                tokens.border_strong
            }))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(
                Switch::new("cf-ro-switch")
                    .checked(self.readonly)
                    .color(ThemeTokens::color(tokens.readonly_accent))
                    .label(if self.readonly {
                        "已启用只读保护"
                    } else {
                        "未启用（允许写入）"
                    })
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.readonly = *checked;
                        cx.notify();
                    })),
            )
            .when(self.readonly, |d| d.child(readonly_badge(tokens)));

        let security_section = form_section("安全", None, tokens).child(
            form_row()
                .child(
                    form_cell()
                        .child(field_label("运行环境", tokens))
                        .child(env_trough)
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(env_hint_color))
                                .child("生产环境执行写操作或 DDL 时需输入完整连接名二次确认"),
                        ),
                )
                .child(labeled_field(
                    "只读连接",
                    readonly_control.into_any_element(),
                    Some("开启后由 ExecutionGuard 拦截一切写入与 DDL".into()),
                    tokens,
                )),
        );

        // 5. 组织 section: [分组 | 标签] + 备注描述 + 初始化 SQL
        let org_section = form_section("组织", None, tokens)
            .child(
                form_row()
                    .child(labeled_field(
                        "分组",
                        Input::new(&self.group_input).into_any_element(),
                        None,
                        tokens,
                    ))
                    .child(labeled_field(
                        "标签",
                        Input::new(&self.tags_input).into_any_element(),
                        None,
                        tokens,
                    )),
            )
            .child(labeled_field(
                "备注描述",
                Input::new(&self.desc_input).into_any_element(),
                None,
                tokens,
            ))
            .child(labeled_field(
                "初始化 SQL（新建物理连接时自动执行，可选）",
                div()
                    .h(px(68.0))
                    .child(Editor::new(&self.init_sql_editor).h_full().bordered(true))
                    .into_any_element(),
                None,
                tokens,
            ));

        // 6. SSH 隧道（可折叠） section
        let ssh_auth_trough = segmented_trough(tokens).w_full().children(
            [
                (SshAuthMode::Password, "密码认证"),
                (SshAuthMode::PrivateKey, "私钥认证"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (mode, lbl))| {
                segmented_text_item(
                    ("cf-ssh-auth-seg", i),
                    lbl,
                    self.ssh_auth_mode == mode,
                    false,
                    tokens,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ssh_auth_mode = mode;
                    cx.notify();
                }))
            }),
        );

        let mut ssh_header = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD));
        if self.ssh_expanded {
            ssh_header = ssh_header
                .pb(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border));
        }

        let mut ssh_card = settings_card(tokens);
        if self.ssh_enabled {
            ssh_card = ssh_card
                .border_l_2()
                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.55));
        }
        let ssh_section = ssh_card
            .child(
                ssh_header
                    .child(
                        div()
                            .id("cf-ssh-fold-header")
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ssh_expanded = !this.ssh_expanded;
                                cx.notify();
                            }))
                            .child(
                                Icon::new(if self.ssh_expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(ICON_SM))
                                .text_color(ThemeTokens::color(if self.ssh_enabled {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                })),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_LG))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child("SSH 隧道"),
                            )
                            .when(self.ssh_enabled, |d| {
                                d.child(soft_pill("安全通道已启用", tokens.primary, tokens))
                            }),
                    )
                    .child(
                        Switch::new("cf-ssh-enable-switch")
                            .small()
                            .checked(self.ssh_enabled)
                            .label("启用 SSH 跳板隧道")
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.ssh_enabled = *checked;
                                if *checked {
                                    this.ssh_expanded = true;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(self.ssh_expanded, |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_LG))
                        .when(!self.ssh_enabled, |d2| {
                            d2.child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("开启右上角「启用 SSH 跳板隧道」后，连接将通过 SSH 端口转发建立。"),
                            )
                        })
                        .child(
                            form_row()
                                .child(labeled_field(
                                    "SSH 主机",
                                    Input::new(&self.ssh_host_input)
                                        .disabled(!self.ssh_enabled)
                                        .into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    "SSH 端口",
                                    Input::new(&self.ssh_port_input)
                                        .disabled(!self.ssh_enabled)
                                        .into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    "SSH 用户名",
                                    Input::new(&self.ssh_user_input)
                                        .disabled(!self.ssh_enabled)
                                        .into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    "SSH 认证方式",
                                    ssh_auth_trough.into_any_element(),
                                    None,
                                    tokens,
                                )),
                        )
                        .when(self.ssh_auth_mode == SshAuthMode::Password, |d2| {
                            d2.child(
                                form_row()
                                    .child(labeled_field(
                                        "SSH 密码",
                                        Input::new(&self.ssh_pass_input)
                                            .disabled(!self.ssh_enabled)
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        "预期服务器指纹 (SHA256)",
                                        Input::new(&self.ssh_fingerprint_input)
                                            .disabled(!self.ssh_enabled)
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .when(self.ssh_auth_mode == SshAuthMode::PrivateKey, |d2| {
                            d2.child(labeled_field(
                                "PEM / OpenSSH 私钥内容",
                                div()
                                    .h(px(76.0))
                                    .child(Editor::new(&self.ssh_key_editor).h_full().bordered(true))
                                    .into_any_element(),
                                None,
                                tokens,
                            ))
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "私钥口令 (Passphrase)",
                                        Input::new(&self.ssh_passphrase_input)
                                            .disabled(!self.ssh_enabled)
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                    .child(labeled_field(
                                        "预期服务器指纹 (SHA256)",
                                        Input::new(&self.ssh_fingerprint_input)
                                            .disabled(!self.ssh_enabled)
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    )),
                            )
                        })
                        .child(
                            Switch::new("cf-ssh-skip-host-switch")
                                .small()
                                .disabled(!self.ssh_enabled)
                                .checked(self.ssh_skip_host_key)
                                .color(ThemeTokens::color(tokens.warning))
                                .label("跳过 SSH 主机指纹校验（仅限受信任内网环境）")
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.ssh_skip_host_key = *checked;
                                    cx.notify();
                                })),
                        )
                        .when(self.ssh_enabled && self.ssh_skip_host_key, |d2| {
                            d2.child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child("⚠ 已关闭 SSH 主机指纹核验：存在中间人攻击风险，生产跳板机建议填写 SHA256 指纹。"),
                            )
                        }),
                )
            });

        let draft_url_str = self.jdbc_url_input.read(cx).value().to_string();
        let draft_has_tls = jdbc_url_has_tls(&draft_url_str);
        let draft_tags: Vec<String> = self
            .tags_input
            .read(cx)
            .value()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let form_mode_header = use_master_detail.then(|| {
            let title = match self.editing_id {
                Some(_) => {
                    let cur_name = self.name_input.read(cx).value();
                    if cur_name.trim().is_empty() {
                        "编辑数据库连接".to_string()
                    } else {
                        format!("编辑连接 · {cur_name}")
                    }
                }
                None => "新建数据库连接".to_string(),
            };
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .truncate()
                                .text_size(px(FONT_LG))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(title),
                        )
                        .child(db_type_badge(self.db_type, tokens))
                        .child(connection_env_badge(self.environment, &draft_tags, tokens))
                        .when(self.readonly, |d| d.child(readonly_badge(tokens)))
                        .when(self.ssh_enabled, |d| {
                            d.child(soft_pill("SSH", tokens.primary, tokens))
                        })
                        .when(draft_has_tls, |d| {
                            d.child(soft_pill("TLS", tokens.success, tokens))
                        }),
                )
                .when_some(
                    self.editing_id.filter(|eid| active_conn_id != Some(*eid)),
                    |d, eid| {
                        d.child(
                            Button::new("conn-form-activate-cur")
                                .ghost()
                                .small()
                                .icon(IconName::Play)
                                .label("切入工作台")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app_state
                                        .update(cx, |s, cx| s.select_connection(eid, cx));
                                })),
                        )
                    },
                )
        });

        let cancel_label = if !use_master_detail {
            "取消"
        } else if self.editing_id.is_some() {
            "还原修改"
        } else {
            "重置"
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("conn-form-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_LG))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(MGMT_CONTENT_MAX_W))
                            .mx_auto()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_LG))
                            .pb(px(SPACE_LG))
                            .when_some(form_mode_header, |d, hdr| d.child(hdr))
                            .child(basic_section)
                            .child(connection_section)
                            .child(auth_section)
                            .child(security_section)
                            .child(org_section)
                            .child(ssh_section),
                    ),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_SM))
                        .border_t_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .bg(ThemeTokens::color(tokens.surface))
                        .child(self.render_connection_feedback(ok, msg, tokens, cx)),
                )
            })
            .child(
                action_bar(tokens)
                    .child(
                        Button::new("cf-test-draft")
                            .outline()
                            .icon(IconName::Plug)
                            .label("测试连接")
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.test_draft(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Button::new("cf-cancel-reset")
                                    .ghost()
                                    .label(cancel_label)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.reset_or_cancel_form(use_master_detail, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("cf-save")
                                    .primary()
                                    .icon(IconName::Save)
                                    .label("保存连接")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_archive(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let selected_count = self.archive_selected_ids.len();

        let conflict_trough = segmented_trough(tokens).w_full().children(
            [
                (ConfigArchiveConflictStrategy::Skip, "跳过同名", false),
                (ConfigArchiveConflictStrategy::Rename, "自动重命名", false),
                (ConfigArchiveConflictStrategy::Overwrite, "覆盖原连接", true),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (strategy, lbl, is_danger))| {
                segmented_text_item(
                    ("arch-conflict-seg", i),
                    lbl,
                    self.archive_conflict_strategy == strategy,
                    is_danger,
                    tokens,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.archive_conflict_strategy = strategy;
                    cx.notify();
                }))
            }),
        );

        let mcp_switch_box = div()
            .h(px(CONTROL_MD))
            .px(px(SPACE_MD))
            .rounded(ThemeTokens::radius_md())
            .bg(control_well_bg(tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_strong))
            .flex()
            .items_center()
            .child(
                Switch::new("arch-include-mcp-switch")
                    .checked(self.archive_include_mcp)
                    .label("包含 MCP 服务与 Agent 授权")
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.archive_include_mcp = *checked;
                        cx.notify();
                    })),
            );

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("conn-archive-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px(px(SPACE_XL))
                    .py(px(SPACE_LG))
                    .child(
                        centered_content()
                            .child(
                                form_section(
                                    "归档文件与加密口令",
                                    Some(
                                        "使用 PBKDF2-HMAC-SHA256 (210,000 次迭代) + AES-256-GCM 加密连接配置与凭据，口令至少 12 位字符。"
                                            .into(),
                                    ),
                                    tokens,
                                )
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            "归档文件路径 (.json) *",
                                            Input::new(&self.archive_path_input).into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            "加密 / 解密口令（至少 12 位） *",
                                            Input::new(&self.archive_passphrase_input)
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                ),
                            )
                            .child(
                                form_section(
                                    "导出范围与导入策略",
                                    Some(
                                        if selected_count == 0 {
                                            "未勾选特定连接时默认导出全部连接。".into()
                                        } else {
                                            format!("当前已勾选 {selected_count} 个连接用于导出。")
                                                .into()
                                        },
                                    ),
                                    tokens,
                                )
                                .when(!connections.is_empty(), |d| {
                                    d.child(
                                        labeled_field_with_action(
                                            "选择要导出的连接（留空则导出全部）",
                                            Button::new("arch-clear-sel")
                                                .ghost()
                                                .small()
                                                .label("清空选择")
                                                .disabled(selected_count == 0)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.archive_selected_ids.clear();
                                                    cx.notify();
                                                }))
                                                .into_any_element(),
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(SPACE_SM))
                                                .children(connections.into_iter().map(|c| {
                                                    let cid = c.id;
                                                    let sel =
                                                        self.archive_selected_ids.contains(&cid);
                                                    Button::new(("arch-sel", cid as usize))
                                                        .small()
                                                        .label(c.name)
                                                        .when(sel, |b| b.secondary())
                                                        .when(!sel, |b| b.outline())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !this
                                                                    .archive_selected_ids
                                                                    .remove(&cid)
                                                                {
                                                                    this.archive_selected_ids
                                                                        .insert(cid);
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                }))
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ),
                                    )
                                })
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            "导入同名连接冲突策略",
                                            conflict_trough.into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            "附加系统配置",
                                            mcp_switch_box.into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                ),
                            ),
                    ),
            )
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_SM))
                        .border_t_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .bg(ThemeTokens::color(tokens.surface))
                        .child(self.render_connection_feedback(ok, msg, tokens, cx)),
                )
            })
            .child(
                action_bar(tokens)
                    .child(
                        Button::new("arch-import-btn")
                            .outline()
                            .icon(IconName::Upload)
                            .label("从文件导入归档")
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_archive(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                Button::new("arch-cancel-btn")
                                    .ghost()
                                    .label("返回")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sub_tab = ConnPanelTab::List;
                                        this.status_msg = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("arch-export-btn")
                                    .primary()
                                    .icon(IconName::Download)
                                    .label("导出加密归档")
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_archive(window, cx);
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
        let Some(ov) = &self.driver_overview else {
            return PanelLoading::render("正在检测本地驱动运行时…", tokens).into_any_element();
        };
        let java = ov
            .java_version
            .as_deref()
            .unwrap_or("首次安装外置 JDBC 驱动时自动按需下载 Java 17");
        let agent_missing = ov.jdbc_agent_jar.is_none();
        let busy = self.driver_busy();
        let jdbc_rows = ov.entries.iter().enumerate().filter_map(|(i, entry)| {
            let db = entry.db_type;
            let artifact = default_maven_artifact(db)?;
            let companions = companion_maven_artifacts(db);
            let has_primary = entry
                .matched_jdbc_jars
                .iter()
                .any(|name| matches_jdbc_jar(db, Path::new(name)));
            let missing_companions: Vec<&str> = companions
                .iter()
                .filter(|c| {
                    !entry.matched_jdbc_jars.iter().any(|name| {
                        matches_companion_jdbc_jar(db, &c.artifact_id, Path::new(name))
                    })
                })
                .map(|c| c.artifact_id.as_str())
                .collect();
            let installed = has_primary && missing_companions.is_empty();
            let ready = installed && ov.jdbc_agent_ready;
            let progress = self
                .driver_install
                .as_ref()
                .filter(|(active, _)| *active == db)
                .map(|(_, phase)| phase.clone());
            let error = self.driver_errors.get(&db);
            let label = if db == DbType::SqlServer {
                "SQL Server（可选 JDBC）".to_owned()
            } else {
                entry.label.clone()
            };
            let detail = if installed {
                entry.matched_jdbc_jars.join("、")
            } else if has_primary && !missing_companions.is_empty() {
                format!(
                    "{}（缺少字符集扩展 {}）",
                    entry.matched_jdbc_jars.join("、"),
                    missing_companions.join("、")
                )
            } else if !entry.matched_jdbc_jars.is_empty() {
                format!(
                    "{}（缺少主驱动 {}）",
                    entry.matched_jdbc_jars.join("、"),
                    artifact.artifact_id
                )
            } else if !companions.is_empty() {
                let names = std::iter::once(artifact.artifact_id.as_str())
                    .chain(companions.iter().map(|c| c.artifact_id.as_str()))
                    .collect::<Vec<_>>()
                    .join(" + ");
                format!("{names}  ·  {}", artifact.version)
            } else {
                format!("{}  ·  {}", artifact.artifact_id, artifact.version)
            };
            let mut row = flat_row(tokens).flex_shrink_0().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2XS))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(tinted_badge(
                                db_type_monogram(db),
                                tokens.dialect_accent(db),
                                tokens,
                            ))
                            .child(
                                div()
                                    .text_size(px(FONT_MD))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(ThemeTokens::color(tokens.text))
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .overflow_hidden()
                            .truncate()
                            .child(detail),
                    )
                    .when_some(progress.clone(), |d, phase| {
                        d.child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.primary))
                                .child(phase),
                        )
                    })
                    .when_some(error.filter(|_| !ready), |d, message| {
                        d.child(
                            div()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.danger))
                                .child(message.clone()),
                        )
                    }),
            );
            if progress.is_some() {
                row = row.child(
                    Button::new(("drv-cancel", i))
                        .ghost()
                        .small()
                        .label("取消")
                        .on_click(cx.listener(move |this, _, _, _| {
                            let coordinator = this.services.ops.coordinator.clone();
                            crate::runtime::tokio_handle().spawn(async move {
                                coordinator.cancel(&format!("driver-{}", db.code())).await;
                            });
                        })),
                );
            } else if ready {
                row = row.child(soft_pill("已就绪", tokens.success, tokens));
            } else if agent_missing {
                row = row.child(neutral_pill("代理不可用", tokens));
            } else {
                let action = if error.is_some() {
                    "重试安装"
                } else if installed {
                    "安装 Java 运行时"
                } else if has_primary && !missing_companions.is_empty() {
                    "补全组件"
                } else {
                    "下载并安装"
                };
                row = row.child(
                    Button::new(("drv-prepare", i))
                        .secondary()
                        .small()
                        .icon(IconName::Download)
                        .label(action)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.prepare_driver(db, window, cx);
                        })),
                );
            }
            Some(row)
        });

        let native_pills = ov
            .entries
            .iter()
            .filter(|entry| entry.native_builtin)
            .map(|entry| {
                tinted_badge(
                    format!("{} · {} 纯 Rust 内置", db_type_monogram(entry.db_type), entry.label),
                    tokens.dialect_accent(entry.db_type),
                    tokens,
                )
            });

        let mut env_section = form_section("运行环境与组件目录", None, tokens)
            .child(
                flat_row(tokens)
                    .child(
                        div()
                            .text_size(px(FONT_MD))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child("Java 运行时"),
                    )
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(java.to_string()),
                    ),
            )
            .when(!agent_missing, |d| {
                d.child(
                    flat_row(tokens)
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child("隔离 JDBC 代理 (zql-jdbc-agent)"),
                        )
                        .child(soft_pill("随应用内置", tokens.success, tokens)),
                )
            });

        for (title, path, count) in [
            (
                "JDBC 驱动目录",
                ov.jdbc_drivers_dir.clone(),
                ov.installed_jdbc_jars.len(),
            ),
            (
                "独立原生 Agent 目录",
                ov.agents_dir.clone(),
                ov.installed_external_agents.len(),
            ),
        ] {
            let path_display = path.clone();
            env_section = env_section.child(
                flat_row(tokens)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2XS))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(title),
                                    )
                                    .child(neutral_pill(format!("{count} 个组件"), tokens)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(path_display),
                            ),
                    )
                    .child(
                        Button::new(title)
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .label("复制路径")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                this.driver_feedback =
                                    Some((true, format!("已复制{title}路径")));
                                cx.notify();
                            })),
                    ),
            );
        }

        div()
            .id("conn-drivers-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px(px(SPACE_XL))
            .py(px(SPACE_LG))
            .child(
                centered_content()
                    .when_some(self.driver_feedback.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, tokens))
                    })
                    .child(
                        form_section(
                            "纯 Rust 内置驱动",
                            Some("零外部依赖开箱即用，默认优先路由至内置原生驱动。".into()),
                            tokens,
                        )
                        .child(div().flex().flex_wrap().gap(px(SPACE_SM)).children(native_pills)),
                    )
                    .child(
                        form_section(
                            "按需外置 JDBC 驱动",
                            Some(
                                "首次连接时自动下载所需组件，也可提前从 Maven Central 安装或从右上角导入本地 JAR。"
                                    .into(),
                            ),
                            tokens,
                        )
                        .when(agent_missing, |d| {
                            d.child(inline_feedback_banner(
                                false,
                                "缺少内置 JDBC 代理，请重新安装 ZQL。",
                                tokens,
                            ))
                        })
                        .child(div().flex().flex_col().children(jdbc_rows)),
                    )
                    .child(env_section),
            )
            .into_any_element()
    }

    fn render_master_detail(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (filtered, total, active_conn_id, fav_ids, kw) = self.sorted_filtered_connections(cx);
        let entity = cx.entity().clone();
        let env_label = match self.env_filter {
            None => "全部环境",
            Some(Environment::Dev) => "DEV",
            Some(Environment::Test) => "TEST",
            Some(Environment::Prod) => "PROD",
        };

        let mut list_items = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2XS))
            .px(px(SPACE_SM))
            .py(px(SPACE_SM));
        for conn in filtered {
            let cid = conn.id;
            let is_editing = self.editing_id == Some(cid);
            let is_active = active_conn_id == Some(cid);
            let is_fav = fav_ids.contains(&cid);
            list_items = list_items.child(self.render_connection_row(
                conn, &kw, is_editing, is_active, is_fav, true, tokens, cx,
            ));
        }

        // Cool-slate master pane + 1px hairline right divider (`M3`)
        let left_pane = div()
            .w(px(MASTER_LIST_PANE_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(SPACE_MD))
                    .py(px(SPACE_MD))
                    .bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_SM))
                    .child(Input::new(&self.search_input).small().cleanable(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                Button::new("conn-md-env-filter")
                                    .outline()
                                    .small()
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
                                    .small()
                                    .icon(IconName::Star)
                                    .label("收藏")
                                    .when(self.favorites_only, |b| b.secondary())
                                    .when(!self.favorites_only, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.favorites_only = !this.favorites_only;
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("conn-md-refresh")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("刷新连接列表与连接池状态")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh_connections_in_state(cx);
                                        this.refresh_pool_status(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(if total == 0 {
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

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(ThemeTokens::color(tokens.surface))
            .overflow_hidden()
            .child(self.render_form_pane(true, tokens, cx));

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(left_pane)
            .child(right_pane)
    }

    /// 3-tier connection test & feedback banner:
    /// 1) Success (`ok == true`): emerald left rail + message + monospace latency pill;
    /// 2) `501` / External JDBC driver diagnostic: amber diagnostic banner + 1-click jump to Drivers;
    /// 3) Failure (`ok == false`): crimson danger rail + message + copy button.
    fn render_connection_feedback(
        &self,
        ok: bool,
        message: String,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let is_diag = !ok && is_driver_or_501_diagnostic(&message);
        let accent = if ok {
            tokens.success
        } else if is_diag {
            tokens.warning
        } else {
            tokens.danger
        };
        let (fg, bg, border) = tokens.badge_tint(accent);
        let icon = if ok {
            IconName::CircleCheck
        } else if is_diag {
            IconName::Layers
        } else {
            IconName::CircleAlert
        };
        let msg_copy = message.clone();
        let elapsed = self.last_test_elapsed_ms;

        let mut row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(bg)
            .border_1()
            .border_l_2()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .child(
                        Icon::new(icon)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(fg),
                    )
                    .when(is_diag, |d| d.child(soft_pill("501 / 驱动诊断", tokens.warning, tokens)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(FONT_SM))
                            .text_color(fg)
                            .when(!is_diag, |d| d.truncate())
                            .child(message),
                    ),
            );

        let mut right = div().flex().items_center().gap(px(SPACE_XS)).flex_shrink_0();
        if let Some(ms) = elapsed {
            right = right.child(mono_code_pill(format!("{ms} ms"), tokens));
        }
        if is_diag {
            right = right.child(
                Button::new("cf-diag-open-drivers")
                    .secondary()
                    .small()
                    .icon(IconName::Layers)
                    .label("前往驱动管理")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_drivers(window, cx);
                    })),
            );
        } else if !ok {
            right = right.child(
                Button::new("cf-feedback-copy")
                    .ghost()
                    .small()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip("复制错误详情")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(msg_copy.clone()));
                    }),
            );
        }
        row = row.child(right);
        row
    }
}

impl Render for ConnectionsPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, conn_count, explorer_collapsed, explorer_width) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.connections.len(),
                st.explorer_collapsed,
                st.explorer_width,
            )
        };
        let viewport_w: f32 = window.viewport_size().width.into();
        let explorer_w = if explorer_collapsed {
            0.0
        } else {
            explorer_width + SHELL_INSET
        };
        let panel_avail_w = viewport_w - SHELL_INSET * 2.0 - explorer_w - MGMT_NAV_WIDTH;
        let use_master_detail =
            viewport_w >= 1100.0 && panel_avail_w >= MASTER_DETAIL_MIN_PANEL_WIDTH;

        // Top `panel_toolbar` (`M2`): removes redundant instructional text; keeps single `.primary()`
        // per viewport (in master-detail, bottom `保存连接` is the sole `.primary()`, so `+ 新建连接`
        // uses `.secondary()`).
        let top_toolbar = match self.sub_tab {
            ConnPanelTab::List | ConnPanelTab::Form if use_master_detail => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .min_w_0()
                        .child(neutral_pill(format!("共 {conn_count} 个连接"), &tokens)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .flex_shrink_0()
                        .child(
                            Button::new("conn-open-drivers")
                                .ghost()
                                .small()
                                .icon(IconName::Layers)
                                .label("驱动管理")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_drivers(window, cx);
                                })),
                        )
                        .child(
                            Button::new("conn-open-archive")
                                .ghost()
                                .small()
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
                                .secondary()
                                .small()
                                .icon(IconName::Plus)
                                .label("新建连接")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_new_connection(window, cx);
                                })),
                        ),
                ),
            ConnPanelTab::List => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(neutral_pill(format!("共 {conn_count} 个连接"), &tokens))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .flex_shrink_0()
                        .child(
                            Button::new("conn-open-drivers")
                                .ghost()
                                .small()
                                .icon(IconName::Layers)
                                .label("驱动管理")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_drivers(window, cx);
                                })),
                        )
                        .child(
                            Button::new("conn-open-archive")
                                .ghost()
                                .small()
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
                                .small()
                                .icon(IconName::Plus)
                                .label("新建连接")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_new_connection(window, cx);
                                })),
                        ),
                ),
            ConnPanelTab::Form => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            Button::new("conn-back-list-form")
                                .ghost()
                                .small()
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
            ConnPanelTab::Archive => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            Button::new("conn-back-list-arch")
                                .ghost()
                                .small()
                                .icon(IconName::ChevronLeft)
                                .label("返回连接列表")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = ConnPanelTab::List;
                                    this.status_msg = None;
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
            ConnPanelTab::Drivers => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            Button::new("conn-back-list-drv")
                                .ghost()
                                .small()
                                .icon(IconName::ChevronLeft)
                                .label(if self.driver_return_tab == ConnPanelTab::Form && !use_master_detail {
                                    "返回连接编辑"
                                } else {
                                    "返回连接管理"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sub_tab = this.driver_return_tab;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_MD))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child("驱动运行时管理"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            Button::new("drv-import-jdbc")
                                .secondary()
                                .small()
                                .icon(IconName::Upload)
                                .label("导入本地 JAR")
                                .loading(self.driver_importing)
                                .disabled(self.driver_busy())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.import_driver_jar(window, cx);
                                })),
                        )
                        .child(
                            Button::new("conn-refresh-drivers")
                                .ghost()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("刷新检测")
                                .loading(self.driver_refreshing)
                                .disabled(self.driver_busy())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.driver_feedback = None;
                                    this.driver_errors.clear();
                                    this.refresh_driver_overview(window, cx);
                                })),
                        ),
                ),
        };

        let content = match self.sub_tab {
            ConnPanelTab::List | ConnPanelTab::Form if use_master_detail => {
                self.render_master_detail(&tokens, cx).into_any_element()
            }
            ConnPanelTab::List => self.render_list(&tokens, cx).into_any_element(),
            ConnPanelTab::Form => self
                .render_form_pane(false, &tokens, cx)
                .into_any_element(),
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
            .child(top_toolbar)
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
impl ConnWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}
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
    fn summarizes_connection_endpoints_concisely_for_two_line_rows() {
        assert_eq!(
            summarize_connection_endpoint(
                DbType::Sqlite,
                "jdbc:sqlite:/var/folders/tmp/zql-seed/orders.db"
            ),
            "orders.db"
        );
        assert_eq!(
            summarize_connection_endpoint(DbType::Sqlite, "jdbc:sqlite::memory:"),
            ":memory:"
        );
        assert_eq!(
            summarize_connection_endpoint(
                DbType::PostgreSql,
                "jdbc:postgresql://db.local:5432/app?sslmode=require"
            ),
            "db.local:5432/app"
        );
        assert_eq!(
            summarize_connection_endpoint(
                DbType::SqlServer,
                "jdbc:sqlserver://ms.local:1433;databaseName=sales;encrypt=true"
            ),
            "ms.local:1433/sales"
        );
        assert_eq!(
            summarize_connection_endpoint(
                DbType::Oracle,
                "jdbc:oracle:thin:@//ora.local:1521/ORCLPDB1"
            ),
            "ora.local:1521/ORCLPDB1"
        );
    }

    #[test]
    fn parses_structured_jdbc_fields_without_losing_components() {
        assert_eq!(
            parse_structured_jdbc_fields(
                DbType::PostgreSql,
                "jdbc:postgresql://10.0.0.8:15432/orders?sslmode=require"
            ),
            ("10.0.0.8".into(), "15432".into(), "orders".into())
        );
        assert_eq!(
            parse_structured_jdbc_fields(
                DbType::SqlServer,
                "jdbc:sqlserver://sql.internal:1433;databaseName=erp"
            ),
            ("sql.internal".into(), "1433".into(), "erp".into())
        );
        assert_eq!(
            parse_structured_jdbc_fields(DbType::Sqlite, "jdbc:sqlite:/tmp/orders.db"),
            (String::new(), String::new(), "/tmp/orders.db".into())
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
        assert_eq!(
            filter_connections(&list, "shop", Some(Environment::Prod), "核心").len(),
            1
        );
        assert_eq!(
            filter_connections(&list, "shop", Some(Environment::Dev), "").len(),
            0
        );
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

    #[test]
    fn detects_tls_urls_and_501_driver_diagnostics() {
        assert!(jdbc_url_has_tls(
            "jdbc:postgresql://db.local:5432/app?sslmode=require"
        ));
        assert!(jdbc_url_has_tls(
            "jdbc:sqlserver://ms.local:1433;databaseName=erp;encrypt=true"
        ));
        assert!(!jdbc_url_has_tls("jdbc:postgresql://localhost:5432/demo"));

        assert!(is_driver_or_501_diagnostic("HTTP 501: 外置 JDBC 驱动未安装"));
        assert!(is_driver_or_501_diagnostic("缺少 Oracle JDBC 驱动 JAR"));
        assert!(!is_driver_or_501_diagnostic("密码认证失败 (28P01)"));
    }
}
