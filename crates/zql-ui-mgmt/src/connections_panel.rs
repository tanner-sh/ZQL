use crate::i18n::connections::{
    ConnectionsMsg, format_cloned_connection_name, format_component_count, format_connection_count,
    format_connection_deleted, format_connection_saved, format_copied_dir_path,
    format_delete_connection_description, format_delete_connection_title, format_driver_jar_list,
    format_driver_missing_companions, format_driver_missing_primary, format_edit_connection_header,
    format_imported_jdbc_driver, format_imported_jre_runtime, format_native_builtin_pill,
    is_driver_or_501_diagnostic_message,
};
use crate::runtime::{read_picked_file_bytes, request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        collapsible::Collapsible,
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use zql_client::{FilePickOptions, FileSource, PickedFile, WorkbenchClient};
use zql_core::driver_artifacts::{
    companion_maven_artifacts, default_maven_artifact, matches_companion_jdbc_jar,
    matches_companion_jdbc_jar_name, matches_jdbc_jar, matches_jdbc_jar_name,
};
use zql_core::dto::TestConnectionRequest;
use zql_core::i18n::{Locale, current_locale};
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, DriverRuntimeOverview, Environment,
    ErrorCode, JavaRuntimeSource, PASSWORD_MASK, SshAuthMode, SshTunnelConfig, ZqlError,
};
#[cfg(all(test, not(target_family = "wasm")))]
use zql_core::ZqlResult;
#[cfg(all(test, not(target_family = "wasm")))]
use zql_store::ConnectionSecrets;
use zql_ui_shell::{
    AppState, CONTROL_MD, CONTROL_SM, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, ICON_LG,
    ICON_SM, MGMT_CONTENT_MAX_W, PanelEmpty, PanelLoading, ROW_LIST_TWO_LINE, SHELL_INSET,
    SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, SelectTone,
    SettingsSection, ThemeMode, ThemeTokens, ToneSelectItem, WorkbenchEvent, action_bar,
    centered_content, connection_avatar, connection_avatar_with_dot, connection_env_badge,
    control_well_bg, db_type_badge_for, db_type_icon, db_type_monogram, field_label, flat_row,
    form_cell, form_row, inline_feedback_banner, inline_spinner, is_staging_tags, labeled_field,
    labeled_field_with_action, matched_text, mono_code_badge, neutral_badge, panel_toolbar,
    readonly_badge_for, section_group, selection_rail, settings_card, styled_form_select,
    tinted_badge, zql_icon_button,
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
        DbType::Dameng => format!("jdbc:dm://{h}:{}", if p.is_empty() { "5236" } else { p }),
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

/// Detect whether `jdbc_url` uses a non-standard / descriptor syntax (such as Oracle TNS
/// `(DESCRIPTION=...)` or `tcps:` URLs) that cannot safely round-trip through structured fields,
/// so the form should open in `manual_url = true` mode.
pub fn url_requires_manual_mode(db_type: DbType, jdbc_url: &str) -> bool {
    let raw = jdbc_url.trim();
    if raw.is_empty() {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("description=") || lower.contains("tcps:") {
        return true;
    }
    if db_type == DbType::Oracle && !lower.contains('@') {
        return true;
    }
    false
}

/// Extract extra driver/TLS parameters from an existing JDBC URL so editing Host/Port/Database
/// preserves security options such as `?sslmode=verify-full` or `;encrypt=true`.
pub fn extract_url_extra_params(db_type: DbType, jdbc_url: &str) -> Option<String> {
    let raw = jdbc_url.trim();
    if raw.is_empty() {
        return None;
    }
    match db_type {
        DbType::SqlServer => {
            let after_scheme = raw.split_once("://").map(|(_, r)| r).unwrap_or(raw);
            let mut extra = Vec::new();
            for seg in after_scheme.split(';').skip(1) {
                let s = seg.trim();
                if s.is_empty() {
                    continue;
                }
                if let Some((k, _)) = s.split_once('=')
                    && (k.trim().eq_ignore_ascii_case("databaseName")
                        || k.trim().eq_ignore_ascii_case("database"))
                {
                    continue;
                }
                extra.push(s);
            }
            if extra.is_empty() {
                None
            } else {
                Some(format!(";{}", extra.join(";")))
            }
        }
        DbType::Sqlite => {
            let without = raw.strip_prefix("jdbc:").unwrap_or(raw);
            let path = without.strip_prefix("sqlite:").unwrap_or(without);
            path.find('?').map(|pos| path[pos..].to_string())
        }
        DbType::H2 => {
            let without = raw.strip_prefix("jdbc:").unwrap_or(raw);
            let target = without.strip_prefix("h2:").unwrap_or(without);
            target.find(';').map(|pos| target[pos..].to_string())
        }
        DbType::Oracle => {
            let after_at = raw.split_once('@').map(|(_, r)| r).unwrap_or(raw);
            after_at.find('?').map(|pos| after_at[pos..].to_string())
        }
        _ => {
            let after_scheme = raw.split_once("://").map(|(_, r)| r).unwrap_or(raw);
            after_scheme
                .find(['?', ';'])
                .map(|pos| after_scheme[pos..].to_string())
        }
    }
}

/// Rebuild a JDBC URL from structured fields while preserving any existing extra query/semicolon
/// parameters (TLS/SSL flags, timeouts, driver attributes) and Oracle SID syntax.
pub fn rebuild_jdbc_url_preserving_params(
    db_type: DbType,
    current_url: &str,
    host: &str,
    port: &str,
    database: &str,
) -> String {
    let extra = extract_url_extra_params(db_type, current_url);
    // Preserve Oracle legacy SID format (`@host:port:SID`) when the original URL used SID rather than `@//host:port/service`.
    let base = if db_type == DbType::Oracle {
        let trimmed = current_url.trim();
        let after_at = trimmed.split_once('@').map(|(_, r)| r).unwrap_or("");
        let is_legacy_sid = !after_at.is_empty()
            && !after_at.starts_with("//")
            && !trimmed.to_ascii_lowercase().contains("description=");
        if is_legacy_sid {
            let h = if host.trim().is_empty() {
                "localhost"
            } else {
                host.trim()
            };
            let p = if port.trim().is_empty() {
                "1521"
            } else {
                port.trim()
            };
            let sid = if database.trim().is_empty() {
                "ORCL"
            } else {
                database.trim()
            };
            format!("jdbc:oracle:thin:@{h}:{p}:{sid}")
        } else {
            build_structured_jdbc_url(db_type, host, port, database)
        }
    } else {
        build_structured_jdbc_url(db_type, host, port, database)
    };

    match extra {
        Some(suffix) => match db_type {
            DbType::Sqlite if database.contains('?') => base,
            DbType::H2 if database.contains(';') => base,
            _ => format!("{base}{suffix}"),
        },
        None => base,
    }
}

/// Normalize SSH port (`0` resolves to default port `22`).
fn norm_ssh_port(port: u16) -> u16 {
    if port == 0 { 22 } else { port }
}

fn norm_opt_trimmed(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

/// Returns `true` when a draft connection edit targets a different database dialect, URL, or
/// username than the persisted `saved` profile (used to prevent leaking stored passwords).
pub fn connection_db_target_changed(saved: &ConnectionProfile, draft: &ConnectionRequest) -> bool {
    saved.db_type != draft.db_type
        || saved.jdbc_url.trim() != draft.jdbc_url.trim()
        || saved.username.trim() != draft.username.trim()
}

/// Returns `true` when a draft SSH tunnel config toggles SSH on/off or changes the SSH host,
/// normalized port (`0 -> 22`), username, host-key verification policy, or pinned fingerprint
/// relative to the persisted `saved` profile (`P1-06`).
pub fn connection_ssh_target_changed(
    saved: &ConnectionProfile,
    draft_ssh: &SshTunnelConfig,
) -> bool {
    if saved.ssh.enabled != draft_ssh.enabled {
        return true;
    }
    if !draft_ssh.enabled {
        return false;
    }
    saved.ssh.host.trim() != draft_ssh.host.trim()
        || norm_ssh_port(saved.ssh.port) != norm_ssh_port(draft_ssh.port)
        || saved.ssh.username.trim() != draft_ssh.username.trim()
        || saved.ssh.skip_host_key_check != draft_ssh.skip_host_key_check
        || norm_opt_trimmed(saved.ssh.server_fingerprint.as_deref())
            != norm_opt_trimmed(draft_ssh.server_fingerprint.as_deref())
}

#[cfg(all(test, not(target_family = "wasm")))]
fn ssh_tunnel_changed_for_db(
    saved: &ConnectionProfile,
    draft_ssh: Option<&SshTunnelConfig>,
) -> bool {
    match draft_ssh {
        Some(ssh) => connection_ssh_target_changed(saved, ssh),
        None => saved.ssh.enabled,
    }
}

/// Safely resolve masked credentials for testing an edited connection draft.
/// Rejects backfilling decrypted secrets from the store whenever the target DB endpoint,
/// SSH tunnel routing, or SSH host-key verification policy changed relative to `saved` (`P1-06`).
#[cfg(all(test, not(target_family = "wasm")))]
pub(crate) fn resolve_draft_test_credentials(
    saved: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    req: &mut ConnectionRequest,
    locale: Locale,
) -> ZqlResult<()> {
    let ssh_changed = ssh_tunnel_changed_for_db(saved, req.ssh.as_ref());
    if req.password.as_deref() == Some("") {
        req.password = None;
    } else if req.password.as_deref() == Some(PASSWORD_MASK) {
        let has_stored_pw = secrets.password.as_deref().is_some_and(|p| !p.is_empty());
        if has_stored_pw && (connection_db_target_changed(saved, req) || ssh_changed) {
            return Err(ZqlError::bad_request(
                ConnectionsMsg::ErrReenterDbPasswordOnTargetChange.get(locale),
            ));
        }
        req.password = secrets.password.clone();
    }

    if let Some(ref mut ssh) = req.ssh {
        if ssh.password.as_deref() == Some("") {
            ssh.password = None;
        }
        if ssh.private_key.as_deref() == Some("") {
            ssh.private_key = None;
        }
        if ssh.passphrase.as_deref() == Some("") {
            ssh.passphrase = None;
        }
        if ssh.enabled {
            let needs_stored_ssh_pw = ssh.password.as_deref() == Some(PASSWORD_MASK)
                && secrets
                    .ssh_password
                    .as_deref()
                    .is_some_and(|s| !s.is_empty());
            let needs_stored_ssh_key = ssh.private_key.as_deref() == Some(PASSWORD_MASK)
                && secrets
                    .ssh_private_key
                    .as_deref()
                    .is_some_and(|s| !s.is_empty());
            let needs_stored_ssh_pp = ssh.passphrase.as_deref() == Some(PASSWORD_MASK)
                && secrets
                    .ssh_passphrase
                    .as_deref()
                    .is_some_and(|s| !s.is_empty());

            if (needs_stored_ssh_pw || needs_stored_ssh_key || needs_stored_ssh_pp)
                && connection_ssh_target_changed(saved, ssh)
            {
                return Err(ZqlError::bad_request(
                    ConnectionsMsg::ErrReenterSshSecretOnTargetChange.get(locale),
                ));
            }
            if ssh.password.as_deref() == Some(PASSWORD_MASK) {
                ssh.password = secrets.ssh_password.clone();
            }
            if ssh.private_key.as_deref() == Some(PASSWORD_MASK) {
                ssh.private_key = secrets.ssh_private_key.clone();
            }
            if ssh.passphrase.as_deref() == Some(PASSWORD_MASK) {
                ssh.passphrase = secrets.ssh_passphrase.clone();
            }
        }
    }
    Ok(())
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
    is_driver_or_501_diagnostic_message(message)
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
    locale: Locale,
}

impl DbTypeSelectItem {
    fn all(locale: Locale) -> Vec<Self> {
        DbType::ALL
            .iter()
            .copied()
            .map(|db_type| Self { db_type, locale })
            .collect()
    }

    fn index_of(db_type: DbType) -> usize {
        DbType::ALL.iter().position(|&d| d == db_type).unwrap_or(0)
    }
}

impl SearchableListItem for DbTypeSelectItem {
    type Value = DbType;

    fn title(&self) -> SharedString {
        self.db_type.label_for(self.locale).into()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_dark = cx.theme().mode.is_dark();
        let tokens = ThemeTokens::for_mode(if is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        });
        div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(connection_avatar(Some(self.db_type), None, 20.0, &tokens))
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .text_color(cx.theme().foreground)
                    .child(self.db_type.label_for(self.locale)),
            )
    }

    fn value(&self) -> &Self::Value {
        &self.db_type
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty()
            || self
                .db_type
                .label_for(self.locale)
                .to_lowercase()
                .contains(&q)
            || self.db_type.code().to_lowercase().contains(&q)
            || db_type_monogram(self.db_type).to_lowercase().contains(&q)
    }
}

#[derive(Clone, Debug)]
struct DriverModeSelectItem {
    mode: DriverMode,
    locale: Locale,
}

impl DriverModeSelectItem {
    fn all(locale: Locale) -> Vec<Self> {
        DriverMode::ALL
            .iter()
            .copied()
            .map(|mode| Self { mode, locale })
            .collect()
    }

    fn index_of(mode: DriverMode) -> usize {
        DriverMode::ALL.iter().position(|&m| m == mode).unwrap_or(0)
    }

    fn description(mode: DriverMode, locale: Locale) -> &'static str {
        match mode {
            DriverMode::Auto => ConnectionsMsg::DriverModeDescAuto.get(locale),
            DriverMode::Native => ConnectionsMsg::DriverModeDescNative.get(locale),
            DriverMode::ExternalAgent => ConnectionsMsg::DriverModeDescExternalAgent.get(locale),
            DriverMode::JdbcAgent => ConnectionsMsg::DriverModeDescJdbcAgent.get(locale),
        }
    }
}

impl SearchableListItem for DriverModeSelectItem {
    type Value = DriverMode;

    fn title(&self) -> SharedString {
        self.mode.label_for(self.locale).into()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_dark = cx.theme().mode.is_dark();
        let tokens = ThemeTokens::for_mode(if is_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(FONT_MD))
                    .text_color(cx.theme().foreground)
                    .child(self.mode.label_for(self.locale)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(Self::description(self.mode, self.locale)),
            )
    }

    fn value(&self) -> &Self::Value {
        &self.mode
    }
}

fn build_environment_select_items(
    locale: Locale,
    tokens: &ThemeTokens,
) -> Vec<ToneSelectItem<Environment>> {
    vec![
        ToneSelectItem::new(Environment::Dev, ConnectionsMsg::EnvSegmentDev.get(locale))
            .tone(SelectTone::SemanticDot(tokens.success)),
        ToneSelectItem::new(
            Environment::Test,
            ConnectionsMsg::EnvSegmentTest.get(locale),
        )
        .tone(SelectTone::SemanticDot(tokens.env_test)),
        ToneSelectItem::new(
            Environment::Prod,
            ConnectionsMsg::EnvSegmentProd.get(locale),
        )
        .tone(SelectTone::Danger),
    ]
}

fn build_ssh_auth_select_items(locale: Locale) -> Vec<PlainSelectItem<SshAuthMode>> {
    vec![
        PlainSelectItem::new(
            SshAuthMode::Password,
            ConnectionsMsg::SshAuthPassword.get(locale),
        ),
        PlainSelectItem::new(
            SshAuthMode::PrivateKey,
            ConnectionsMsg::SshAuthPrivateKey.get(locale),
        ),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnPanelTab {
    List,
    Form,
    Drivers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JreImportKind {
    Archive,
    Directory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConnectionFormSnapshot {
    db_type: DbType,
    driver_mode: DriverMode,
    environment: Environment,
    readonly: bool,
    manual_url: bool,
    name: String,
    host: String,
    port: String,
    db_name: String,
    jdbc_url: String,
    username: String,
    password: String,
    clear_db_password: bool,
    group: String,
    tags: String,
    default_schema: String,
    init_sql: String,
    desc: String,
    ssh_enabled: bool,
    ssh_auth_mode: SshAuthMode,
    ssh_skip_host_key: bool,
    ssh_host: String,
    ssh_port: String,
    ssh_user: String,
    ssh_pass: String,
    clear_ssh_password: bool,
    ssh_key: String,
    clear_ssh_key: bool,
    ssh_passphrase: String,
    clear_ssh_passphrase: bool,
    ssh_fingerprint: String,
}

/// Detect the target database dialect from a local JDBC driver or companion JAR filename.
fn detect_driver_db_type_from_jar_name(file_name: &str) -> Option<DbType> {
    DbType::ALL.iter().copied().find(|&db| {
        if matches_jdbc_jar_name(db, file_name) {
            return true;
        }
        companion_maven_artifacts(db)
            .iter()
            .any(|c| matches_companion_jdbc_jar_name(db, &c.artifact_id, file_name))
    })
}

/// Connections CRUD + SSH Tunnel editor + Tiered Driver Runtime panel.
/// (Encrypted config archive export/import lives under System Settings -> 配置与归档.)
pub struct ConnectionsPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    sub_tab: ConnPanelTab,
    driver_overview: Option<DriverRuntimeOverview>,
    driver_return_tab: ConnPanelTab,
    driver_refreshing: bool,
    driver_install: Option<(DbType, String)>,
    jre_import_phase: Option<String>,
    driver_errors: std::collections::HashMap<DbType, String>,
    driver_importing: bool,
    driver_feedback: Option<(bool, String)>,

    // List filters
    search_input: Entity<InputState>,
    group_filter_input: Entity<InputState>,
    env_filter: Option<Environment>,
    env_filter_select: Entity<SelectState<SearchableVec<EnvFilterSelectItem>>>,
    favorites_only: bool,

    // Add / Edit connection form
    editing_id: Option<i64>,
    form_generation: u64,
    db_type: DbType,
    db_type_select: Entity<SelectState<SearchableVec<DbTypeSelectItem>>>,
    driver_mode: DriverMode,
    driver_mode_select: Entity<SelectState<SearchableVec<DriverModeSelectItem>>>,
    environment: Environment,
    env_select: Entity<SelectState<SearchableVec<ToneSelectItem<Environment>>>>,
    last_synced_theme_mode: ThemeMode,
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
    has_saved_db_password: bool,
    clear_db_password: bool,
    group_input: Entity<InputState>,
    tags_input: Entity<InputState>,
    default_schema_input: Entity<InputState>,
    init_sql_editor: Entity<EditorState>,
    desc_input: Entity<InputState>,

    // SSH Tunnel fields (collapsible)
    ssh_expanded: bool,
    ssh_enabled: bool,
    ssh_auth_mode: SshAuthMode,
    ssh_auth_select: Entity<SelectState<SearchableVec<PlainSelectItem<SshAuthMode>>>>,
    ssh_skip_host_key: bool,
    ssh_host_input: Entity<InputState>,
    ssh_port_input: Entity<InputState>,
    ssh_user_input: Entity<InputState>,
    ssh_pass_input: Entity<InputState>,
    has_saved_ssh_password: bool,
    clear_ssh_password: bool,
    ssh_key_input: Entity<TextareaState>,
    has_saved_ssh_key: bool,
    clear_ssh_key: bool,
    ssh_passphrase_input: Entity<InputState>,
    has_saved_ssh_passphrase: bool,
    clear_ssh_passphrase: bool,
    ssh_fingerprint_input: Entity<InputState>,

    // Unsaved draft tracking
    form_baseline: Option<ConnectionFormSnapshot>,

    // Live pool online indicator + Feedback
    pooled_conn_ids: HashSet<i64>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    last_test_elapsed_ms: Option<u64>,
    _subs: Vec<Subscription>,
}

impl ConnectionsPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (locale, initial_tokens) = {
            let st = app_state.read(cx);
            (st.locale(), st.tokens())
        };
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ConnectionsMsg::SearchPlaceholder.get(locale))
                .clean_on_escape()
        });
        let group_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ConnectionsMsg::GroupFilterPlaceholder.get(locale))
                .clean_on_escape()
        });

        let env_filter_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_env_filter_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let sub_env_filter = cx.subscribe_in(
            &env_filter_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<EnvFilterSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(env)) = ev {
                    this.env_filter = *env;
                    cx.notify();
                }
            },
        );

        let initial_db_type = DbType::PostgreSql;
        let initial_db_ix = DbTypeSelectItem::index_of(initial_db_type);
        let db_type_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(DbTypeSelectItem::all(locale)),
                Some(IndexPath::new(initial_db_ix)),
                window,
                cx,
            )
            .searchable(true)
        });
        let initial_driver_mode = DriverMode::Auto;
        let driver_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(DriverModeSelectItem::all(locale)),
                Some(IndexPath::new(DriverModeSelectItem::index_of(
                    initial_driver_mode,
                ))),
                window,
                cx,
            )
            .searchable(false)
        });
        let env_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_environment_select_items(locale, &initial_tokens)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });
        let ssh_auth_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(build_ssh_auth_select_items(locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(false)
        });

        let initial_host = "localhost".to_string();
        let initial_port = "5432".to_string();
        let initial_db = "demo".to_string();
        let initial_url =
            build_structured_jdbc_url(initial_db_type, &initial_host, &initial_port, &initial_db);

        let host_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ConnectionsMsg::HostPlaceholder.get(locale))
                .default_value(initial_host.clone())
        });
        let port_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ConnectionsMsg::PortPlaceholder.get(locale))
                .default_value(initial_port.clone())
        });
        let db_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ConnectionsMsg::DatabasePlaceholder.get(locale))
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
        let sub2 = cx.subscribe_in(
            &group_filter_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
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
        let sub_driver_mode = cx.subscribe_in(
            &driver_mode_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<DriverModeSelectItem>>, _, cx| {
                let SelectEvent::Confirm(Some(new_mode)) = ev else {
                    return;
                };
                if this.driver_mode != *new_mode {
                    this.driver_mode = *new_mode;
                    cx.notify();
                }
            },
        );
        let sub_env = cx.subscribe_in(
            &env_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<ToneSelectItem<Environment>>>, _, cx| {
                let SelectEvent::Confirm(Some(new_env)) = ev else {
                    return;
                };
                if this.environment != *new_env {
                    this.environment = *new_env;
                    cx.notify();
                }
            },
        );
        let sub_ssh_auth = cx.subscribe_in(
            &ssh_auth_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<SshAuthMode>>>, _, cx| {
                let SelectEvent::Confirm(Some(new_mode)) = ev else {
                    return;
                };
                if this.ssh_auth_mode != *new_mode {
                    this.ssh_auth_mode = *new_mode;
                    cx.notify();
                }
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
        let sub_lang = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.sync_localized_controls(*locale, window, cx);
                    cx.notify();
                }
            },
        );
        let sub_app_state = cx.observe_in(&app_state, window, |this, app_state, window, cx| {
            if app_state.read(cx).pending_new_connection {
                app_state.update(cx, |s, _| s.pending_new_connection = false);
                this.request_new_connection(window, cx);
            }
            let (theme_mode, locale, tokens) = {
                let st = app_state.read(cx);
                (st.theme_mode, st.locale(), st.tokens())
            };
            if this.last_synced_theme_mode != theme_mode {
                this.last_synced_theme_mode = theme_mode;
                let cur_env = this.environment;
                this.env_select.update(cx, |select, cx| {
                    select.set_items(
                        SearchableVec::new(build_environment_select_items(locale, &tokens)),
                        window,
                        cx,
                    );
                    select.set_selected_value(&cur_env, window, cx);
                });
            }
            cx.notify();
        });

        let mut view = Self {
            client,
            app_state,
            sub_tab: ConnPanelTab::List,
            driver_overview: None,
            driver_return_tab: ConnPanelTab::List,
            driver_refreshing: false,
            driver_install: None,
            jre_import_phase: None,
            driver_errors: Default::default(),
            driver_importing: false,
            driver_feedback: None,
            search_input,
            group_filter_input,
            env_filter: None,
            env_filter_select,
            favorites_only: false,
            editing_id: None,
            form_generation: 0,
            db_type: initial_db_type,
            db_type_select,
            driver_mode: initial_driver_mode,
            driver_mode_select,
            environment: Environment::Dev,
            env_select,
            last_synced_theme_mode: initial_tokens.mode,
            readonly: false,
            manual_url: false,
            last_synced_host: initial_host,
            last_synced_port: initial_port,
            last_synced_db: initial_db,
            last_synced_url: initial_url,
            name_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(ConnectionsMsg::NamePlaceholder.get(locale))
            }),
            host_input,
            port_input,
            db_name_input,
            jdbc_url_input,
            username_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::UsernamePlaceholder.get(locale))
            }),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::PasswordPlaceholder.get(locale))
                    .masked(true)
            }),
            has_saved_db_password: false,
            clear_db_password: false,
            group_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::GroupPlaceholder.get(locale))
            }),
            tags_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(ConnectionsMsg::TagsPlaceholder.get(locale))
            }),
            default_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::DefaultSchemaPlaceholder.get(locale))
            }),
            init_sql_editor: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(false)
                    .soft_wrap(true)
                    .default_value("")
            }),
            desc_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::DescriptionPlaceholder.get(locale))
            }),
            ssh_expanded: false,
            ssh_enabled: false,
            ssh_auth_mode: SshAuthMode::Password,
            ssh_auth_select,
            ssh_skip_host_key: false,
            ssh_host_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshHostPlaceholder.get(locale))
            }),
            ssh_port_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("22")
                    .default_value("22")
            }),
            ssh_user_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshUserPlaceholder.get(locale))
            }),
            ssh_pass_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshPasswordPlaceholder.get(locale))
                    .masked(true)
            }),
            has_saved_ssh_password: false,
            clear_ssh_password: false,
            ssh_key_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshPrivateKeyPlaceholder.get(locale))
                    .rows(3)
            }),
            has_saved_ssh_key: false,
            clear_ssh_key: false,
            ssh_passphrase_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshPassphrasePlaceholder.get(locale))
                    .masked(true)
            }),
            has_saved_ssh_passphrase: false,
            clear_ssh_passphrase: false,
            ssh_fingerprint_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ConnectionsMsg::SshFingerprintPlaceholder.get(locale))
            }),
            form_baseline: None,
            pooled_conn_ids: HashSet::new(),
            busy: false,
            status_msg: None,
            last_test_elapsed_ms: None,
            _subs: vec![
                sub1,
                sub2,
                sub_env_filter,
                sub_db_type,
                sub_driver_mode,
                sub_env,
                sub_ssh_auth,
                sub_host,
                sub_port,
                sub_db,
                sub_url,
                sub_lang,
                sub_app_state,
            ],
        };
        view.form_baseline = Some(view.capture_form_snapshot(cx));
        // Opened through a "new connection" entry point: a fresh panel already holds a blank form.
        let shared_state = view.app_state.clone();
        if shared_state.read(cx).pending_new_connection {
            shared_state.update(cx, |s, _| s.pending_new_connection = false);
            view.sub_tab = ConnPanelTab::Form;
        }
        view.refresh_pool_status(window, cx);
        view
    }

    fn sync_localized_controls(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (input, msg) in [
            (&self.search_input, ConnectionsMsg::SearchPlaceholder),
            (
                &self.group_filter_input,
                ConnectionsMsg::GroupFilterPlaceholder,
            ),
            (&self.name_input, ConnectionsMsg::NamePlaceholder),
            (&self.host_input, ConnectionsMsg::HostPlaceholder),
            (&self.port_input, ConnectionsMsg::PortPlaceholder),
            (&self.db_name_input, ConnectionsMsg::DatabasePlaceholder),
            (&self.username_input, ConnectionsMsg::UsernamePlaceholder),
            (&self.password_input, ConnectionsMsg::PasswordPlaceholder),
            (&self.group_input, ConnectionsMsg::GroupPlaceholder),
            (&self.tags_input, ConnectionsMsg::TagsPlaceholder),
            (
                &self.default_schema_input,
                ConnectionsMsg::DefaultSchemaPlaceholder,
            ),
            (&self.desc_input, ConnectionsMsg::DescriptionPlaceholder),
            (&self.ssh_host_input, ConnectionsMsg::SshHostPlaceholder),
            (&self.ssh_user_input, ConnectionsMsg::SshUserPlaceholder),
            (&self.ssh_pass_input, ConnectionsMsg::SshPasswordPlaceholder),
            (
                &self.ssh_passphrase_input,
                ConnectionsMsg::SshPassphrasePlaceholder,
            ),
            (
                &self.ssh_fingerprint_input,
                ConnectionsMsg::SshFingerprintPlaceholder,
            ),
        ] {
            let placeholder = msg.get(locale);
            input.update(cx, |state, cx| {
                state.set_placeholder(placeholder, window, cx);
            });
        }

        let ssh_key_placeholder = ConnectionsMsg::SshPrivateKeyPlaceholder.get(locale);
        self.ssh_key_input.update(cx, |state, cx| {
            state.set_placeholder(ssh_key_placeholder, window, cx);
        });

        let current_env_filter = self.env_filter;
        self.env_filter_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(build_env_filter_items(locale)),
                window,
                cx,
            );
            select.set_selected_value(&current_env_filter, window, cx);
        });

        let current_db_type = self.db_type;
        self.db_type_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(DbTypeSelectItem::all(locale)),
                window,
                cx,
            );
            select.set_selected_value(&current_db_type, window, cx);
        });

        let current_driver_mode = self.driver_mode;
        self.driver_mode_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(DriverModeSelectItem::all(locale)),
                window,
                cx,
            );
            select.set_selected_value(&current_driver_mode, window, cx);
        });

        let current_env = self.environment;
        let tokens = self.app_state.read(cx).tokens();
        self.last_synced_theme_mode = tokens.mode;
        self.env_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(build_environment_select_items(locale, &tokens)),
                window,
                cx,
            );
            select.set_selected_value(&current_env, window, cx);
        });

        let current_ssh_auth = self.ssh_auth_mode;
        self.ssh_auth_select.update(cx, |select, cx| {
            select.set_items(
                SearchableVec::new(build_ssh_auth_select_items(locale)),
                window,
                cx,
            );
            select.set_selected_value(&current_ssh_auth, window, cx);
        });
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
        let url = rebuild_jdbc_url_preserving_params(
            self.db_type,
            &self.last_synced_url,
            &host,
            &port,
            &db,
        );
        self.set_url_programmatically(url, window, cx);
        cx.notify();
    }

    fn capture_form_snapshot(&self, cx: &Context<Self>) -> ConnectionFormSnapshot {
        ConnectionFormSnapshot {
            db_type: self.db_type,
            driver_mode: self.driver_mode,
            environment: self.environment,
            readonly: self.readonly,
            manual_url: self.manual_url,
            name: self.name_input.read(cx).value().to_string(),
            host: self.host_input.read(cx).value().to_string(),
            port: self.port_input.read(cx).value().to_string(),
            db_name: self.db_name_input.read(cx).value().to_string(),
            jdbc_url: self.jdbc_url_input.read(cx).value().to_string(),
            username: self.username_input.read(cx).value().to_string(),
            password: self.password_input.read(cx).value().to_string(),
            clear_db_password: self.clear_db_password,
            group: self.group_input.read(cx).value().to_string(),
            tags: self.tags_input.read(cx).value().to_string(),
            default_schema: self.default_schema_input.read(cx).value().to_string(),
            init_sql: self.init_sql_editor.read(cx).value().to_string(),
            desc: self.desc_input.read(cx).value().to_string(),
            ssh_enabled: self.ssh_enabled,
            ssh_auth_mode: self.ssh_auth_mode,
            ssh_skip_host_key: self.ssh_skip_host_key,
            ssh_host: self.ssh_host_input.read(cx).value().to_string(),
            ssh_port: self.ssh_port_input.read(cx).value().to_string(),
            ssh_user: self.ssh_user_input.read(cx).value().to_string(),
            ssh_pass: self.ssh_pass_input.read(cx).value().to_string(),
            clear_ssh_password: self.clear_ssh_password,
            ssh_key: self.ssh_key_input.read(cx).value().to_string(),
            clear_ssh_key: self.clear_ssh_key,
            ssh_passphrase: self.ssh_passphrase_input.read(cx).value().to_string(),
            clear_ssh_passphrase: self.clear_ssh_passphrase,
            ssh_fingerprint: self.ssh_fingerprint_input.read(cx).value().to_string(),
        }
    }

    fn is_form_dirty(&self, cx: &Context<Self>) -> bool {
        self.form_baseline
            .as_ref()
            .is_some_and(|base| *base != self.capture_form_snapshot(cx))
    }

    fn reset_secret_fields_after_save(
        &mut self,
        profile: &ConnectionProfile,
        has_db_password: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.has_saved_db_password = has_db_password;
        self.clear_db_password = false;
        self.password_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value(if has_db_password { PASSWORD_MASK } else { "" }, window, cx);
        });
        self.has_saved_ssh_password = profile.ssh.has_password;
        self.clear_ssh_password = false;
        self.ssh_pass_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value(
                if profile.ssh.has_password {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.has_saved_ssh_key = profile.ssh.has_private_key;
        self.clear_ssh_key = false;
        self.ssh_key_input.update(cx, |i, cx| {
            i.set_value(
                if profile.ssh.has_private_key {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.has_saved_ssh_passphrase = profile.ssh.has_passphrase;
        self.clear_ssh_passphrase = false;
        self.ssh_passphrase_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value(
                if profile.ssh.has_passphrase {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
    }

    fn request_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.is_form_dirty(cx) {
            self.start_new_connection(window, cx);
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: ConnectionsMsg::ConfirmDiscardDraftTitle.get(locale).into(),
                    description: ConnectionsMsg::ConfirmDiscardDraftDesc.get(locale).into(),
                    confirm_label: ConnectionsMsg::ConfirmDiscardDraftBtn.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_some() {
                update_weak(&weak, cx, |this, window, cx| {
                    this.start_new_connection(window, cx);
                });
            }
        })
        .detach();
    }

    fn request_load_into_form(
        &mut self,
        conn: ConnectionProfile,
        as_clone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        if !as_clone && self.editing_id == Some(conn.id) && self.sub_tab == ConnPanelTab::Form {
            return;
        }
        if !as_clone && self.editing_id == Some(conn.id) && !self.is_form_dirty(cx) {
            self.sub_tab = ConnPanelTab::Form;
            cx.notify();
            return;
        }
        if !self.is_form_dirty(cx) {
            self.load_into_form(&conn, as_clone, window, cx);
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: ConnectionsMsg::ConfirmDiscardDraftTitle.get(locale).into(),
                    description: ConnectionsMsg::ConfirmDiscardDraftDesc.get(locale).into(),
                    confirm_label: ConnectionsMsg::ConfirmDiscardDraftBtn.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_some() {
                update_weak(&weak, cx, |this, window, cx| {
                    this.load_into_form(&conn, as_clone, window, cx);
                });
            }
        })
        .detach();
    }

    fn on_db_type_selected(&mut self, new_dt: DbType, window: &mut Window, cx: &mut Context<Self>) {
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

        self.set_structured_fields_programmatically(
            next_host.clone(),
            next_port.clone(),
            next_db.clone(),
            window,
            cx,
        );
        if !self.manual_url {
            // Switching dialect rebuilds a clean dialect-specific URL instead of carrying over
            // incompatible query/semicolon parameters from the previous dialect.
            let url = build_structured_jdbc_url(new_dt, &next_host, &next_port, &next_db);
            self.set_url_programmatically(url, window, cx);
        }
        cx.notify();
    }

    fn refresh_connections_in_state(&self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(list) = client.connections().list().await else {
                return;
            };
            update_weak(&weak, cx, |this, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.set_connections(list, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_pool_status(&self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(ov) = client.connections().pool_overview().await else {
                return;
            };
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
        self.driver_install.is_some()
            || self.jre_import_phase.is_some()
            || self.driver_importing
            || self.driver_refreshing
    }

    fn refresh_driver_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.driver_busy() {
            return;
        }
        self.driver_refreshing = true;
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.system().driver_overview().await;
            update_weak(&weak, cx, |this, _, cx| {
                this.driver_refreshing = false;
                match res {
                    Ok(overview) => this.driver_overview = Some(overview),
                    Err(err) => this.driver_feedback = Some((false, err.message)),
                }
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
        let locale = self.app_state.read(cx).locale();
        self.driver_feedback = None;
        self.driver_errors.remove(&db);
        let initial_phase = ConnectionsMsg::DriverCheckingComponents
            .get(locale)
            .to_owned();
        self.driver_install = Some((db, initial_phase));
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let handle = match client
                .system()
                .install_driver(Some(db), Some("jdbc".to_string()))
                .await
            {
                Ok(h) => h,
                Err(err) => {
                    update_weak(&weak, cx, |this, window, cx| {
                        this.driver_install = None;
                        this.driver_errors.insert(db, err.message);
                        this.refresh_driver_overview(window, cx);
                    });
                    return;
                }
            };
            let op_id = handle.operation_id;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                let snap = match client.ops().active_operations(None).await {
                    Ok(s) => s,
                    Err(_) => break,
                };
                if let Some(op) = snap.items.into_iter().find(|it| it.id == op_id) {
                    let phase = op
                        .phase
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(op.title);
                    update_weak(&weak, cx, |this, _, cx| {
                        this.driver_install = Some((db, phase));
                        cx.notify();
                    });
                } else {
                    break;
                }
            }
            update_weak(&weak, cx, |this, window, cx| {
                this.driver_install = None;
                this.refresh_driver_overview(window, cx);
            });
        })
        .detach();
    }

    fn import_driver_jar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.driver_busy() {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.driver_importing = true;
        self.driver_feedback = None;
        cx.notify();
        let platform = self.app_state.read(cx).platform().clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let picked = platform
                .pick_file(
                    FilePickOptions::new(ConnectionsMsg::SelectJdbcDriverJarPrompt.get(locale))
                        .with_extensions(["jar"]),
                )
                .await;
            let result = match picked {
                Ok(Some(file)) => {
                    let file_name = FileSource::from(file.clone()).file_name();
                    match detect_driver_db_type_from_jar_name(&file_name) {
                        Some(db) => {
                            const MAX_JAR_BYTES: u64 = 128 * 1024 * 1024;
                            match read_picked_file_bytes(&platform, file, MAX_JAR_BYTES).await {
                                Ok((name, bytes)) => Some(
                                    client
                                        .system()
                                        .import_driver_jar(db, name, bytes, None)
                                        .await
                                        .map(|_| db),
                                ),
                                Err(err) => Some(Err(err)),
                            }
                        }
                        None => Some(Err(ZqlError::bad_request(
                            ConnectionsMsg::ErrUnrecognizedDriverJar.get(locale),
                        ))),
                    }
                }
                Ok(None) => None,
                Err(err) => Some(Err(err)),
            };
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.driver_importing = false;
                match result {
                    Some(Ok(db)) => {
                        this.driver_errors.remove(&db);
                        this.driver_feedback = Some((
                            true,
                            format_imported_jdbc_driver(db.label_for(cur_locale), cur_locale),
                        ));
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

    fn import_driver_jre(
        &mut self,
        kind: JreImportKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.driver_busy() {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.driver_importing = true;
        self.driver_feedback = None;
        cx.notify();
        let platform = self.app_state.read(cx).platform().clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let result = match kind {
                JreImportKind::Archive => {
                    let picked = platform
                        .pick_file(
                            FilePickOptions::new(
                                ConnectionsMsg::SelectJreArchivePrompt.get(locale),
                            )
                            .with_extensions(["tar.gz", "tgz", "zip", "gz"]),
                        )
                        .await;
                    match picked {
                        Ok(Some(file)) => {
                            update_weak(&weak, cx, |this, _, cx| {
                                this.driver_importing = false;
                                this.jre_import_phase = Some(
                                    ConnectionsMsg::JreImportingChecking.get(locale).to_owned(),
                                );
                                cx.notify();
                            });
                            const MAX_JRE_BYTES: u64 = 512 * 1024 * 1024;
                            match read_picked_file_bytes(&platform, file, MAX_JRE_BYTES).await {
                                Ok((name, bytes)) => Some(
                                    client.system().import_jre_archive(name, bytes, None).await,
                                ),
                                Err(err) => Some(Err(err)),
                            }
                        }
                        Ok(None) => None,
                        Err(err) => Some(Err(err)),
                    }
                }
                JreImportKind::Directory => {
                    let picked = platform
                        .pick_directory(ConnectionsMsg::SelectJreDirectoryPrompt.get(locale))
                        .await;
                    match picked {
                        Ok(Some(dir)) => {
                            update_weak(&weak, cx, |this, _, cx| {
                                this.driver_importing = false;
                                this.jre_import_phase = Some(
                                    ConnectionsMsg::JreImportingChecking.get(locale).to_owned(),
                                );
                                cx.notify();
                            });
                            Some(client.system().import_jre_directory(dir).await)
                        }
                        Ok(None) => None,
                        Err(err) => Some(Err(err)),
                    }
                }
            };
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.driver_importing = false;
                this.jre_import_phase = None;
                match result {
                    Some(Ok(overview)) => {
                        this.driver_errors.clear();
                        let version = overview.java_version.clone();
                        this.driver_overview = Some(overview);
                        this.driver_feedback = Some((
                            true,
                            format_imported_jre_runtime(version.as_deref(), cur_locale),
                        ));
                    }
                    Some(Err(err)) => {
                        this.driver_feedback = Some((false, err.message));
                        this.refresh_driver_overview(window, cx);
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form_generation = self.form_generation.wrapping_add(1);
        self.editing_id = None;
        self.db_type = DbType::PostgreSql;
        let pg_ix = DbTypeSelectItem::index_of(DbType::PostgreSql);
        self.db_type_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(pg_ix)), window, cx)
        });
        self.driver_mode = DriverMode::Auto;
        self.driver_mode_select.update(cx, |s, cx| {
            s.set_selected_index(
                Some(IndexPath::new(DriverModeSelectItem::index_of(
                    DriverMode::Auto,
                ))),
                window,
                cx,
            )
        });
        self.environment = Environment::Dev;
        self.env_select.update(cx, |s, cx| {
            s.set_selected_value(&Environment::Dev, window, cx)
        });
        self.readonly = false;
        self.manual_url = false;
        self.has_saved_db_password = false;
        self.clear_db_password = false;
        self.has_saved_ssh_password = false;
        self.clear_ssh_password = false;
        self.has_saved_ssh_key = false;
        self.clear_ssh_key = false;
        self.has_saved_ssh_passphrase = false;
        self.clear_ssh_passphrase = false;
        self.ssh_expanded = false;
        self.ssh_enabled = false;
        self.ssh_auth_mode = SshAuthMode::Password;
        self.ssh_auth_select.update(cx, |s, cx| {
            s.set_selected_value(&SshAuthMode::Password, window, cx);
        });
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
        self.password_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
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
        self.ssh_pass_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
        self.ssh_key_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.ssh_passphrase_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
        self.ssh_fingerprint_input
            .update(cx, |i, cx| i.set_value("", window, cx));

        self.form_baseline = Some(self.capture_form_snapshot(cx));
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
        self.form_generation = self.form_generation.wrapping_add(1);
        self.editing_id = if as_clone { None } else { Some(conn.id) };
        self.db_type = conn.db_type;
        let dt_ix = DbTypeSelectItem::index_of(conn.db_type);
        self.db_type_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(dt_ix)), window, cx)
        });
        self.driver_mode = conn.driver_mode;
        self.driver_mode_select.update(cx, |s, cx| {
            s.set_selected_index(
                Some(IndexPath::new(DriverModeSelectItem::index_of(
                    conn.driver_mode,
                ))),
                window,
                cx,
            )
        });
        self.environment = conn.environment;
        self.env_select.update(cx, |s, cx| {
            s.set_selected_value(&conn.environment, window, cx)
        });
        self.readonly = conn.readonly;
        self.manual_url = url_requires_manual_mode(conn.db_type, &conn.jdbc_url);
        self.ssh_enabled = conn.ssh.enabled;
        self.ssh_expanded = conn.ssh.enabled;
        self.ssh_auth_mode = conn.ssh.auth_mode;
        self.ssh_auth_select.update(cx, |s, cx| {
            s.set_selected_value(&conn.ssh.auth_mode, window, cx)
        });
        self.ssh_skip_host_key = conn.ssh.skip_host_key_check;
        self.status_msg = None;

        let locale = self.app_state.read(cx).locale();
        let name = if as_clone {
            format_cloned_connection_name(&conn.name, locale)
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
        // Fetch whether a DB password is stored asynchronously via `ConnectionDetail`.
        self.has_saved_db_password = false;
        self.clear_db_password = false;
        self.password_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value("", window, cx);
        });
        if !as_clone {
            let client = self.client.clone();
            let conn_id = conn.id;
            let expected_gen = self.form_generation;
            let weak = cx.entity().downgrade();
            cx.spawn_in(window, async move |_, cx| {
                let Ok(detail) = client.connections().get(conn_id).await else {
                    return;
                };
                if !detail.has_saved_password {
                    return;
                }
                update_weak(&weak, cx, |this, window, cx| {
                    if this.form_generation != expected_gen || this.editing_id != Some(conn_id) {
                        return;
                    }
                    this.has_saved_db_password = true;
                    if !this.clear_db_password && this.password_input.read(cx).value().is_empty() {
                        this.password_input.update(cx, |i, cx| {
                            i.set_masked(true, window, cx);
                            i.set_value(PASSWORD_MASK, window, cx);
                        });
                        if let Some(ref mut base) = this.form_baseline {
                            base.password = PASSWORD_MASK.to_string();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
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
        self.ssh_port_input.update(cx, |i, cx| {
            i.set_value(conn.ssh.port.to_string(), window, cx)
        });
        self.ssh_user_input.update(cx, |i, cx| {
            i.set_value(conn.ssh.username.clone(), window, cx)
        });
        self.has_saved_ssh_password = !as_clone && conn.ssh.has_password;
        self.clear_ssh_password = false;
        self.ssh_pass_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value(
                if self.has_saved_ssh_password {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.has_saved_ssh_key = !as_clone && conn.ssh.has_private_key;
        self.clear_ssh_key = false;
        self.ssh_key_input.update(cx, |i, cx| {
            i.set_value(
                if self.has_saved_ssh_key {
                    PASSWORD_MASK
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        self.has_saved_ssh_passphrase = !as_clone && conn.ssh.has_passphrase;
        self.clear_ssh_passphrase = false;
        self.ssh_passphrase_input.update(cx, |i, cx| {
            i.set_masked(true, window, cx);
            i.set_value(
                if self.has_saved_ssh_passphrase {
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

        self.form_baseline = Some(self.capture_form_snapshot(cx));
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
        let locale = self.app_state.read(cx).locale();
        let name = self.name_input.read(cx).value().trim().to_string();
        let jdbc_url = self.jdbc_url_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(ConnectionsMsg::ValidationNameRequired.get(locale).into());
        }
        if jdbc_url.is_empty() {
            return Err(ConnectionsMsg::ValidationUrlRequired.get(locale).into());
        }
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let resolve_field_secret =
            |raw: String, has_saved: bool, cleared: bool| -> Option<String> {
                if !raw.is_empty() && raw != PASSWORD_MASK {
                    Some(raw)
                } else if self.editing_id.is_some() && cleared {
                    Some(String::new())
                } else if self.editing_id.is_some() && has_saved {
                    Some(PASSWORD_MASK.to_string())
                } else {
                    None
                }
            };
        let raw_pass = self.password_input.read(cx).value().to_string();
        let password =
            resolve_field_secret(raw_pass, self.has_saved_db_password, self.clear_db_password);
        let init_sql_raw = self.init_sql_editor.read(cx).value().trim().to_string();
        let init_sql = if init_sql_raw.is_empty() {
            None
        } else {
            Some(init_sql_raw)
        };

        let ssh = if self.ssh_enabled {
            let ssh_pass = resolve_field_secret(
                self.ssh_pass_input.read(cx).value().to_string(),
                self.has_saved_ssh_password,
                self.clear_ssh_password,
            );
            let ssh_key = resolve_field_secret(
                self.ssh_key_input.read(cx).value().to_string(),
                self.has_saved_ssh_key,
                self.clear_ssh_key,
            );
            let ssh_pp = resolve_field_secret(
                self.ssh_passphrase_input.read(cx).value().to_string(),
                self.has_saved_ssh_passphrase,
                self.clear_ssh_passphrase,
            );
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
                password: ssh_pass,
                private_key: ssh_key,
                passphrase: ssh_pp,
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
        if self.busy {
            return;
        }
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

        let client = self.client.clone();
        let editing_id = self.editing_id;
        let expected_gen = self.form_generation;
        let locale = self.app_state.read(cx).locale();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res: Result<(ConnectionProfile, bool), ZqlError> = async {
                let profile = if let Some(id) = editing_id {
                    if client.connections().has_active_tasks(id).await? {
                        return Err(ZqlError::conflict(
                            ErrorCode::ConnectionBackgroundBusy,
                            ConnectionsMsg::ErrConnectionHasActiveTasks.get(locale),
                        ));
                    }
                    client.connections().update(id, req).await?
                } else {
                    client.connections().create(req).await?
                };
                let has_db_password = client
                    .connections()
                    .get(profile.id)
                    .await
                    .map(|d| d.has_saved_password)
                    .unwrap_or(false);
                Ok((profile, has_db_password))
            }
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok((profile, has_db_password)) => {
                        this.refresh_connections_in_state(window, cx);
                        // Guard against cross-connection clobbering if the form switched while saving.
                        if this.form_generation == expected_gen {
                            this.editing_id = Some(profile.id);
                            this.reset_secret_fields_after_save(
                                &profile,
                                has_db_password,
                                window,
                                cx,
                            );
                            this.form_baseline = Some(this.capture_form_snapshot(cx));
                            this.status_msg =
                                Some((true, format_connection_saved(&profile.name, locale)));
                            this.sub_tab = ConnPanelTab::List;
                        }
                    }
                    Err(err) => {
                        if this.form_generation == expected_gen {
                            this.status_msg = Some((false, err.message));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut req = match self.build_connection_request(cx) {
            Ok(r) => r,
            Err(e) => {
                self.status_msg = Some((false, e));
                cx.notify();
                return;
            }
        };
        let editing_id = self.editing_id;
        let expected_gen = self.form_generation;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        if editing_id.is_none() {
            if req.password.as_deref() == Some("") {
                req.password = None;
            }
            if let Some(ref mut ssh) = req.ssh {
                if ssh.password.as_deref() == Some("") {
                    ssh.password = None;
                }
                if ssh.private_key.as_deref() == Some("") {
                    ssh.private_key = None;
                }
                if ssh.passphrase.as_deref() == Some("") {
                    ssh.passphrase = None;
                }
            }
        }

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client
                .connections()
                .test_draft(
                    TestConnectionRequest {
                        db_type: req.db_type,
                        jdbc_url: req.jdbc_url,
                        username: req.username,
                        password: req.password,
                        driver_mode: req.driver_mode,
                        ssh: req.ssh,
                    },
                    editing_id,
                )
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                if this.form_generation == expected_gen {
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
                }
                this.refresh_pool_status(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn test_saved(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        self.last_test_elapsed_ms = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.connections().test_saved(id).await;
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
        if self.busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::DangerAction {
                    title: format_delete_connection_title(&name, locale),
                    description: format_delete_connection_description(&name, locale),
                    confirm_text: name.clone(),
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.connections().delete(id).await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => {
                    let cur_locale = this.app_state.read(cx).locale();
                    if this.editing_id == Some(id) {
                        this.start_new_connection(window, cx);
                    }
                    this.refresh_connections_in_state(window, cx);
                    this.status_msg = Some((true, format_connection_deleted(&name, cur_locale)));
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
        let locale = self.app_state.read(cx).locale();
        let cid = conn.id;
        let c_select = conn.clone();
        let c_menu_edit = conn.clone();
        let c_menu_clone = conn.clone();
        let c_del_name = conn.name.clone();
        let busy = self.busy;
        let entity = cx.entity().clone();

        let has_tls = jdbc_url_has_tls(&conn.jdbc_url);
        let endpoint_summary = summarize_connection_endpoint(conn.db_type, &conn.jdbc_url);
        let mut second_parts = vec![conn.db_type.label_for(locale).to_string(), endpoint_summary];
        if !compact_pane && !conn.username.trim().is_empty() {
            second_parts.push(conn.username.trim().to_string());
        }
        if conn.ssh.enabled {
            second_parts.push("SSH".to_string());
        }
        if has_tls {
            second_parts.push("TLS".to_string());
        }
        let second_line = second_parts.join(" · ");

        let more_menu = zql_icon_button(("conn-row-more", cid as usize), IconName::Ellipsis)
            .tooltip(ConnectionsMsg::MoreActionsTooltip.get(locale))
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let e_use = entity.clone();
                let e_test = entity.clone();
                let e_edit = entity.clone();
                let e_clone = entity.clone();
                let e_del = entity.clone();
                let edit_profile = c_menu_edit.clone();
                let clone_profile = c_menu_clone.clone();
                let del_name = c_del_name.clone();

                menu.min_w(px(200.0))
                    .item(
                        PopupMenuItem::new(ConnectionsMsg::MenuSwitchAndConnect.get(locale))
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
                        PopupMenuItem::new(ConnectionsMsg::MenuTestConnection.get(locale))
                            .icon(IconName::Plug)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                e_test.update(cx, |this, cx| {
                                    this.test_saved(cid, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(ConnectionsMsg::MenuEditConnection.get(locale))
                            .icon(IconName::Pencil)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let p = edit_profile.clone();
                                e_edit.update(cx, |this, cx| {
                                    this.request_load_into_form(p, false, window, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(ConnectionsMsg::MenuDuplicateConnection.get(locale))
                            .icon(IconName::Copy)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let p = clone_profile.clone();
                                e_clone.update(cx, |this, cx| {
                                    this.request_load_into_form(p, true, window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(ConnectionsMsg::MenuDeleteConnection.get(locale))
                            .icon(IconName::Trash)
                            .danger()
                            .disabled(busy)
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
        let selected_bg = tokens.selection_bg();
        let hover_bg = if is_selected {
            selected_bg
        } else {
            tokens.strip_hover_bg()
        };
        // Row actions stay out of the way until the row is hovered or selected; the `…` menu is always
        // there, and a favourite keeps its star so the state remains readable at rest.
        let row_group = SharedString::from(format!("conn-row-g-{cid}"));
        let actions_at_rest = if is_selected { 1.0 } else { 0.0 };
        let fav_at_rest = if is_selected || is_fav { 1.0 } else { 0.0 };

        div()
            .id(("conn-item-row", cid as usize))
            .group(row_group.clone())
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
                this.request_load_into_form(c_select.clone(), false, window, cx);
            }))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(SPACE_XS))
            .when(is_selected, |d| d.child(selection_rail(tokens)))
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
                            .when(is_active, |d| {
                                d.child(tinted_badge(
                                    ConnectionsMsg::BadgeCurrent.get(locale),
                                    tokens.primary,
                                    tokens,
                                ))
                            })
                            .when(
                                conn.environment != Environment::Dev || is_staging_tags(&conn.tags),
                                |d| {
                                    d.child(connection_env_badge(
                                        conn.environment,
                                        &conn.tags,
                                        tokens,
                                    ))
                                },
                            )
                            .when(conn.readonly, |d| {
                                d.child(readonly_badge_for(locale, tokens))
                            })
                            .when(!compact_pane, |d| {
                                d.when_some(conn.group_name.clone(), |d2, g| {
                                    d2.child(neutral_badge(g, tokens))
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
                                div()
                                    .opacity(fav_at_rest)
                                    .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                    .child(
                                        zql_icon_button(
                                            ("conn-row-fav", cid as usize),
                                            IconName::Star,
                                        )
                                        .text_color(ThemeTokens::color(if is_fav {
                                            tokens.warning
                                        } else {
                                            tokens.text_muted
                                        }))
                                        .tooltip(if is_fav {
                                            ConnectionsMsg::RemoveFavoriteTooltip.get(locale)
                                        } else {
                                            ConnectionsMsg::AddFavoriteTooltip.get(locale)
                                        })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app_state.update(cx, |s, cx| {
                                                    s.toggle_favorite_connection(cid, cx);
                                                });
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2XS))
                                    .opacity(actions_at_rest)
                                    .group_hover(row_group, |s| s.opacity(1.0))
                                    .when(!compact_pane, |d| {
                                        d.child(
                                            Button::new(("conn-row-test", cid as usize))
                                                .ghost()
                                                .small()
                                                .icon(IconName::Plug)
                                                .label(ConnectionsMsg::BtnTestShort.get(locale))
                                                .disabled(busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.test_saved(cid, window, cx);
                                                    },
                                                )),
                                        )
                                    })
                                    .child(
                                        Button::new(("conn-row-use", cid as usize))
                                            .ghost()
                                            .small()
                                            .when(compact_pane, |b| {
                                                b.compact().icon(IconName::Play).tooltip(
                                                    ConnectionsMsg::TooltipSwitchAndOpen
                                                        .get(locale),
                                                )
                                            })
                                            .when(!compact_pane, |b| {
                                                b.icon(IconName::Play).label(if is_active {
                                                    ConnectionsMsg::BtnActive.get(locale)
                                                } else {
                                                    ConnectionsMsg::BtnConnect.get(locale)
                                                })
                                            })
                                            .disabled(is_active)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.app_state.update(cx, |s, cx| {
                                                    s.select_connection(cid, cx)
                                                });
                                            })),
                                    ),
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
        let locale = self.app_state.read(cx).locale();
        let (filtered, total, active_id, favs, kw) = self.sorted_filtered_connections(cx);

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
                        div().w(px(144.0)).flex_shrink_0().child(
                            styled_form_select(&self.env_filter_select, tokens, false)
                                .id("conn-env-filter")
                                .small()
                                .menu_width(px(204.0)),
                        ),
                    )
                    .child(
                        div()
                            .w(px(144.0))
                            .flex_shrink_0()
                            .child(Input::new(&self.group_filter_input).small().cleanable(true)),
                    )
                    .child(
                        Button::new("conn-fav-only")
                            .small()
                            .icon(IconName::Star)
                            .label(ConnectionsMsg::BtnFavorites.get(locale))
                            .when(self.favorites_only, |b| b.secondary())
                            .when(!self.favorites_only, |b| b.ghost())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.favorites_only = !this.favorites_only;
                                cx.notify();
                            })),
                    )
                    .child(
                        zql_icon_button("conn-refresh-list", IconName::RefreshCw)
                            .tooltip(ConnectionsMsg::TooltipRefreshList.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_connections_in_state(window, cx);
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
                    ConnectionsMsg::EmptyListTitle.get(locale),
                    Some(ConnectionsMsg::EmptyListHint.get(locale).into()),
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
                    .child(div().flex().flex_col().gap(px(SPACE_2XS)).children(rows))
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
        let locale = self.app_state.read(cx).locale();
        let is_embedded = is_embedded_path_db(self.db_type);
        let active_conn_id = self.app_state.read(cx).active_connection_id;

        // 1. General section: [Connection Name * | Database Type Select] + Driver Mode Select
        let db_type_control = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(connection_avatar(Some(self.db_type), None, 24.0, tokens))
            .child(div().flex_1().min_w_0().child(
                styled_form_select(&self.db_type_select, tokens, false).id("cf-dbtype-select"),
            ))
            .into_any_element();

        let driver_mode_control = styled_form_select(&self.driver_mode_select, tokens, false)
            .id("cf-driver-mode-select")
            .into_any_element();

        let basic_section = section_group(
            ConnectionsMsg::SectionBasic.get(locale),
            None,
            None,
            settings_card(tokens)
                .child(
                    form_row()
                        .child(labeled_field(
                            ConnectionsMsg::FieldConnectionName.get(locale),
                            Input::new(&self.name_input).into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            ConnectionsMsg::FieldDbType.get(locale),
                            db_type_control,
                            None,
                            tokens,
                        )),
                )
                .child(labeled_field_with_action(
                    ConnectionsMsg::FieldDriverMode.get(locale),
                    Button::new("cf-open-driver-runtime")
                        .ghost()
                        .small()
                        .icon(IconName::Package)
                        .label(ConnectionsMsg::BtnManageDrivers.get(locale))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drivers(window, cx);
                        }))
                        .into_any_element(),
                    driver_mode_control,
                    None,
                    tokens,
                )),
            tokens,
        );

        // 2. Connection section: [Host | Port] + [Database / File Path | Default Schema] + URL
        let can_local_fs = self
            .app_state
            .read(cx)
            .platform()
            .capabilities()
            .local_filesystem;
        let db_field_control: AnyElement = if self.db_type == DbType::Sqlite {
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
                        .child(Input::new(&self.db_name_input)),
                )
                .when(can_local_fs, |d| {
                    d.child(
                        Button::new("cf-browse-sqlite")
                            .secondary()
                            .icon(IconName::FolderOpen)
                            .label(ConnectionsMsg::BtnBrowse.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let cur_locale = this.app_state.read(cx).locale();
                                let platform = this.app_state.read(cx).platform().clone();
                                let weak = cx.entity().downgrade();
                                cx.spawn_in(window, async move |_, cx| {
                                    if let Ok(Some(PickedFile::LocalPath(first))) = platform
                                        .pick_file(
                                            FilePickOptions::new(
                                                ConnectionsMsg::SelectSqliteFilePrompt
                                                    .get(cur_locale),
                                            )
                                            .with_extensions(["db", "sqlite", "sqlite3"]),
                                        )
                                        .await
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
                })
                .into_any_element()
        } else {
            Input::new(&self.db_name_input).into_any_element()
        };

        let manual_url_switch = Switch::new("cf-manual-url-switch")
            .checked(self.manual_url)
            .label(ConnectionsMsg::SwitchManualUrl.get(locale))
            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                this.manual_url = *checked;
                if !this.manual_url {
                    this.sync_url_from_structured_fields(window, cx);
                } else {
                    cx.notify();
                }
            }));

        let draft_url_str = self.jdbc_url_input.read(cx).value().to_string();
        let has_extra_params = extract_url_extra_params(self.db_type, &draft_url_str).is_some();
        let url_hint = if self.manual_url {
            (
                SharedString::from(ConnectionsMsg::HintManualUrlEnabled.get(locale)),
                tokens.text_muted,
            )
        } else if has_extra_params {
            (
                SharedString::from(ConnectionsMsg::HintUrlParamsPreserved.get(locale)),
                tokens.primary,
            )
        } else {
            (
                SharedString::from(ConnectionsMsg::HintManualUrlAuto.get(locale)),
                tokens.text_muted,
            )
        };

        let connection_section = section_group(
            ConnectionsMsg::SectionConnection.get(locale),
            None,
            None,
            settings_card(tokens)
                .when(!is_embedded, |d| {
                    d.child(
                        form_row()
                            .child(labeled_field(
                                ConnectionsMsg::FieldHost.get(locale),
                                Input::new(&self.host_input).into_any_element(),
                                None,
                                tokens,
                            ))
                            .child(labeled_field(
                                ConnectionsMsg::FieldPort.get(locale),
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
                                ConnectionsMsg::FieldSqlitePath.get(locale)
                            } else if self.db_type == DbType::H2 {
                                ConnectionsMsg::FieldH2Target.get(locale)
                            } else {
                                ConnectionsMsg::FieldDatabaseOrService.get(locale)
                            },
                            db_field_control,
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            ConnectionsMsg::FieldDefaultSchema.get(locale),
                            Input::new(&self.default_schema_input).into_any_element(),
                            None,
                            tokens,
                        )),
                )
                .child(labeled_field_with_action(
                    ConnectionsMsg::FieldJdbcUrl.get(locale),
                    manual_url_switch.into_any_element(),
                    Input::new(&self.jdbc_url_input).into_any_element(),
                    Some(url_hint),
                    tokens,
                )),
            tokens,
        );

        // 3. Authentication section: [Username | Password]
        let password_field: AnyElement =
            if self.editing_id.is_some() && self.has_saved_db_password && !self.clear_db_password {
                labeled_field_with_action(
                    ConnectionsMsg::FieldPassword.get(locale),
                    Button::new("cf-clear-db-pass")
                        .ghost()
                        .small()
                        .label(ConnectionsMsg::BtnClearSavedSecret.get(locale))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_db_password = true;
                            this.password_input.update(cx, |i, cx| {
                                i.set_masked(true, window, cx);
                                i.set_value("", window, cx);
                            });
                            cx.notify();
                        }))
                        .into_any_element(),
                    Input::new(&self.password_input)
                        .mask_toggle()
                        .into_any_element(),
                    Some((
                        ConnectionsMsg::HintPasswordKeep.get(locale).into(),
                        tokens.text_muted,
                    )),
                    tokens,
                )
                .into_any_element()
            } else {
                labeled_field(
                    ConnectionsMsg::FieldPassword.get(locale),
                    Input::new(&self.password_input)
                        .mask_toggle()
                        .into_any_element(),
                    if self.editing_id.is_some() && self.clear_db_password {
                        Some(ConnectionsMsg::HintSecretMarkedForClear.get(locale).into())
                    } else if self.editing_id.is_some() && self.has_saved_db_password {
                        Some(ConnectionsMsg::HintPasswordKeep.get(locale).into())
                    } else {
                        None
                    },
                    tokens,
                )
                .into_any_element()
            };
        let auth_section = section_group(
            ConnectionsMsg::SectionAuth.get(locale),
            None,
            None,
            settings_card(tokens).child(
                form_row()
                    .child(labeled_field(
                        ConnectionsMsg::FieldUsername.get(locale),
                        Input::new(&self.username_input).into_any_element(),
                        None,
                        tokens,
                    ))
                    .child(password_field),
            ),
            tokens,
        );

        // 4. Security section (`M8`): Environment semantic 3-tone Select + Read-only Switch
        let env_select_control = styled_form_select(
            &self.env_select,
            tokens,
            self.environment == Environment::Prod,
        )
        .id("cf-env-select");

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
                        ConnectionsMsg::SwitchReadonlyEnabled.get(locale)
                    } else {
                        ConnectionsMsg::SwitchReadonlyDisabled.get(locale)
                    })
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.readonly = *checked;
                        cx.notify();
                    })),
            )
            .when(self.readonly, |d| {
                d.child(readonly_badge_for(locale, tokens))
            });

        let security_section = section_group(
            ConnectionsMsg::SectionSecurity.get(locale),
            None,
            None,
            settings_card(tokens).child(
                form_row()
                    .child(
                        form_cell()
                            .child(field_label(
                                ConnectionsMsg::FieldEnvironment.get(locale),
                                tokens,
                            ))
                            .child(env_select_control)
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(env_hint_color))
                                    .child(ConnectionsMsg::HintProdConfirmation.get(locale)),
                            ),
                    )
                    .child(labeled_field(
                        ConnectionsMsg::FieldReadonly.get(locale),
                        readonly_control.into_any_element(),
                        Some(ConnectionsMsg::HintReadonlyGuard.get(locale).into()),
                        tokens,
                    )),
            ),
            tokens,
        );

        // 5. Organization section: [Group | Tags] + Description + Init SQL
        let org_section = section_group(
            ConnectionsMsg::SectionOrganization.get(locale),
            None,
            None,
            settings_card(tokens)
                .child(
                    form_row()
                        .child(labeled_field(
                            ConnectionsMsg::FieldGroup.get(locale),
                            Input::new(&self.group_input).into_any_element(),
                            None,
                            tokens,
                        ))
                        .child(labeled_field(
                            ConnectionsMsg::FieldTags.get(locale),
                            Input::new(&self.tags_input).into_any_element(),
                            None,
                            tokens,
                        )),
                )
                .child(labeled_field(
                    ConnectionsMsg::FieldDescription.get(locale),
                    Input::new(&self.desc_input).into_any_element(),
                    None,
                    tokens,
                ))
                .child(labeled_field(
                    ConnectionsMsg::FieldInitSql.get(locale),
                    div()
                        .h(px(68.0))
                        .child(Editor::new(&self.init_sql_editor).h_full().bordered(true))
                        .into_any_element(),
                    None,
                    tokens,
                )),
            tokens,
        );

        // 6. SSH Tunnel (collapsible) section — backed by `gpui-kit` `Collapsible`
        let ssh_auth_control = styled_form_select(&self.ssh_auth_select, tokens, false)
            .id("cf-ssh-auth-select")
            .disabled(!self.ssh_enabled);

        let ssh_header = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD));

        let ssh_header_row =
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
                                .child(ConnectionsMsg::SectionSshTunnel.get(locale)),
                        )
                        .when(self.ssh_enabled, |d| {
                            d.child(tinted_badge(
                                ConnectionsMsg::PillSshActive.get(locale),
                                tokens.primary,
                                tokens,
                            ))
                        }),
                )
                .child(
                    Switch::new("cf-ssh-enable-switch")
                        .checked(self.ssh_enabled)
                        .label(ConnectionsMsg::SwitchEnableSsh.get(locale))
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.ssh_enabled = *checked;
                            if *checked {
                                this.ssh_expanded = true;
                            }
                            cx.notify();
                        })),
                );

        let ssh_body = div()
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
                        .child(ConnectionsMsg::HintSshEnable.get(locale)),
                )
            })
            .child(
                form_row()
                    .child(labeled_field(
                        ConnectionsMsg::FieldSshHost.get(locale),
                        Input::new(&self.ssh_host_input)
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        None,
                        tokens,
                    ))
                    .child(labeled_field(
                        ConnectionsMsg::FieldSshPort.get(locale),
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
                        ConnectionsMsg::FieldSshUsername.get(locale),
                        Input::new(&self.ssh_user_input)
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        None,
                        tokens,
                    ))
                    .child(labeled_field(
                        ConnectionsMsg::FieldSshAuthMode.get(locale),
                        ssh_auth_control.into_any_element(),
                        None,
                        tokens,
                    )),
            )
            .when(self.ssh_auth_mode == SshAuthMode::Password, |d2| {
                let ssh_pass_field: AnyElement = if self.editing_id.is_some()
                    && self.has_saved_ssh_password
                    && !self.clear_ssh_password
                {
                    labeled_field_with_action(
                        ConnectionsMsg::FieldSshPassword.get(locale),
                        Button::new("cf-clear-ssh-pass")
                            .ghost()
                            .small()
                            .disabled(!self.ssh_enabled)
                            .label(ConnectionsMsg::BtnClearSavedSecret.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_ssh_password = true;
                                this.ssh_pass_input.update(cx, |i, cx| {
                                    i.set_masked(true, window, cx);
                                    i.set_value("", window, cx);
                                });
                                cx.notify();
                            }))
                            .into_any_element(),
                        Input::new(&self.ssh_pass_input)
                            .mask_toggle()
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        None,
                        tokens,
                    )
                    .into_any_element()
                } else {
                    labeled_field(
                        ConnectionsMsg::FieldSshPassword.get(locale),
                        Input::new(&self.ssh_pass_input)
                            .mask_toggle()
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        if self.editing_id.is_some() && self.clear_ssh_password {
                            Some(ConnectionsMsg::HintSecretMarkedForClear.get(locale).into())
                        } else {
                            None
                        },
                        tokens,
                    )
                    .into_any_element()
                };
                d2.child(
                    form_row().child(ssh_pass_field).child(labeled_field(
                        ConnectionsMsg::FieldSshFingerprint.get(locale),
                        Input::new(&self.ssh_fingerprint_input)
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        None,
                        tokens,
                    )),
                )
            })
            .when(self.ssh_auth_mode == SshAuthMode::PrivateKey, |d2| {
                let ssh_key_field: AnyElement =
                    if self.editing_id.is_some() && self.has_saved_ssh_key && !self.clear_ssh_key {
                        labeled_field_with_action(
                            ConnectionsMsg::FieldSshPrivateKey.get(locale),
                            Button::new("cf-clear-ssh-key")
                                .ghost()
                                .small()
                                .disabled(!self.ssh_enabled)
                                .label(ConnectionsMsg::BtnClearSavedSecret.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_ssh_key = true;
                                    this.ssh_key_input.update(cx, |i, cx| {
                                        i.set_value("", window, cx);
                                    });
                                    cx.notify();
                                }))
                                .into_any_element(),
                            Textarea::new(&self.ssh_key_input)
                                .h(px(76.0))
                                .disabled(!self.ssh_enabled)
                                .into_any_element(),
                            None,
                            tokens,
                        )
                        .into_any_element()
                    } else {
                        labeled_field(
                            ConnectionsMsg::FieldSshPrivateKey.get(locale),
                            Textarea::new(&self.ssh_key_input)
                                .h(px(76.0))
                                .disabled(!self.ssh_enabled)
                                .into_any_element(),
                            if self.editing_id.is_some() && self.clear_ssh_key {
                                Some(ConnectionsMsg::HintSecretMarkedForClear.get(locale).into())
                            } else {
                                None
                            },
                            tokens,
                        )
                        .into_any_element()
                    };
                let ssh_pp_field: AnyElement = if self.editing_id.is_some()
                    && self.has_saved_ssh_passphrase
                    && !self.clear_ssh_passphrase
                {
                    labeled_field_with_action(
                        ConnectionsMsg::FieldSshPassphrase.get(locale),
                        Button::new("cf-clear-ssh-pp")
                            .ghost()
                            .small()
                            .disabled(!self.ssh_enabled)
                            .label(ConnectionsMsg::BtnClearSavedSecret.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_ssh_passphrase = true;
                                this.ssh_passphrase_input.update(cx, |i, cx| {
                                    i.set_masked(true, window, cx);
                                    i.set_value("", window, cx);
                                });
                                cx.notify();
                            }))
                            .into_any_element(),
                        Input::new(&self.ssh_passphrase_input)
                            .mask_toggle()
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        None,
                        tokens,
                    )
                    .into_any_element()
                } else {
                    labeled_field(
                        ConnectionsMsg::FieldSshPassphrase.get(locale),
                        Input::new(&self.ssh_passphrase_input)
                            .mask_toggle()
                            .disabled(!self.ssh_enabled)
                            .into_any_element(),
                        if self.editing_id.is_some() && self.clear_ssh_passphrase {
                            Some(ConnectionsMsg::HintSecretMarkedForClear.get(locale).into())
                        } else {
                            None
                        },
                        tokens,
                    )
                    .into_any_element()
                };
                d2.child(ssh_key_field).child(
                    form_row().child(ssh_pp_field).child(labeled_field(
                        ConnectionsMsg::FieldSshFingerprint.get(locale),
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
                    .disabled(!self.ssh_enabled)
                    .checked(self.ssh_skip_host_key)
                    .color(ThemeTokens::color(tokens.warning))
                    .label(ConnectionsMsg::SwitchSshSkipHostKey.get(locale))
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
                        .child(ConnectionsMsg::WarningSshSkipHostKey.get(locale)),
                )
            });

        // Keep `ssh_card` without `overflow_hidden` so the SSH auth Select popover is never clipped.
        let mut ssh_card = settings_card(tokens).relative();
        if self.ssh_enabled {
            ssh_card = ssh_card.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(2.0))
                    .rounded(px(2.0))
                    .bg(ThemeTokens::color(tokens.primary)),
            );
        }
        let ssh_section = ssh_card.child(
            Collapsible::new()
                .open(self.ssh_expanded)
                .w_full()
                .min_w_0()
                .gap(px(SPACE_LG))
                .child(ssh_header_row)
                .content(ssh_body),
        );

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
                        ConnectionsMsg::FormTitleEditDatabase
                            .get(locale)
                            .to_string()
                    } else {
                        format_edit_connection_header(&cur_name, locale)
                    }
                }
                None => ConnectionsMsg::FormTitleNewDatabase.get(locale).to_string(),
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
                        .child(db_type_badge_for(self.db_type, locale, tokens))
                        .child(connection_env_badge(self.environment, &draft_tags, tokens))
                        .when(self.readonly, |d| {
                            d.child(readonly_badge_for(locale, tokens))
                        })
                        .when(self.ssh_enabled, |d| {
                            d.child(tinted_badge("SSH", tokens.primary, tokens))
                        })
                        .when(draft_has_tls, |d| {
                            d.child(tinted_badge("TLS", tokens.success, tokens))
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
                                .label(ConnectionsMsg::BtnOpenInWorkbench.get(locale))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app_state
                                        .update(cx, |s, cx| s.select_connection(eid, cx));
                                })),
                        )
                    },
                )
        });

        let cancel_label = if !use_master_detail {
            ConnectionsMsg::BtnCancel.get(locale)
        } else if self.editing_id.is_some() {
            ConnectionsMsg::BtnRevertChanges.get(locale)
        } else {
            ConnectionsMsg::BtnReset.get(locale)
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
                            .gap(px(SPACE_2XL))
                            .pb(px(SPACE_2XL))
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
                            .secondary()
                            .icon(IconName::Plug)
                            .label(ConnectionsMsg::BtnTestConnection.get(locale))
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
                                    .label(ConnectionsMsg::BtnSaveConnection.get(locale))
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_form(window, cx);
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
        let locale = self.app_state.read(cx).locale();
        let Some(ov) = &self.driver_overview else {
            return PanelLoading::render(ConnectionsMsg::DriversLoading.get(locale), tokens)
                .into_any_element();
        };
        let java = ov
            .java_version
            .as_deref()
            .unwrap_or_else(|| ConnectionsMsg::JavaAutoDownloadHint.get(locale));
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
                    !entry
                        .matched_jdbc_jars
                        .iter()
                        .any(|name| matches_companion_jdbc_jar(db, &c.artifact_id, Path::new(name)))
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
                ConnectionsMsg::SqlServerOptionalJdbc.get(locale)
            } else {
                db.label_for(locale)
            };
            let detail = if installed {
                format_driver_jar_list(&entry.matched_jdbc_jars, locale)
            } else if has_primary && !missing_companions.is_empty() {
                format_driver_missing_companions(
                    &entry.matched_jdbc_jars,
                    &missing_companions,
                    locale,
                )
            } else if !entry.matched_jdbc_jars.is_empty() {
                format_driver_missing_primary(
                    &entry.matched_jdbc_jars,
                    &artifact.artifact_id,
                    locale,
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
                            .child(connection_avatar(Some(db), None, 20.0, tokens))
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
                        .label(ConnectionsMsg::BtnCancel.get(locale))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let client = this.client.clone();
                            let op_id = format!("driver-{}", db.code());
                            cx.spawn_in(window, async move |_, _| {
                                let _ = client.ops().cancel_operation(op_id).await;
                            })
                            .detach();
                        })),
                );
            } else if ready {
                row = row.child(tinted_badge(
                    ConnectionsMsg::PillDriverReady.get(locale),
                    tokens.success,
                    tokens,
                ));
            } else if agent_missing {
                row = row.child(neutral_badge(
                    ConnectionsMsg::PillAgentUnavailable.get(locale),
                    tokens,
                ));
            } else {
                let action = if error.is_some() {
                    ConnectionsMsg::BtnRetryInstall.get(locale)
                } else if installed {
                    ConnectionsMsg::BtnInstallJavaRuntime.get(locale)
                } else if has_primary && !missing_companions.is_empty() {
                    ConnectionsMsg::BtnCompleteComponents.get(locale)
                } else {
                    ConnectionsMsg::BtnDownloadInstall.get(locale)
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
                let (fg, bg, border) = tokens.badge_tint(tokens.dialect_accent(entry.db_type));
                div()
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(db_type_icon(entry.db_type, 13.0, fg))
                    .child(format_native_builtin_pill(
                        entry.db_type.label_for(locale),
                        locale,
                    ))
            });

        let jre_badge = match ov.java_source {
            Some(JavaRuntimeSource::EnvVar) => tinted_badge(
                JavaRuntimeSource::EnvVar.label_for(locale),
                tokens.warning,
                tokens,
            ),
            Some(src) => tinted_badge(src.label_for(locale), tokens.success, tokens),
            None => neutral_badge(ConnectionsMsg::PillJreNotInstalled.get(locale), tokens),
        };
        let env_overridden = ov.java_source == Some(JavaRuntimeSource::EnvVar);
        let can_local_fs = self
            .app_state
            .read(cx)
            .platform()
            .capabilities()
            .local_filesystem;
        let jre_phase = self.jre_import_phase.clone();
        let jre_actions = if jre_phase.is_some() {
            div().flex_shrink_0().child(
                Button::new("drv-cancel-jre-import")
                    .ghost()
                    .small()
                    .label(ConnectionsMsg::BtnCancel.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let client = this.client.clone();
                        cx.spawn_in(window, async move |_, _| {
                            let _ = client
                                .ops()
                                .cancel_operation("driver-jre-import".to_string())
                                .await;
                        })
                        .detach();
                    })),
            )
        } else {
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    Button::new("drv-import-jre-archive")
                        .secondary()
                        .small()
                        .icon(IconName::Upload)
                        .label(ConnectionsMsg::BtnImportJreArchive.get(locale))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.import_driver_jre(JreImportKind::Archive, window, cx);
                        })),
                )
                .when(can_local_fs, |d| {
                    d.child(
                        Button::new("drv-import-jre-dir")
                            .secondary()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label(ConnectionsMsg::BtnImportJreDirectory.get(locale))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_driver_jre(JreImportKind::Directory, window, cx);
                            })),
                    )
                })
        };

        let mut env_card = settings_card(tokens)
        .child(
            flat_row(tokens)
                .flex_wrap()
                .child(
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
                                .flex_wrap()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(ConnectionsMsg::RowJavaRuntime.get(locale)),
                                )
                                .child(jre_badge),
                        )
                        .child(if let Some(phase) = jre_phase {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.primary))
                                .child(inline_spinner(tokens.primary))
                                .child(div().min_w_0().overflow_hidden().truncate().child(phase))
                                .into_any_element()
                        } else {
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(java.to_string())
                                .into_any_element()
                        })
                        .when(env_overridden, |d| {
                            d.child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child(ConnectionsMsg::HintJavaEnvOverride.get(locale)),
                            )
                        }),
                )
                .child(jre_actions),
        )
        .when(!agent_missing, |d| {
            d.child(
                flat_row(tokens)
                    .child(
                        div()
                            .text_size(px(FONT_MD))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(ConnectionsMsg::RowIsolatedJdbcAgent.get(locale)),
                    )
                    .child(tinted_badge(
                        ConnectionsMsg::PillBundledWithApp.get(locale),
                        tokens.success,
                        tokens,
                    )),
            )
        });

        let managed_jre_ready = ov.java_source == Some(JavaRuntimeSource::Managed);
        if !ov.managed_jre_dir.is_empty() {
            let jre_dir_title = ConnectionsMsg::DirManagedJre.get(locale);
            let jre_dir_path = ov.managed_jre_dir.clone();
            let jre_dir_display = jre_dir_path.clone();
            env_card = env_card.child(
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
                                            .child(jre_dir_title),
                                    )
                                    .when(managed_jre_ready, |d| {
                                        d.child(tinted_badge(
                                            ConnectionsMsg::PillDriverReady.get(locale),
                                            tokens.success,
                                            tokens,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(jre_dir_display),
                            ),
                    )
                    .child(
                        Button::new("drv-copy-jre-dir")
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .label(ConnectionsMsg::BtnCopyPath.get(locale))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur_locale = this.app_state.read(cx).locale();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    jre_dir_path.clone(),
                                ));
                                this.driver_feedback = Some((
                                    true,
                                    format_copied_dir_path(
                                        ConnectionsMsg::DirManagedJre.get(cur_locale),
                                        cur_locale,
                                    ),
                                ));
                                cx.notify();
                            })),
                    ),
            );
        }

        for (btn_id, title_msg, path, count) in [
            (
                "drv-copy-jdbc-dir",
                ConnectionsMsg::DirJdbcDrivers,
                ov.jdbc_drivers_dir.clone(),
                ov.installed_jdbc_jars.len(),
            ),
            (
                "drv-copy-agents-dir",
                ConnectionsMsg::DirExternalAgents,
                ov.agents_dir.clone(),
                ov.installed_external_agents.len(),
            ),
        ] {
            let title = title_msg.get(locale);
            let path_display = path.clone();
            env_card = env_card.child(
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
                                    .child(neutral_badge(
                                        format_component_count(count, locale),
                                        tokens,
                                    )),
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
                        Button::new(btn_id)
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .label(ConnectionsMsg::BtnCopyPath.get(locale))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur_locale = this.app_state.read(cx).locale();
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                this.driver_feedback = Some((
                                    true,
                                    format_copied_dir_path(title_msg.get(cur_locale), cur_locale),
                                ));
                                cx.notify();
                            })),
                    ),
            );
        }

        let env_section = section_group(
            ConnectionsMsg::SectionRuntimeAndDirs.get(locale),
            None,
            None,
            env_card,
            tokens,
        );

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
                    .child(section_group(
                        ConnectionsMsg::SectionNativeDrivers.get(locale),
                        Some(
                            ConnectionsMsg::SectionNativeDriversSubtitle
                                .get(locale)
                                .into(),
                        ),
                        None,
                        settings_card(tokens).child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(SPACE_SM))
                                .children(native_pills),
                        ),
                        tokens,
                    ))
                    .child(section_group(
                        ConnectionsMsg::SectionExternalJdbcDrivers.get(locale),
                        Some(
                            ConnectionsMsg::SectionExternalJdbcDriversSubtitle
                                .get(locale)
                                .into(),
                        ),
                        None,
                        settings_card(tokens)
                            .when(agent_missing, |d| {
                                d.child(inline_feedback_banner(
                                    false,
                                    ConnectionsMsg::ErrMissingBundledJdbcAgent.get(locale),
                                    tokens,
                                ))
                            })
                            .child(div().flex().flex_col().children(jdbc_rows)),
                        tokens,
                    ))
                    .child(env_section),
            )
            .into_any_element()
    }

    fn render_master_detail(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let locale = self.app_state.read(cx).locale();
        let (filtered, total, active_conn_id, fav_ids, kw) = self.sorted_filtered_connections(cx);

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
            list_items =
                list_items.child(self.render_connection_row(
                    conn, &kw, is_editing, is_active, is_fav, true, tokens, cx,
                ));
        }

        // Neutral master pane + 1px hairline right divider (`M3`)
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
                                div().w(px(136.0)).flex_shrink_0().child(
                                    styled_form_select(&self.env_filter_select, tokens, false)
                                        .id("conn-md-env-filter")
                                        .small()
                                        .menu_width(px(204.0)),
                                ),
                            )
                            .child(
                                Button::new("conn-md-fav-only")
                                    .small()
                                    .icon(IconName::Star)
                                    .label(ConnectionsMsg::BtnFavorites.get(locale))
                                    .when(self.favorites_only, |b| b.secondary())
                                    .when(!self.favorites_only, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.favorites_only = !this.favorites_only;
                                        cx.notify();
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                zql_icon_button("conn-md-refresh", IconName::RefreshCw)
                                    .tooltip(ConnectionsMsg::TooltipRefreshListAndPool.get(locale))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh_connections_in_state(window, cx);
                                        this.refresh_pool_status(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(if total == 0 {
                PanelEmpty::render(
                    IconName::Database,
                    ConnectionsMsg::EmptyMasterTitle.get(locale),
                    Some(ConnectionsMsg::EmptyMasterHint.get(locale).into()),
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
        let locale = self.app_state.read(cx).locale();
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
            IconName::Package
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
                    .when(is_diag, |d| {
                        d.child(tinted_badge(
                            ConnectionsMsg::PillDriverDiagnostic.get(locale),
                            tokens.warning,
                            tokens,
                        ))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(FONT_SM))
                            .text_color(fg)
                            .child(message),
                    ),
            );

        let mut right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0();
        if let Some(ms) = elapsed {
            right = right.child(mono_code_badge(format!("{ms} ms"), tokens));
        }
        if is_diag {
            right = right.child(
                Button::new("cf-diag-open-drivers")
                    .secondary()
                    .small()
                    .icon(IconName::Package)
                    .label(ConnectionsMsg::BtnGoToDrivers.get(locale))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_drivers(window, cx);
                    })),
            );
        } else if !ok {
            right = right.child(
                zql_icon_button("cf-feedback-copy", IconName::Copy)
                    .tooltip(ConnectionsMsg::TooltipCopyError.get(locale))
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
        let (tokens, locale, conn_count, explorer_collapsed, explorer_width) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.locale(),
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
        let panel_avail_w = viewport_w - SHELL_INSET * 2.0 - explorer_w;
        let use_master_detail =
            viewport_w >= 1100.0 && panel_avail_w >= MASTER_DETAIL_MIN_PANEL_WIDTH;

        // Top `panel_toolbar` (`M2`): removes redundant instructional text; keeps single `.primary()`
        // per viewport (in master-detail, bottom save button is the sole `.primary()`, so new button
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
                        .child(neutral_badge(
                            format_connection_count(conn_count, locale),
                            &tokens,
                        )),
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
                                .icon(IconName::Package)
                                .label(ConnectionsMsg::BtnDrivers.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_drivers(window, cx);
                                })),
                        )
                        .child(
                            Button::new("conn-open-settings-archive")
                                .ghost()
                                .small()
                                .icon(IconName::HardDrive)
                                .label(ConnectionsMsg::BtnConfigArchive.get(locale))
                                .tooltip(ConnectionsMsg::TooltipOpenConfigArchive.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_settings(Some(SettingsSection::ConfigArchive), cx);
                                    });
                                })),
                        )
                        .child(
                            Button::new("conn-header-new")
                                .secondary()
                                .small()
                                .icon(IconName::Plus)
                                .label(ConnectionsMsg::BtnNewConnection.get(locale))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.request_new_connection(window, cx);
                                })),
                        ),
                ),
            ConnPanelTab::List => panel_toolbar()
                .px(px(SPACE_XL))
                .py(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .child(neutral_badge(
                    format_connection_count(conn_count, locale),
                    &tokens,
                ))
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
                                .icon(IconName::Package)
                                .label(ConnectionsMsg::BtnDrivers.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_drivers(window, cx);
                                })),
                        )
                        .child(
                            Button::new("conn-open-settings-archive-list")
                                .ghost()
                                .small()
                                .icon(IconName::HardDrive)
                                .label(ConnectionsMsg::BtnConfigArchive.get(locale))
                                .tooltip(ConnectionsMsg::TooltipOpenConfigArchive.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_settings(Some(SettingsSection::ConfigArchive), cx);
                                    });
                                })),
                        )
                        .child(
                            Button::new("conn-header-new")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label(ConnectionsMsg::BtnNewConnection.get(locale))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.request_new_connection(window, cx);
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
                                .label(ConnectionsMsg::BtnBackToConnectionsList.get(locale))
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
                                    ConnectionsMsg::TitleEditConnection.get(locale)
                                } else {
                                    ConnectionsMsg::BtnNewConnection.get(locale)
                                }),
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
                                .label(
                                    if self.driver_return_tab == ConnPanelTab::Form
                                        && !use_master_detail
                                    {
                                        ConnectionsMsg::BtnBackToEditor.get(locale)
                                    } else {
                                        ConnectionsMsg::BtnBackToConnections.get(locale)
                                    },
                                )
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
                                .child(ConnectionsMsg::TitleDriverRuntime.get(locale)),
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
                                .label(ConnectionsMsg::BtnImportLocalJar.get(locale))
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
                                .label(ConnectionsMsg::BtnRefreshDetection.get(locale))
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
            ConnPanelTab::Form => self.render_form_pane(false, &tokens, cx).into_any_element(),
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

/// Environment filter option distinguishing compact trigger text (`All Envs` / `DEV` / `TEST` /
/// `PROD`) from full descriptive dropdown menu labels (`All Environments` / `Development (DEV)`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct EnvFilterSelectItem {
    value: Option<Environment>,
    trigger_label: SharedString,
    menu_label: SharedString,
}

impl SearchableListItem for EnvFilterSelectItem {
    type Value = Option<Environment>;

    fn title(&self) -> SharedString {
        self.menu_label.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        // Return the bare SharedString as an AnyElement so SelectState::display_title inherits
        // identical trigger font size, line height, and light/dark foreground color.
        Some(self.trigger_label.clone().into_any_element())
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

fn build_env_filter_items(locale: Locale) -> Vec<EnvFilterSelectItem> {
    vec![
        EnvFilterSelectItem {
            value: None,
            trigger_label: ConnectionsMsg::EnvFilterAllCompact.get(locale).into(),
            menu_label: ConnectionsMsg::EnvFilterAll.get(locale).into(),
        },
        EnvFilterSelectItem {
            value: Some(Environment::Dev),
            trigger_label: "DEV".into(),
            menu_label: ConnectionsMsg::EnvDevWithCode.get(locale).into(),
        },
        EnvFilterSelectItem {
            value: Some(Environment::Test),
            trigger_label: "TEST".into(),
            menu_label: ConnectionsMsg::EnvTestWithCode.get(locale).into(),
        },
        EnvFilterSelectItem {
            value: Some(Environment::Prod),
            trigger_label: "PROD".into(),
            menu_label: ConnectionsMsg::EnvProdWithCode.get(locale).into(),
        },
    ]
}

/// Format connection card subtitle in `locale` without a trailing user label when username is blank (e.g. SQLite).
pub fn format_connection_subtitle_for(jdbc_url: &str, username: &str, locale: Locale) -> String {
    crate::i18n::connections::format_connection_subtitle(jdbc_url, username, locale)
}

/// Format connection card subtitle without a trailing user label when username is blank (e.g. SQLite).
pub fn format_connection_subtitle(jdbc_url: &str, username: &str) -> String {
    format_connection_subtitle_for(jdbc_url, username, current_locale())
}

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
        for &loc in Locale::ALL {
            assert_eq!(
                format_connection_subtitle_for("jdbc:sqlite:/tmp/demo.db", "", loc),
                "jdbc:sqlite:/tmp/demo.db"
            );
            assert_eq!(
                format_connection_subtitle_for("jdbc:sqlite:/tmp/demo.db", "   ", loc),
                "jdbc:sqlite:/tmp/demo.db"
            );
        }
        assert_eq!(
            format_connection_subtitle_for(
                "jdbc:postgresql://localhost:5432/app",
                "postgres",
                Locale::ZhCn
            ),
            "jdbc:postgresql://localhost:5432/app  ·  用户: postgres"
        );
        assert_eq!(
            format_connection_subtitle_for(
                "jdbc:postgresql://localhost:5432/app",
                "postgres",
                Locale::ZhTw
            ),
            "jdbc:postgresql://localhost:5432/app  ·  使用者: postgres"
        );
        assert_eq!(
            format_connection_subtitle_for(
                "jdbc:postgresql://localhost:5432/app",
                "postgres",
                Locale::En
            ),
            "jdbc:postgresql://localhost:5432/app  ·  User: postgres"
        );
        zql_core::i18n::with_locale(Locale::En, || {
            assert_eq!(
                format_connection_subtitle("jdbc:postgresql://localhost:5432/app", "postgres"),
                "jdbc:postgresql://localhost:5432/app  ·  User: postgres"
            );
        });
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

        // HTTP 501 & structured machine codes
        assert!(is_driver_or_501_diagnostic("HTTP 501: not implemented"));
        assert!(is_driver_or_501_diagnostic(
            "not_implemented: dialect requires external runtime"
        ));
        assert!(is_driver_or_501_diagnostic("driver_missing: ojdbc11"));
        assert!(is_driver_or_501_diagnostic("jdbc_agent failed to start"));

        // English diagnostics
        assert!(is_driver_or_501_diagnostic(
            "External Oracle driver is not installed"
        ));
        assert!(is_driver_or_501_diagnostic("Driver not ready"));

        // Simplified Chinese diagnostics
        assert!(is_driver_or_501_diagnostic(
            "HTTP 501: 外置 JDBC 驱动未安装"
        ));
        assert!(is_driver_or_501_diagnostic("缺少 Oracle JDBC 驱动 JAR"));
        assert!(is_driver_or_501_diagnostic("驱动未就绪"));

        // Traditional Chinese diagnostics
        assert!(is_driver_or_501_diagnostic("外部驅動尚未安裝"));
        assert!(is_driver_or_501_diagnostic("驅動未就緒"));
        assert!(is_driver_or_501_diagnostic("未安裝廠商驅動"));

        // Negative cases across all three locales
        assert!(!is_driver_or_501_diagnostic("密码认证失败 (28P01)"));
        assert!(!is_driver_or_501_diagnostic("密碼驗證失敗 (28P01)"));
        assert!(!is_driver_or_501_diagnostic(
            "Authentication failed (28P01)"
        ));
        assert!(!is_driver_or_501_diagnostic("Connection refused"));
    }

    #[test]
    fn env_filter_select_items_are_trilingual_and_preserve_order() {
        use zql_core::i18n::contains_cjk;

        for &loc in Locale::ALL {
            let items = build_env_filter_items(loc);
            let values: Vec<Option<Environment>> = items.iter().map(|i| i.value).collect();
            assert_eq!(
                values,
                vec![
                    None,
                    Some(Environment::Dev),
                    Some(Environment::Test),
                    Some(Environment::Prod),
                ]
            );
            let triggers: Vec<&str> = items.iter().map(|i| i.trigger_label.as_ref()).collect();
            let menus: Vec<&str> = items.iter().map(|i| i.menu_label.as_ref()).collect();
            match loc {
                Locale::ZhCn => {
                    assert_eq!(triggers, vec!["全部环境", "DEV", "TEST", "PROD"]);
                    assert_eq!(
                        menus,
                        vec![
                            "全部环境",
                            "开发环境 (DEV)",
                            "测试环境 (TEST)",
                            "生产环境 (PROD)",
                        ]
                    );
                }
                Locale::ZhTw => {
                    assert_eq!(triggers, vec!["全部環境", "DEV", "TEST", "PROD"]);
                    assert_eq!(
                        menus,
                        vec![
                            "全部環境",
                            "開發環境 (DEV)",
                            "測試環境 (TEST)",
                            "正式環境 (PROD)",
                        ]
                    );
                }
                Locale::En => {
                    assert_eq!(triggers, vec!["All Envs", "DEV", "TEST", "PROD"]);
                    assert_eq!(
                        menus,
                        vec![
                            "All Environments",
                            "Development (DEV)",
                            "Testing (TEST)",
                            "Production (PROD)",
                        ]
                    );
                }
            }
            for item in &items {
                assert!(!item.trigger_label.trim().is_empty());
                assert!(!item.menu_label.trim().is_empty());
                assert_eq!(item.title(), item.menu_label);
                assert!(item.display_title().is_some());
                if loc == Locale::En {
                    assert!(
                        item.trigger_label.chars().count() <= 10,
                        "English compact trigger label too long for 136px Select: {:?}",
                        item.trigger_label
                    );
                    assert!(
                        !contains_cjk(item.trigger_label.as_ref()),
                        "English env filter trigger contains CJK: {:?}",
                        item.trigger_label
                    );
                    assert!(
                        !contains_cjk(item.menu_label.as_ref()),
                        "English env filter menu label contains CJK: {:?}",
                        item.menu_label
                    );
                }
            }
        }
    }

    #[test]
    fn form_env_and_ssh_auth_select_items_preserve_semantic_tones_across_locales() {
        use zql_core::i18n::contains_cjk;
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let tokens = ThemeTokens::for_mode(mode);
            for &loc in Locale::ALL {
                let env_items = build_environment_select_items(loc, &tokens);
                assert_eq!(env_items.len(), 3);
                assert_eq!(env_items[0].value, Environment::Dev);
                assert_eq!(env_items[0].tone, SelectTone::SemanticDot(tokens.success));
                assert_eq!(env_items[1].value, Environment::Test);
                assert_eq!(env_items[1].tone, SelectTone::SemanticDot(tokens.env_test));
                assert_eq!(env_items[2].value, Environment::Prod);
                assert_eq!(env_items[2].tone, SelectTone::Danger);

                let ssh_items = build_ssh_auth_select_items(loc);
                assert_eq!(ssh_items.len(), 2);
                assert_eq!(ssh_items[0].value, SshAuthMode::Password);
                assert_eq!(ssh_items[1].value, SshAuthMode::PrivateKey);
                if loc == Locale::En {
                    for it in &env_items {
                        assert!(!contains_cjk(it.label.as_ref()));
                    }
                    for it in &ssh_items {
                        assert!(!contains_cjk(it.label.as_ref()));
                    }
                }
            }
        }
    }

    #[test]
    fn rebuild_jdbc_url_preserves_tls_and_driver_parameters() {
        // PostgreSQL query params preserved across host/port/db edits (P1-05)
        assert_eq!(
            rebuild_jdbc_url_preserving_params(
                DbType::PostgreSql,
                "jdbc:postgresql://old.db:5432/prod?sslmode=verify-full&connect_timeout=10",
                "new.db",
                "5433",
                "prod_v2"
            ),
            "jdbc:postgresql://new.db:5433/prod_v2?sslmode=verify-full&connect_timeout=10"
        );
        // SQL Server semicolon attributes preserved while updating databaseName
        assert_eq!(
            rebuild_jdbc_url_preserving_params(
                DbType::SqlServer,
                "jdbc:sqlserver://old.ms:1433;databaseName=erp;encrypt=true;trustServerCertificate=false",
                "new.ms",
                "1434",
                "erp2"
            ),
            "jdbc:sqlserver://new.ms:1434;databaseName=erp2;encrypt=true;trustServerCertificate=false"
        );
        // MySQL TLS flags preserved
        assert_eq!(
            rebuild_jdbc_url_preserving_params(
                DbType::MySql,
                "jdbc:mysql://old:3306/shop?useSSL=true&requireSSL=true",
                "new.mysql",
                "3307",
                "shop"
            ),
            "jdbc:mysql://new.mysql:3307/shop?useSSL=true&requireSSL=true"
        );
        // Oracle legacy SID format + query params preserved
        assert_eq!(
            rebuild_jdbc_url_preserving_params(
                DbType::Oracle,
                "jdbc:oracle:thin:@ora1:1521:ORCL?oracle.net.ssl_version=1.2",
                "ora2",
                "1522",
                "ORCL2"
            ),
            "jdbc:oracle:thin:@ora2:1522:ORCL2?oracle.net.ssl_version=1.2"
        );
        // Oracle TNS descriptor triggers automatic manual mode
        assert!(url_requires_manual_mode(
            DbType::Oracle,
            "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(PROTOCOL=TCPS)(HOST=ora)(PORT=2484)))"
        ));
        assert!(!url_requires_manual_mode(
            DbType::PostgreSql,
            "jdbc:postgresql://db.local:5432/app?sslmode=verify-full"
        ));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn resolve_draft_test_credentials_blocks_exfiltration_when_target_changes() {
        let saved = ConnectionProfile {
            id: 1,
            name: "prod-pg".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://prod.internal:5432/app?sslmode=verify-full".into(),
            username: "app_user".into(),
            environment: Environment::Prod,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary {
                enabled: true,
                host: "bastion.internal".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                has_password: false,
                has_private_key: true,
                has_passphrase: true,
                server_fingerprint: None,
                skip_host_key_check: false,
            },
            created_at: String::new(),
            updated_at: String::new(),
        };
        let secrets = ConnectionSecrets {
            password: Some("super-secret-db-pw".into()),
            ssh_password: None,
            ssh_private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nSECRET".into()),
            ssh_passphrase: Some("key-pass".into()),
        };

        // 1. Unchanged target safely backfills stored secrets.
        let mut same_req = ConnectionRequest {
            name: saved.name.clone(),
            db_type: saved.db_type,
            jdbc_url: saved.jdbc_url.clone(),
            username: saved.username.clone(),
            password: Some(PASSWORD_MASK.into()),
            environment: Environment::Prod,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "bastion.internal".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some(PASSWORD_MASK.into()),
                passphrase: Some(PASSWORD_MASK.into()),
                server_fingerprint: None,
                skip_host_key_check: false,
            }),
        };
        resolve_draft_test_credentials(&saved, &secrets, &mut same_req, Locale::En)
            .expect("unchanged target backfills");
        assert_eq!(same_req.password.as_deref(), Some("super-secret-db-pw"));
        assert_eq!(
            same_req.ssh.as_ref().and_then(|s| s.private_key.as_deref()),
            Some("-----BEGIN OPENSSH PRIVATE KEY-----\nSECRET")
        );

        // 2. Modified DB host with masked password MUST be rejected (P1-06).
        let mut evil_db = ConnectionRequest {
            jdbc_url: "jdbc:postgresql://attacker.example:5432/app".into(),
            password: Some(PASSWORD_MASK.into()),
            ssh: None,
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(&saved, &secrets, &mut evil_db, Locale::En).is_err()
        );
        assert_eq!(evil_db.password.as_deref(), Some(PASSWORD_MASK));

        // 3. Modified SSH host with masked private key MUST be rejected (P1-06).
        let mut evil_ssh = ConnectionRequest {
            password: Some("explicit-new-pw".into()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "evil-bastion.example".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some(PASSWORD_MASK.into()),
                passphrase: Some(PASSWORD_MASK.into()),
                server_fingerprint: None,
                skip_host_key_check: false,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(&saved, &secrets, &mut evil_ssh, Locale::En).is_err()
        );

        // 4. Changing SSH jump host while keeping DB URL & masked DB password MUST be rejected
        //    even when supplying fresh attacker SSH credentials (prevents DB password exfiltration).
        let mut ssh_host_change_db_masked = ConnectionRequest {
            password: Some(PASSWORD_MASK.into()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "evil-bastion.example".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nATTACKER_KEY".into()),
                passphrase: None,
                server_fingerprint: None,
                skip_host_key_check: false,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(
                &saved,
                &secrets,
                &mut ssh_host_change_db_masked,
                Locale::En
            )
            .is_err()
        );

        // 5. Toggling SSH off while keeping masked DB password MUST be rejected.
        let mut ssh_disabled_db_masked = ConnectionRequest {
            password: Some(PASSWORD_MASK.into()),
            ssh: Some(SshTunnelConfig {
                enabled: false,
                host: "bastion.internal".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: None,
                passphrase: None,
                server_fingerprint: None,
                skip_host_key_check: false,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(
                &saved,
                &secrets,
                &mut ssh_disabled_db_masked,
                Locale::En
            )
            .is_err()
        );

        // 6. Downgrading skip_host_key_check on same host MUST be rejected (MITM guard).
        let mut ssh_downgrade_host_check = ConnectionRequest {
            password: Some("explicit-new-pw".into()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "bastion.internal".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some(PASSWORD_MASK.into()),
                passphrase: Some(PASSWORD_MASK.into()),
                server_fingerprint: None,
                skip_host_key_check: true,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(
                &saved,
                &secrets,
                &mut ssh_downgrade_host_check,
                Locale::En
            )
            .is_err()
        );

        // 7. Tampering server_fingerprint on same host MUST be rejected.
        let mut ssh_tamper_fp = ConnectionRequest {
            password: Some("explicit-new-pw".into()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "bastion.internal".into(),
                port: 22,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some(PASSWORD_MASK.into()),
                passphrase: Some(PASSWORD_MASK.into()),
                server_fingerprint: Some("SHA256:evilfingerprint".into()),
                skip_host_key_check: false,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(&saved, &secrets, &mut ssh_tamper_fp, Locale::En)
                .is_err()
        );

        // 8. Port 0 normalizes to 22: non-22 saved port + draft port 0 MUST be rejected.
        let mut saved_port_2222 = saved.clone();
        saved_port_2222.ssh.port = 2222;
        let mut draft_port_zero = ConnectionRequest {
            password: Some("explicit-new-pw".into()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "bastion.internal".into(),
                port: 0,
                username: "ops".into(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some(PASSWORD_MASK.into()),
                passphrase: Some(PASSWORD_MASK.into()),
                server_fingerprint: None,
                skip_host_key_check: false,
            }),
            ..same_req.clone()
        };
        assert!(
            resolve_draft_test_credentials(
                &saved_port_2222,
                &secrets,
                &mut draft_port_zero,
                Locale::En
            )
            .is_err()
        );

        // 9. Explicitly cleared password ("") resolves to None and succeeds even on new host.
        let mut cleared_pw = ConnectionRequest {
            jdbc_url: "jdbc:postgresql://new.internal:5432/app".into(),
            password: Some(String::new()),
            ssh: None,
            ..same_req
        };
        resolve_draft_test_credentials(&saved, &secrets, &mut cleared_pw, Locale::En)
            .expect("explicit clear succeeds");
        assert_eq!(cleared_pw.password, None);
    }
}
