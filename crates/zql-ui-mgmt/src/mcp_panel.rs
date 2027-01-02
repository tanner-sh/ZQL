use crate::i18n::mcp::{
    McpMsg, format_active_endpoint_hint, format_agent_created, format_agent_deleted,
    format_agent_key_rotated, format_agents_list_title, format_auto_config_hint,
    format_bulk_granted_readonly, format_bulk_revoked_all, format_client_binding_dedicated_label,
    format_client_binding_grants_sub, format_client_config_installed,
    format_client_config_uninstalled, format_client_stale_subtitle, format_configured_count,
    format_confirm_bulk_revoke_desc, format_confirm_delete_agent_desc,
    format_confirm_enable_conn_mgmt_desc, format_confirm_enable_prod_desc,
    format_confirm_remove_origin_desc, format_confirm_rotate_key_desc,
    format_confirm_uninstall_client_desc, format_err_invalid_limit_field,
    format_err_limit_bounds_conflict, format_grant_drawer_showing, format_grant_drawer_title,
    format_granted_ratio, format_installed_count, format_more_grants_badge,
    format_onetime_key_banner, format_origin_added, format_origin_removed, format_origins_title,
    format_prod_grant_confirm_action, format_rotate_and_install_custom_desc,
    format_rotate_and_install_desc, format_rotate_and_install_title, format_sub_tab_agents,
};
pub use crate::mcp_clients::{
    DetectedMcpClient, McpClientConfigStatus, McpClientGuideKind, build_mcp_client_guide_json,
};
use crate::mcp_clients::{
    build_mcp_env_var_recommendation, detect_installed_clients_for, install_mcp_client_config_for,
    uninstall_mcp_client_config_for,
};
use crate::runtime::{ensure_production_confirmation, request_confirmation, update_weak};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Deferred, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use zql_client::WorkbenchClient;
use zql_core::i18n::Locale;
use zql_core::{
    ConnectionProfile, DbType, Environment, McpAccessLevel, McpAgentConnectionGrant,
    McpAgentGrantInput, McpAgentRecord, McpAgentUpsertRequest, McpAgentView,
    McpConfigUpdateRequest, McpConfigView, McpSettings, validate_mcp_settings,
};
use zql_ui_shell::{
    AppState, CONTROL_MD, CONTROL_SM, ConfirmationPrompt, DRAWER_BROWSE_WIDTH, DrawerShell,
    DropdownOption, DropdownSelect, DropdownTone, FONT_MD, FONT_MONO, FONT_SM, ICON_SM,
    MGMT_CONTENT_MAX_W, OverlayCloseCallback, PanelEmpty, PanelLoading, SPACE_2XS, SPACE_LG,
    SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, SegmentedControl, SegmentedOption, ThemeTokens,
    WorkbenchEvent, callout_box, centered_content, connection_avatar, connection_env_badge,
    control_well_bg, db_type_monogram, flat_row, form_cell, form_row, inline_feedback_banner,
    labeled_field, list_row, mono_code_badge, neutral_badge, panel_toolbar, readonly_badge_for,
    section_card, section_group, settings_card, status_beacon, styled_form_select, tinted_badge,
    zql_icon_button,
};

/// Only reuse an in-memory newly revealed API key for one-click IDE configuration when its
/// `agent_id` matches the explicitly targeted agent identifier (`P1-10`).
pub(crate) fn reusable_revealed_key_for_agent<'a>(
    revealed: Option<&'a (String, String)>,
    target_agent_id: &str,
) -> Option<(&'a str, &'a str)> {
    let (aid, key) = revealed?;
    if aid.eq_ignore_ascii_case(target_agent_id) {
        Some((aid.as_str(), key.as_str()))
    } else {
        None
    }
}

/// Only reuse an in-memory newly revealed API key for one-click IDE configuration when its
/// `agent_id` matches the target client's dedicated agent identifier (`P1-10`).
pub(crate) fn reusable_revealed_key_for_client(
    revealed: Option<&(String, String)>,
    kind: McpClientGuideKind,
) -> Option<(&str, &str)> {
    reusable_revealed_key_for_agent(revealed, kind.default_agent_id())
}

/// Filter options inside the right-hand Agent Connection Grants drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantDrawerFilter {
    All,
    GrantedOnly,
    UngrantedOnly,
    EnvProd,
    EnvTest,
    EnvDev,
}

/// Selected Agent binding for a local MCP client one-click setup row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClientAgentBinding {
    /// Default isolated per-client Agent (`kind.default_agent_id()`).
    DedicatedDefault,
    /// Explicitly chosen existing custom Agent (e.g. `"mine"`).
    Existing(String),
}

/// Outcome of resolving which Agent key to write during one-click client configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OneClickAgentResolution {
    ReuseRevealedKey {
        agent_id: String,
        api_key: String,
    },
    AutoCreateDedicated {
        agent_id: String,
    },
    ConfirmRotateExisting {
        agent_id: String,
        is_custom_agent: bool,
        allow_production: bool,
        allow_connection_management: bool,
        granted_connections: usize,
    },
    AgentDisabled {
        agent_id: String,
    },
}

/// Resolve the exact Agent action for one-click client configuration while preserving `P1-10`
/// isolation for `DedicatedDefault` and supporting explicit existing custom Agent selection.
pub(crate) fn resolve_one_click_agent_action(
    kind: McpClientGuideKind,
    binding: &ClientAgentBinding,
    agents: &[McpAgentRecord],
    revealed: Option<&(String, String)>,
) -> OneClickAgentResolution {
    let default_id = kind.default_agent_id();
    let (target_agent_id, is_custom_agent) = match binding {
        ClientAgentBinding::DedicatedDefault => (default_id.to_string(), false),
        ClientAgentBinding::Existing(chosen) => {
            if let Some(found) = agents
                .iter()
                .find(|a| a.agent_id.eq_ignore_ascii_case(chosen))
            {
                let custom = !found.agent_id.eq_ignore_ascii_case(default_id);
                (found.agent_id.clone(), custom)
            } else {
                // Fall back to dedicated default if the previously selected custom Agent was deleted.
                (default_id.to_string(), false)
            }
        }
    };

    let existing_record = agents
        .iter()
        .find(|a| a.agent_id.eq_ignore_ascii_case(&target_agent_id));

    if let Some(rec) = existing_record
        && !rec.enabled
    {
        return OneClickAgentResolution::AgentDisabled {
            agent_id: rec.agent_id.clone(),
        };
    }

    if let Some((aid, key)) = reusable_revealed_key_for_agent(revealed, &target_agent_id) {
        return OneClickAgentResolution::ReuseRevealedKey {
            agent_id: aid.to_string(),
            api_key: key.to_string(),
        };
    }

    match existing_record {
        None => OneClickAgentResolution::AutoCreateDedicated {
            agent_id: target_agent_id,
        },
        Some(rec) => OneClickAgentResolution::ConfirmRotateExisting {
            agent_id: rec.agent_id.clone(),
            is_custom_agent,
            allow_production: rec.allow_production,
            allow_connection_management: rec.allow_connection_management,
            granted_connections: rec.connections.len(),
        },
    }
}

fn grant_level_rank(level: Option<McpAccessLevel>) -> u8 {
    match level {
        Some(McpAccessLevel::Full) => 0,
        Some(McpAccessLevel::DataWrite) => 1,
        Some(McpAccessLevel::ReadOnly) => 2,
        None => 3,
    }
}

fn truncate_display_name(name: &str, max_chars: usize) -> String {
    let mut chars = name.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

/// Return an Agent's granted connections sorted by privilege severity (`Full > DataWrite > ReadOnly`)
/// then connection name, so highest-risk grants appear first in summaries.
pub(crate) fn sorted_agent_grants<'a>(
    agent: &McpAgentRecord,
    connections: &'a [ConnectionProfile],
) -> Vec<(&'a ConnectionProfile, McpAccessLevel)> {
    let mut rows: Vec<(&ConnectionProfile, McpAccessLevel)> = agent
        .connections
        .iter()
        .filter_map(|g| {
            connections
                .iter()
                .find(|c| c.id == g.connection_id)
                .map(|c| (c, g.access_level))
        })
        .collect();
    rows.sort_by(|(a_conn, a_lvl), (b_conn, b_lvl)| {
        grant_level_rank(Some(*a_lvl))
            .cmp(&grant_level_rank(Some(*b_lvl)))
            .then_with(|| a_conn.name.to_lowercase().cmp(&b_conn.name.to_lowercase()))
    });
    rows
}

/// Build a concise secondary line for a connection (`[Group · ]Dialect · endpoint`), stripping
/// JDBC prefix, query strings, and any embedded credential segment.
pub(crate) fn summarize_connection_endpoint(conn: &ConnectionProfile) -> String {
    let dialect_name = match conn.db_type {
        DbType::Sqlite => "SQLite",
        DbType::MySql => "MySQL",
        DbType::MariaDb => "MariaDB",
        DbType::PostgreSql => "PostgreSQL",
        DbType::Oracle => "Oracle",
        DbType::Dameng => "Dameng",
        DbType::OceanBaseMySql => "OceanBase (MySQL)",
        DbType::OceanBaseOracle => "OceanBase (Oracle)",
        DbType::SqlServer => "SQL Server",
        DbType::ClickHouse => "ClickHouse",
        DbType::H2 => "H2",
    };

    let raw = conn.jdbc_url.trim();
    let stripped = raw
        .strip_prefix("jdbc:")
        .unwrap_or(raw)
        .split_once("://")
        .map(|(_, rest)| rest)
        .or_else(|| {
            raw.strip_prefix("jdbc:")
                .and_then(|s| s.split_once(':'))
                .map(|(_, rest)| rest)
        })
        .unwrap_or(raw);
    let no_query = stripped
        .split(&['?', ';'][..])
        .next()
        .unwrap_or(stripped)
        .trim();
    let no_creds = match no_query.rsplit_once('@') {
        Some((_, host_part)) if !host_part.is_empty() => host_part,
        _ => no_query,
    };

    let mut parts: Vec<&str> = Vec::new();
    if let Some(group) = conn.group_name.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        parts.push(group);
    }
    parts.push(dialect_name);
    if !no_creds.is_empty() {
        parts.push(no_creds);
    }
    parts.join(" · ")
}

/// Filter and sort connections for the right-hand Connection Grants drawer:
/// granted connections appear first (highest privilege first), then ungranted; within each tier
/// connections are sorted by group name and connection name.
pub(crate) fn filter_and_sort_connections_for_drawer<'a>(
    connections: &'a [ConnectionProfile],
    agent: &McpAgentRecord,
    query: &str,
    filter: GrantDrawerFilter,
) -> Vec<&'a ConnectionProfile> {
    let q = query.trim().to_lowercase();
    let level_for = |cid: i64| {
        agent
            .connections
            .iter()
            .find(|g| g.connection_id == cid)
            .map(|g| g.access_level)
    };

    let mut items: Vec<&ConnectionProfile> = connections
        .iter()
        .filter(|c| {
            let lvl = level_for(c.id);
            let passes_filter = match filter {
                GrantDrawerFilter::All => true,
                GrantDrawerFilter::GrantedOnly => lvl.is_some(),
                GrantDrawerFilter::UngrantedOnly => lvl.is_none(),
                GrantDrawerFilter::EnvProd => c.environment == Environment::Prod,
                GrantDrawerFilter::EnvTest => c.environment == Environment::Test,
                GrantDrawerFilter::EnvDev => c.environment == Environment::Dev,
            };
            if !passes_filter {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let endpoint_summary = summarize_connection_endpoint(c).to_lowercase();
            c.name.to_lowercase().contains(&q)
                || c.group_name
                    .as_deref()
                    .is_some_and(|g| g.to_lowercase().contains(&q))
                || endpoint_summary.contains(&q)
                || db_type_monogram(c.db_type).to_lowercase().contains(&q)
        })
        .collect();

    items.sort_by(|a, b| {
        grant_level_rank(level_for(a.id))
            .cmp(&grant_level_rank(level_for(b.id)))
            .then_with(|| {
                let ga = a.group_name.as_deref().unwrap_or("").to_lowercase();
                let gb = b.group_name.as_deref().unwrap_or("").to_lowercase();
                ga.cmp(&gb)
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    items
}

/// Bulk-grant `ReadOnly` to currently visible ungranted non-`PROD` connections without downgrading
/// existing higher grants or silently touching any `PROD` connection.
pub(crate) fn compute_bulk_readonly_grants(
    existing: &[(i64, McpAccessLevel)],
    visible_connections: &[ConnectionProfile],
) -> (Vec<(i64, McpAccessLevel)>, usize, usize) {
    let mut grants: Vec<(i64, McpAccessLevel)> = existing.to_vec();
    let mut added = 0usize;
    let mut skipped_prod = 0usize;

    for conn in visible_connections {
        if grants.iter().any(|(id, _)| *id == conn.id) {
            continue;
        }
        if conn.environment == Environment::Prod {
            skipped_prod += 1;
            continue;
        }
        grants.push((conn.id, McpAccessLevel::ReadOnly));
        added += 1;
    }

    (grants, added, skipped_prod)
}

/// Validate a proposed per-connection MCP access level grant change (`UI-17`).
/// Returns `Ok(true)` when the change grants Write/Full access to a `PROD` connection and
/// therefore requires `TypedConfirmationModal` exact-name confirmation.
pub(crate) fn validate_mcp_grant_change(
    conn: &ConnectionProfile,
    agent: &McpAgentRecord,
    target_level: Option<McpAccessLevel>,
    locale: Locale,
) -> Result<bool, String> {
    let is_write_tier = matches!(
        target_level,
        Some(McpAccessLevel::DataWrite | McpAccessLevel::Full)
    );
    if is_write_tier && conn.readonly {
        return Err(McpMsg::ErrReadonlyConnWriteDenied.get(locale).to_string());
    }
    if is_write_tier && conn.environment == Environment::Prod {
        if !agent.allow_production {
            return Err(McpMsg::ErrProdGrantRequiresAllowProd
                .get(locale)
                .to_string());
        }
        return Ok(true);
    }
    Ok(false)
}

#[derive(Clone, Debug)]
pub(crate) struct RawMcpSettingsFields {
    pub default_query_rows: String,
    pub max_query_rows: String,
    pub max_result_cells: String,
    pub max_result_text_chars: String,
    pub max_cell_text_chars: String,
    pub max_sql_chars: String,
    pub query_timeout_seconds: String,
    pub execute_timeout_seconds: String,
    pub export_max_kilobytes: String,
    pub script_max_concurrent_per_connection: String,
    pub metadata_page_size: String,
    pub max_metadata_page_size: String,
    pub table_page_size: String,
    pub max_table_page_size: String,
    pub session_ttl_minutes: String,
}

/// Strictly parse all 15 MCP limit fields, verify lower<=upper bounds, and run `zql_store::validate_mcp_settings` (`P2-17`).
pub(crate) fn parse_and_validate_mcp_settings(
    raw: &RawMcpSettingsFields,
    base: &McpSettings,
    locale: Locale,
) -> Result<McpSettings, String> {
    let parse_pos = |text: &str, label_msg: McpMsg| -> Result<i32, String> {
        text.trim()
            .parse::<i32>()
            .ok()
            .filter(|&v| v >= 1)
            .ok_or_else(|| format_err_invalid_limit_field(label_msg.get(locale), locale))
    };

    let mut s = base.clone();
    s.default_query_rows = parse_pos(&raw.default_query_rows, McpMsg::FieldDefaultQueryRows)?;
    s.max_query_rows = parse_pos(&raw.max_query_rows, McpMsg::FieldMaxQueryRows)?;
    s.max_result_cells = parse_pos(&raw.max_result_cells, McpMsg::FieldMaxResultCells)?;
    s.max_result_text_chars =
        parse_pos(&raw.max_result_text_chars, McpMsg::FieldMaxResultTextChars)?;
    s.max_cell_text_chars = parse_pos(&raw.max_cell_text_chars, McpMsg::FieldMaxCellTextChars)?;
    s.max_sql_chars = parse_pos(&raw.max_sql_chars, McpMsg::FieldMaxSqlChars)?;
    s.query_timeout_seconds = parse_pos(&raw.query_timeout_seconds, McpMsg::FieldQueryTimeout)?;
    s.execute_timeout_seconds = parse_pos(&raw.execute_timeout_seconds, McpMsg::FieldExecTimeout)?;
    s.export_max_kilobytes = parse_pos(&raw.export_max_kilobytes, McpMsg::FieldExportMaxKb)?;
    s.script_max_concurrent_per_connection = parse_pos(
        &raw.script_max_concurrent_per_connection,
        McpMsg::FieldScriptMaxConc,
    )?;
    s.metadata_page_size = parse_pos(&raw.metadata_page_size, McpMsg::FieldMetaPageSize)?;
    s.max_metadata_page_size =
        parse_pos(&raw.max_metadata_page_size, McpMsg::FieldMaxMetaPageSize)?;
    s.table_page_size = parse_pos(&raw.table_page_size, McpMsg::FieldTablePageSize)?;
    s.max_table_page_size = parse_pos(&raw.max_table_page_size, McpMsg::FieldMaxTablePageSize)?;
    s.session_ttl_minutes = parse_pos(&raw.session_ttl_minutes, McpMsg::FieldSessionTtl)?;

    if s.default_query_rows > s.max_query_rows {
        return Err(format_err_limit_bounds_conflict(
            McpMsg::FieldDefaultQueryRows.get(locale),
            McpMsg::FieldMaxQueryRows.get(locale),
            locale,
        ));
    }
    if s.max_cell_text_chars > s.max_result_text_chars {
        return Err(format_err_limit_bounds_conflict(
            McpMsg::FieldMaxCellTextChars.get(locale),
            McpMsg::FieldMaxResultTextChars.get(locale),
            locale,
        ));
    }
    if s.metadata_page_size > s.max_metadata_page_size {
        return Err(format_err_limit_bounds_conflict(
            McpMsg::FieldMetaPageSize.get(locale),
            McpMsg::FieldMaxMetaPageSize.get(locale),
            locale,
        ));
    }
    if s.table_page_size > s.max_table_page_size {
        return Err(format_err_limit_bounds_conflict(
            McpMsg::FieldTablePageSize.get(locale),
            McpMsg::FieldMaxTablePageSize.get(locale),
            locale,
        ));
    }
    validate_mcp_settings(&s).map_err(|e| e.message)?;
    Ok(s)
}

/// Compute the next per-connection grant list when directly setting `conn_id` to `level`
/// (`None` revokes access without passing through higher privilege tiers).
pub(crate) fn apply_agent_connection_grant(
    existing: &[(i64, McpAccessLevel)],
    conn_id: i64,
    level: Option<McpAccessLevel>,
) -> Vec<(i64, McpAccessLevel)> {
    let mut grants: Vec<(i64, McpAccessLevel)> = existing.to_vec();
    if let Some(pos) = grants.iter().position(|(id, _)| *id == conn_id) {
        match level {
            Some(lvl) => grants[pos].1 = lvl,
            None => {
                grants.remove(pos);
            }
        }
    } else if let Some(lvl) = level {
        grants.push((conn_id, lvl));
    }
    grants
}

fn build_guide_kind_items(locale: Locale) -> Vec<PlainSelectItem<McpClientGuideKind>> {
    McpClientGuideKind::ALL
        .iter()
        .copied()
        .map(|gk| {
            PlainSelectItem::new(
                gk,
                format!("{} · {}", gk.label_for(locale), gk.format_badge()),
            )
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum McpSubTab {
    Settings,
    Agents,
    Guides,
}

fn default_mcp_settings() -> McpSettings {
    McpSettings {
        enabled: true,
        default_query_rows: 100,
        max_query_rows: 500,
        max_result_cells: 20_000,
        max_result_text_chars: 1_000_000,
        max_cell_text_chars: 20_000,
        max_sql_chars: 200_000,
        query_timeout_seconds: 30,
        execute_timeout_seconds: 60,
        export_max_kilobytes: 1024,
        script_max_concurrent_per_connection: 1,
        metadata_page_size: 50,
        max_metadata_page_size: 200,
        table_page_size: 50,
        max_table_page_size: 100,
        session_ttl_minutes: 120,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

fn mcp_config_view_to_settings(cfg: &McpConfigView, fallback: &McpSettings) -> McpSettings {
    let get = |key: &str, default_val: i32| -> i32 {
        cfg.limits
            .get(key)
            .and_then(|&v| i32::try_from(v).ok())
            .unwrap_or(default_val)
    };
    let script_conc = cfg
        .limits
        .get("maxScriptsPerConnection")
        .or_else(|| cfg.limits.get("scriptMaxConcurrentPerConnection"))
        .and_then(|&v| i32::try_from(v).ok())
        .unwrap_or(fallback.script_max_concurrent_per_connection);
    McpSettings {
        enabled: cfg.enabled,
        default_query_rows: get("defaultQueryRows", fallback.default_query_rows),
        max_query_rows: get("maxQueryRows", fallback.max_query_rows),
        max_result_cells: get("maxResultCells", fallback.max_result_cells),
        max_result_text_chars: get("maxResultTextChars", fallback.max_result_text_chars),
        max_cell_text_chars: get("maxCellTextChars", fallback.max_cell_text_chars),
        max_sql_chars: get("maxSqlChars", fallback.max_sql_chars),
        query_timeout_seconds: get("queryTimeoutSeconds", fallback.query_timeout_seconds),
        execute_timeout_seconds: get("executeTimeoutSeconds", fallback.execute_timeout_seconds),
        export_max_kilobytes: get("exportMaxKilobytes", fallback.export_max_kilobytes),
        script_max_concurrent_per_connection: script_conc,
        metadata_page_size: get("metadataPageSize", fallback.metadata_page_size),
        max_metadata_page_size: get("maxMetadataPageSize", fallback.max_metadata_page_size),
        table_page_size: get("tablePageSize", fallback.table_page_size),
        max_table_page_size: get("maxTablePageSize", fallback.max_table_page_size),
        session_ttl_minutes: get("sessionTtlMinutes", fallback.session_ttl_minutes),
        created_at: fallback.created_at.clone(),
        updated_at: fallback.updated_at.clone(),
    }
}

fn mcp_settings_to_limits_map(s: &McpSettings) -> BTreeMap<String, i64> {
    let mut m = BTreeMap::new();
    m.insert("defaultQueryRows".into(), i64::from(s.default_query_rows));
    m.insert("maxQueryRows".into(), i64::from(s.max_query_rows));
    m.insert("maxResultCells".into(), i64::from(s.max_result_cells));
    m.insert(
        "maxResultTextChars".into(),
        i64::from(s.max_result_text_chars),
    );
    m.insert("maxCellTextChars".into(), i64::from(s.max_cell_text_chars));
    m.insert("maxSqlChars".into(), i64::from(s.max_sql_chars));
    m.insert(
        "queryTimeoutSeconds".into(),
        i64::from(s.query_timeout_seconds),
    );
    m.insert(
        "executeTimeoutSeconds".into(),
        i64::from(s.execute_timeout_seconds),
    );
    m.insert("exportMaxKilobytes".into(), i64::from(s.export_max_kilobytes));
    m.insert(
        "maxScriptsPerConnection".into(),
        i64::from(s.script_max_concurrent_per_connection),
    );
    m.insert("metadataPageSize".into(), i64::from(s.metadata_page_size));
    m.insert(
        "maxMetadataPageSize".into(),
        i64::from(s.max_metadata_page_size),
    );
    m.insert("tablePageSize".into(), i64::from(s.table_page_size));
    m.insert("maxTablePageSize".into(), i64::from(s.max_table_page_size));
    m.insert("sessionTtlMinutes".into(), i64::from(s.session_ttl_minutes));
    m
}

fn mcp_agent_view_to_record(v: McpAgentView) -> McpAgentRecord {
    let aid = v.agent_id.clone();
    McpAgentRecord {
        id: v.id,
        agent_id: v.agent_id,
        enabled: v.enabled,
        allow_production: v.allow_production,
        allow_connection_management: v.allow_connection_management,
        connections: v
            .grants
            .into_iter()
            .map(|g| McpAgentConnectionGrant {
                agent_id: aid.clone(),
                connection_id: g.connection_id,
                access_level: g.access_level,
            })
            .collect(),
        created_at: v.created_at,
        updated_at: v.updated_at,
    }
}

fn grants_to_inputs(grants: &[(i64, McpAccessLevel)]) -> Vec<McpAgentGrantInput> {
    grants
        .iter()
        .map(|&(connection_id, access_level)| McpAgentGrantInput {
            connection_id,
            access_level,
        })
        .collect()
}

/// Embedded MCP Server management panel: enable toggle, Allowed Origins, all 15 resource limits,
/// Agent CRUD + key rotation + per-connection access level matrix, and Client Setup Guides.
pub struct McpPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    sub_tab: McpSubTab,

    // Settings
    settings: McpSettings,
    origins: Vec<String>,
    new_origin_input: Entity<InputState>,
    f_default_rows: Entity<InputState>,
    f_max_rows: Entity<InputState>,
    f_max_cells: Entity<InputState>,
    f_max_text_chars: Entity<InputState>,
    f_max_cell_chars: Entity<InputState>,
    f_max_sql_chars: Entity<InputState>,
    f_query_timeout: Entity<InputState>,
    f_exec_timeout: Entity<InputState>,
    f_export_kb: Entity<InputState>,
    f_script_conc: Entity<InputState>,
    f_meta_page: Entity<InputState>,
    f_max_meta_page: Entity<InputState>,
    f_table_page: Entity<InputState>,
    f_max_table_page: Entity<InputState>,
    f_session_ttl: Entity<InputState>,

    // Agents & Connection Grants drawer
    agents: Vec<McpAgentRecord>,
    new_agent_id_input: Entity<InputState>,
    new_agent_allow_prod: bool,
    new_agent_allow_conn_mgmt: bool,
    revealed_api_key: Option<(String, String)>, // (agent_id, api_key)
    grant_drawer_agent_id: Option<String>,
    grant_drawer_focus: FocusHandle,
    grant_search_input: Entity<InputState>,
    grant_filter: GrantDrawerFilter,

    // Client guides, custom Agent bindings & auto-detected local agents
    guide_kind: McpClientGuideKind,
    guide_kind_user_selected: bool,
    guide_kind_select: Entity<SelectState<SearchableVec<PlainSelectItem<McpClientGuideKind>>>>,
    guide_editor: Entity<EditorState>,
    client_agent_bindings: HashMap<McpClientGuideKind, ClientAgentBinding>,
    detected_clients: Vec<DetectedMcpClient>,
    detecting_clients: bool,
    detect_generation: u64,
    auto_detect_clients: bool,
    client_io_busy: bool,

    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

struct ClientConfigWriteParams {
    kind: McpClientGuideKind,
    config_path: PathBuf,
    agent_id: String,
    api_key: String,
    auto_created: bool,
}

struct AgentFlagsUpdate {
    agent_id: String,
    next_enabled: bool,
    next_allow_prod: bool,
    next_allow_conn_mgmt: bool,
    enabling_prod: bool,
    enabling_conn_mgmt: bool,
}

impl McpPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let local_detect = app_state.read(cx).capabilities().local_mcp_client_config;
        Self::new_with_auto_detect(client, app_state, local_detect, window, cx)
    }

    fn new_with_auto_detect(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        auto_detect_clients: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = default_mcp_settings();
        let origins = Vec::new();
        let agents = Vec::new();

        let num_input = |val: i32, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(val.to_string()))
        };

        let initial_locale = app_state.read(cx).locale();
        let initial_endpoint = app_state
            .read(cx)
            .trailing_status
            .as_deref()
            .map(|t| {
                format!(
                    "{}/mcp",
                    t.trim_start_matches("MCP/CLI: ").trim_end_matches('/')
                )
            })
            .unwrap_or_else(|| "http://127.0.0.1:15173/mcp".to_string());
        let initial_guide_kind = McpClientGuideKind::CodexCli;
        let guide_items = build_guide_kind_items(initial_locale);
        let init_guide_ix = McpClientGuideKind::ALL
            .iter()
            .position(|&gk| gk == initial_guide_kind)
            .unwrap_or(0);
        let guide_kind_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(guide_items),
                Some(IndexPath::new(init_guide_ix)),
                window,
                cx,
            )
        });
        let guide_sub = cx.subscribe_in(
            &guide_kind_select,
            window,
            |this,
             _,
             ev: &SelectEvent<SearchableVec<PlainSelectItem<McpClientGuideKind>>>,
             window,
             cx| {
                if let SelectEvent::Confirm(Some(gk)) = ev {
                    this.guide_kind = *gk;
                    this.guide_kind_user_selected = true;
                    this.update_guide_text(window, cx);
                    cx.notify();
                }
            },
        );
        let guide_text = build_mcp_client_guide_json(initial_guide_kind, &initial_endpoint, "");
        let guide_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(initial_guide_kind.editor_language())
                .line_number(true)
                .soft_wrap(false)
                .default_value(guide_text)
        });

        let grant_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(McpMsg::GrantDrawerSearchPlaceholder.get(initial_locale))
        });
        let grant_search_sub = cx.subscribe_in(
            &grant_search_input,
            window,
            |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                match ev {
                    WorkbenchEvent::LanguageChanged(locale) => {
                        let locale = *locale;
                        this.new_origin_input.update(cx, |input, cx| {
                            input.set_placeholder(
                                McpMsg::OriginInputPlaceholder.get(locale),
                                window,
                                cx,
                            );
                        });
                        this.new_agent_id_input.update(cx, |input, cx| {
                            input.set_placeholder(
                                McpMsg::AgentIdInputPlaceholder.get(locale),
                                window,
                                cx,
                            );
                        });
                        this.grant_search_input.update(cx, |input, cx| {
                            input.set_placeholder(
                                McpMsg::GrantDrawerSearchPlaceholder.get(locale),
                                window,
                                cx,
                            );
                        });
                        let cur_kind = this.guide_kind;
                        let items = build_guide_kind_items(locale);
                        this.guide_kind_select.update(cx, |sel, cx| {
                            sel.set_items(SearchableVec::new(items), window, cx);
                            sel.set_selected_value(&cur_kind, window, cx);
                        });
                        this.refresh_detected_clients_for(locale, window, cx);
                        this.update_guide_text(window, cx);
                        cx.notify();
                    }
                    // Reload MCP settings/agents when a config archive import refreshes connections (`P3-04`).
                    WorkbenchEvent::ConnectionsChanged => {
                        this.reload_all_and_sync_inputs(window, cx);
                    }
                    _ => {}
                }
            },
        );

        let mut view = Self {
            client,
            app_state,
            sub_tab: McpSubTab::Settings,
            f_default_rows: num_input(settings.default_query_rows, window, cx),
            f_max_rows: num_input(settings.max_query_rows, window, cx),
            f_max_cells: num_input(settings.max_result_cells, window, cx),
            f_max_text_chars: num_input(settings.max_result_text_chars, window, cx),
            f_max_cell_chars: num_input(settings.max_cell_text_chars, window, cx),
            f_max_sql_chars: num_input(settings.max_sql_chars, window, cx),
            f_query_timeout: num_input(settings.query_timeout_seconds, window, cx),
            f_exec_timeout: num_input(settings.execute_timeout_seconds, window, cx),
            f_export_kb: num_input(settings.export_max_kilobytes, window, cx),
            f_script_conc: num_input(settings.script_max_concurrent_per_connection, window, cx),
            f_meta_page: num_input(settings.metadata_page_size, window, cx),
            f_max_meta_page: num_input(settings.max_metadata_page_size, window, cx),
            f_table_page: num_input(settings.table_page_size, window, cx),
            f_max_table_page: num_input(settings.max_table_page_size, window, cx),
            f_session_ttl: num_input(settings.session_ttl_minutes, window, cx),
            settings,
            origins,
            new_origin_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(McpMsg::OriginInputPlaceholder.get(initial_locale))
            }),
            agents,
            new_agent_id_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(McpMsg::AgentIdInputPlaceholder.get(initial_locale))
            }),
            new_agent_allow_prod: false,
            new_agent_allow_conn_mgmt: false,
            revealed_api_key: None,
            grant_drawer_agent_id: None,
            grant_drawer_focus: cx.focus_handle(),
            grant_search_input,
            grant_filter: GrantDrawerFilter::All,
            guide_kind: initial_guide_kind,
            guide_kind_user_selected: false,
            guide_kind_select,
            guide_editor,
            client_agent_bindings: HashMap::new(),
            detected_clients: Vec::new(),
            detecting_clients: false,
            detect_generation: 0,
            auto_detect_clients,
            client_io_busy: false,
            status_msg: None,
            _subs: vec![guide_sub, grant_search_sub, app_state_sub, lang_sub],
        };
        view.reload_all_and_sync_inputs(window, cx);
        // Run filesystem/PATH client detection asynchronously on GPUI background executor (`P2-17`).
        if auto_detect_clients {
            view.refresh_detected_clients_for(initial_locale, window, cx);
        }
        view
    }

    fn sync_settings_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &self.settings;
        for (inp, val) in [
            (&self.f_default_rows, s.default_query_rows),
            (&self.f_max_rows, s.max_query_rows),
            (&self.f_max_cells, s.max_result_cells),
            (&self.f_max_text_chars, s.max_result_text_chars),
            (&self.f_max_cell_chars, s.max_cell_text_chars),
            (&self.f_max_sql_chars, s.max_sql_chars),
            (&self.f_query_timeout, s.query_timeout_seconds),
            (&self.f_exec_timeout, s.execute_timeout_seconds),
            (&self.f_export_kb, s.export_max_kilobytes),
            (&self.f_script_conc, s.script_max_concurrent_per_connection),
            (&self.f_meta_page, s.metadata_page_size),
            (&self.f_max_meta_page, s.max_metadata_page_size),
            (&self.f_table_page, s.table_page_size),
            (&self.f_max_table_page, s.max_table_page_size),
            (&self.f_session_ttl, s.session_ttl_minutes),
        ] {
            let txt = val.to_string();
            inp.update(cx, |i, cx| i.set_value(txt, window, cx));
        }
    }

    fn apply_config_view(
        &mut self,
        cfg: McpConfigView,
        sync_inputs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = mcp_config_view_to_settings(&cfg, &self.settings);
        self.origins = cfg.allowed_origins;
        self.agents = cfg
            .agents
            .into_iter()
            .map(mcp_agent_view_to_record)
            .collect();

        if let Some(ref open_id) = self.grant_drawer_agent_id
            && !self
                .agents
                .iter()
                .any(|a| a.agent_id.eq_ignore_ascii_case(open_id))
        {
            self.grant_drawer_agent_id = None;
        }

        let live_agents = &self.agents;
        self.client_agent_bindings.retain(|_, binding| match binding {
            ClientAgentBinding::DedicatedDefault => true,
            ClientAgentBinding::Existing(aid) => live_agents
                .iter()
                .any(|a| a.agent_id.eq_ignore_ascii_case(aid)),
        });

        if sync_inputs {
            self.sync_settings_inputs(window, cx);
        }
        cx.notify();
    }

    fn reload_all_and_sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_async(true, window, cx);
    }

    fn reload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_async(false, window, cx);
    }

    fn reload_async(&mut self, sync_inputs: bool, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().mcp_config().await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(cfg) => this.apply_config_view(cfg, sync_inputs, window, cx),
                Err(err) => {
                    this.status_msg = Some((false, err.message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn find_agent_by_id(&self, agent_id: &str) -> Option<McpAgentRecord> {
        self.agents
            .iter()
            .find(|a| a.agent_id.eq_ignore_ascii_case(agent_id))
            .cloned()
    }

    fn open_grants_drawer(
        &mut self,
        agent_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grant_drawer_agent_id = Some(agent_id);
        self.grant_filter = GrantDrawerFilter::All;
        self.status_msg = None;
        self.grant_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&self.grant_drawer_focus, cx);
        cx.notify();
    }

    fn close_grants_drawer(&mut self, cx: &mut Context<Self>) {
        if self.grant_drawer_agent_id.take().is_some() {
            cx.notify();
        }
    }

    fn effective_binding_for_client(&self, kind: McpClientGuideKind) -> ClientAgentBinding {
        match self.client_agent_bindings.get(&kind) {
            Some(ClientAgentBinding::Existing(aid))
                if self
                    .agents
                    .iter()
                    .any(|a| a.agent_id.eq_ignore_ascii_case(aid)) =>
            {
                ClientAgentBinding::Existing(aid.clone())
            }
            _ => ClientAgentBinding::DedicatedDefault,
        }
    }

    fn effective_binding_agent_id(&self, kind: McpClientGuideKind) -> String {
        match self.effective_binding_for_client(kind) {
            ClientAgentBinding::DedicatedDefault => kind.default_agent_id().to_string(),
            ClientAgentBinding::Existing(aid) => aid,
        }
    }

    fn set_client_agent_binding(
        &mut self,
        kind: McpClientGuideKind,
        binding: ClientAgentBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match binding {
            ClientAgentBinding::DedicatedDefault => {
                self.client_agent_bindings.remove(&kind);
            }
            ClientAgentBinding::Existing(aid) => {
                if aid.eq_ignore_ascii_case(kind.default_agent_id()) {
                    self.client_agent_bindings.remove(&kind);
                } else {
                    self.client_agent_bindings
                        .insert(kind, ClientAgentBinding::Existing(aid));
                }
            }
        }
        if self.guide_kind == kind {
            self.update_guide_text(window, cx);
        }
        cx.notify();
    }

    fn bulk_grant_visible_readonly(
        &mut self,
        agent: &McpAgentRecord,
        visible_connections: Vec<ConnectionProfile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let existing: Vec<(i64, McpAccessLevel)> = agent
            .connections
            .iter()
            .map(|g| (g.connection_id, g.access_level))
            .collect();
        let (next_grants, added, skipped_prod) =
            compute_bulk_readonly_grants(&existing, &visible_connections);
        if added == 0 {
            self.status_msg = Some((
                false,
                McpMsg::ErrBulkNoEligibleReadOnly.get(locale).to_string(),
            ));
            cx.notify();
            return;
        }
        let agent_id = agent.agent_id.clone();
        let db_id = agent.id;
        let req = McpAgentUpsertRequest {
            agent_id: Some(agent_id.clone()),
            enabled: Some(agent.enabled),
            grants: grants_to_inputs(&next_grants),
            allow_production: agent.allow_production,
            allow_connection_management: agent.allow_connection_management,
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().update_mcp_agent(db_id, req).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        this.status_msg = Some((
                            true,
                            format_bulk_granted_readonly(&agent_id, added, skipped_prod, cur_locale),
                        ));
                        this.reload_all(window, cx);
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

    fn bulk_revoke_all_grants_confirmed(
        &mut self,
        agent_id: String,
        granted_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if granted_count == 0 {
            return;
        }
        let Some(agent) = self.find_agent_by_id(&agent_id) else {
            return;
        };
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: McpMsg::ConfirmBulkRevokeTitle.get(locale).into(),
                    description: format_confirm_bulk_revoke_desc(&agent_id, granted_count, locale),
                    confirm_label: McpMsg::BtnConfirmRevoke.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let req = McpAgentUpsertRequest {
                agent_id: Some(agent.agent_id.clone()),
                enabled: Some(agent.enabled),
                grants: Vec::new(),
                allow_production: agent.allow_production,
                allow_connection_management: agent.allow_connection_management,
            };
            let res = client.admin().update_mcp_agent(agent.id, req).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(_) => {
                        this.status_msg = Some((
                            true,
                            format_bulk_revoked_all(&agent_id, granted_count, cur_locale),
                        ));
                        this.reload_all(window, cx);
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

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let raw = RawMcpSettingsFields {
            default_query_rows: self.f_default_rows.read(cx).value().to_string(),
            max_query_rows: self.f_max_rows.read(cx).value().to_string(),
            max_result_cells: self.f_max_cells.read(cx).value().to_string(),
            max_result_text_chars: self.f_max_text_chars.read(cx).value().to_string(),
            max_cell_text_chars: self.f_max_cell_chars.read(cx).value().to_string(),
            max_sql_chars: self.f_max_sql_chars.read(cx).value().to_string(),
            query_timeout_seconds: self.f_query_timeout.read(cx).value().to_string(),
            execute_timeout_seconds: self.f_exec_timeout.read(cx).value().to_string(),
            export_max_kilobytes: self.f_export_kb.read(cx).value().to_string(),
            script_max_concurrent_per_connection: self.f_script_conc.read(cx).value().to_string(),
            metadata_page_size: self.f_meta_page.read(cx).value().to_string(),
            max_metadata_page_size: self.f_max_meta_page.read(cx).value().to_string(),
            table_page_size: self.f_table_page.read(cx).value().to_string(),
            max_table_page_size: self.f_max_table_page.read(cx).value().to_string(),
            session_ttl_minutes: self.f_session_ttl.read(cx).value().to_string(),
        };
        let validated = match parse_and_validate_mcp_settings(&raw, &self.settings, locale) {
            Ok(s) => s,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        let enabled = validated.enabled;
        let req = McpConfigUpdateRequest {
            allowed_origins: self.origins.clone(),
            limits: mcp_settings_to_limits_map(&validated),
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = async move {
                client.admin().set_mcp_status(enabled).await?;
                client.admin().update_mcp_config(req).await
            }
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cfg) => {
                        this.apply_config_view(cfg, true, window, cx);
                        this.status_msg =
                            Some((true, McpMsg::StatusSettingsSaved.get(cur_locale).to_string()));
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_origin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self.new_origin_input.read(cx).value().trim().to_string();
        if origin.is_empty() {
            return;
        }
        let mut next_origins = self.origins.clone();
        let normalized = origin.trim_end_matches('/').to_ascii_lowercase();
        if !next_origins.iter().any(|o| o.eq_ignore_ascii_case(&normalized)) {
            next_origins.push(normalized);
        }
        let req = McpConfigUpdateRequest {
            allowed_origins: next_origins,
            limits: mcp_settings_to_limits_map(&self.settings),
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().update_mcp_config(req).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cfg) => {
                        this.new_origin_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.status_msg = Some((true, format_origin_added(&origin, cur_locale)));
                        this.apply_config_view(cfg, false, window, cx);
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

    fn create_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let agent_id = self.new_agent_id_input.read(cx).value().trim().to_string();
        if agent_id.is_empty() {
            self.status_msg = Some((false, McpMsg::ErrAgentIdRequired.get(locale).to_string()));
            cx.notify();
            return;
        }
        let req = McpAgentUpsertRequest {
            agent_id: Some(agent_id.clone()),
            enabled: Some(true),
            grants: Vec::new(),
            allow_production: self.new_agent_allow_prod,
            allow_connection_management: self.new_agent_allow_conn_mgmt,
        };
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().create_mcp_agent(req).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(created) => {
                        this.revealed_api_key =
                            Some((created.agent.agent_id.clone(), created.credential));
                        this.new_agent_id_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        this.status_msg = Some((true, format_agent_created(&agent_id, cur_locale)));
                        this.update_guide_text(window, cx);
                        this.reload_all(window, cx);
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

    fn set_agent_connection_grant(
        &mut self,
        agent: &McpAgentRecord,
        conn_id: i64,
        level: Option<McpAccessLevel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = agent
            .connections
            .iter()
            .find(|g| g.connection_id == conn_id)
            .map(|g| g.access_level);
        if current == level {
            return;
        }
        let (locale, conn_opt) = {
            let st = self.app_state.read(cx);
            (st.locale(), st.connection_by_id(conn_id).cloned())
        };
        let needs_prod_confirm = if let Some(ref conn) = conn_opt {
            match validate_mcp_grant_change(conn, agent, level, locale) {
                Ok(needs) => needs,
                Err(msg) => {
                    self.status_msg = Some((false, msg));
                    cx.notify();
                    return;
                }
            }
        } else {
            false
        };

        let existing: Vec<(i64, McpAccessLevel)> = agent
            .connections
            .iter()
            .map(|g| (g.connection_id, g.access_level))
            .collect();
        let grants = apply_agent_connection_grant(&existing, conn_id, level);
        let agent_id = agent.agent_id.clone();
        let db_id = agent.id;
        let req = McpAgentUpsertRequest {
            agent_id: Some(agent_id.clone()),
            enabled: Some(agent.enabled),
            grants: grants_to_inputs(&grants),
            allow_production: agent.allow_production,
            allow_connection_management: agent.allow_connection_management,
        };
        let client = self.client.clone();

        if !needs_prod_confirm {
            let weak = cx.entity().downgrade();
            cx.spawn_in(window, async move |_, cx| {
                let res = client.admin().update_mcp_agent(db_id, req).await;
                update_weak(&weak, cx, |this, window, cx| match res {
                    Ok(_) => this.reload_all(window, cx),
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }

        // Production write/DDL grant requires exact production name confirmation (`UI-17`).
        let level_label = match level {
            Some(McpAccessLevel::DataWrite) => McpMsg::GrantDataWrite.get(locale),
            Some(McpAccessLevel::Full) => McpMsg::GrantFull.get(locale),
            _ => McpMsg::GrantReadOnly.get(locale),
        };
        let action_label = format_prod_grant_confirm_action(&agent_id, level_label, locale);
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(_) =
                ensure_production_confirmation(app_state, conn_opt, action_label, None, cx).await
            else {
                return;
            };
            let res = client.admin().update_mcp_agent(db_id, req).await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => this.reload_all(window, cx),
                Err(err) => {
                    this.status_msg = Some((false, err.message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn live_mcp_endpoint_url(&self, cx: &gpui_kit::App) -> String {
        self.app_state
            .read(cx)
            .trailing_status
            .as_deref()
            .map(|t| {
                format!(
                    "{}/mcp",
                    t.trim_start_matches("MCP/CLI: ").trim_end_matches('/')
                )
            })
            .unwrap_or_else(|| "http://127.0.0.1:15173/mcp".to_string())
    }

    fn refresh_detected_clients(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        self.refresh_detected_clients_for(locale, window, cx);
    }

    fn refresh_detected_clients_for(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.auto_detect_clients || !self.app_state.read(cx).capabilities().local_mcp_client_config
        {
            return;
        }
        let endpoint = self.live_mcp_endpoint_url(cx);
        self.detect_generation = self.detect_generation.wrapping_add(1);
        let detect_gen = self.detect_generation;
        self.detecting_clients = true;
        cx.notify();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let clients = cx
                .background_executor()
                .spawn(async move { detect_installed_clients_for(&endpoint, locale) })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.detect_generation != detect_gen {
                    return;
                }
                this.detecting_clients = false;
                if !this.guide_kind_user_selected
                    && let Some(first_installed) =
                        clients.iter().find(|c| c.installed).map(|c| c.kind)
                {
                    this.guide_kind = first_installed;
                    this.guide_kind_select.update(cx, |s, cx| {
                        s.set_selected_value(&first_installed, window, cx);
                    });
                    this.update_guide_text(window, cx);
                }
                this.detected_clients = clients;
                cx.notify();
            });
        })
        .detach();
    }

    fn update_guide_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_agent_id = self.effective_binding_agent_id(self.guide_kind);
        let key = reusable_revealed_key_for_agent(self.revealed_api_key.as_ref(), &target_agent_id)
            .map(|(_, k)| k)
            .unwrap_or("");
        let endpoint = self.live_mcp_endpoint_url(cx);
        let txt = build_mcp_client_guide_json(self.guide_kind, &endpoint, key);
        let lang = self.guide_kind.editor_language();
        self.guide_editor.update(cx, |e, cx| {
            e.set_highlighter(lang, cx);
            e.set_value(txt, window, cx);
        });
    }

    fn write_client_config_with_key(
        &mut self,
        params: ClientConfigWriteParams,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ClientConfigWriteParams {
            kind,
            config_path,
            agent_id,
            api_key,
            auto_created,
        } = params;
        if self.client_io_busy {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let endpoint = self.live_mcp_endpoint_url(cx);
        self.client_io_busy = true;
        cx.notify();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let io_res = cx
                .background_executor()
                .spawn(async move {
                    install_mcp_client_config_for(kind, &config_path, &endpoint, &api_key, locale)
                })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.client_io_busy = false;
                match io_res {
                    Ok(report) => {
                        let bak_str = report.backup_path.as_ref().map(|p| p.display().to_string());
                        let cfg_str = report.config_path.display().to_string();
                        this.guide_kind = kind;
                        this.guide_kind_user_selected = true;
                        this.guide_kind_select
                            .update(cx, |s, cx| s.set_selected_value(&kind, window, cx));
                        this.update_guide_text(window, cx);
                        this.refresh_detected_clients_for(cur_locale, window, cx);
                        this.status_msg = Some((
                            true,
                            format_client_config_installed(
                                kind.label_for(cur_locale),
                                &cfg_str,
                                &agent_id,
                                auto_created,
                                bak_str.as_deref(),
                                cur_locale,
                            ),
                        ));
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn one_click_configure_client(
        &mut self,
        kind: McpClientGuideKind,
        config_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.client_io_busy || !self.app_state.read(cx).capabilities().local_mcp_client_config {
            return;
        }
        let binding = self.effective_binding_for_client(kind);
        match resolve_one_click_agent_action(
            kind,
            &binding,
            &self.agents,
            self.revealed_api_key.as_ref(),
        ) {
            OneClickAgentResolution::AgentDisabled { .. } => {
                let locale = self.app_state.read(cx).locale();
                self.status_msg = Some((
                    false,
                    McpMsg::ErrAgentDisabledCannotConfigure
                        .get(locale)
                        .to_string(),
                ));
                cx.notify();
            }
            OneClickAgentResolution::ReuseRevealedKey { agent_id, api_key } => {
                self.write_client_config_with_key(
                    ClientConfigWriteParams {
                        kind,
                        config_path,
                        agent_id,
                        api_key,
                        auto_created: false,
                    },
                    window,
                    cx,
                );
            }
            OneClickAgentResolution::AutoCreateDedicated { agent_id } => {
                let client = self.client.clone();
                let req = McpAgentUpsertRequest {
                    agent_id: Some(agent_id),
                    enabled: Some(true),
                    grants: Vec::new(),
                    allow_production: false,
                    allow_connection_management: false,
                };
                let weak = cx.entity().downgrade();
                cx.spawn_in(window, async move |_, cx| {
                    let res = client.admin().create_mcp_agent(req).await;
                    update_weak(&weak, cx, |this, window, cx| match res {
                        Ok(created) => {
                            let aid = created.agent.agent_id.clone();
                            let key = created.credential.clone();
                            this.revealed_api_key = Some((aid.clone(), key.clone()));
                            this.reload_all(window, cx);
                            this.write_client_config_with_key(
                                ClientConfigWriteParams {
                                    kind,
                                    config_path,
                                    agent_id: aid,
                                    api_key: key,
                                    auto_created: true,
                                },
                                window,
                                cx,
                            );
                        }
                        Err(err) => {
                            this.status_msg = Some((false, err.message));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            OneClickAgentResolution::ConfirmRotateExisting {
                agent_id,
                is_custom_agent,
                allow_production,
                allow_connection_management,
                granted_connections,
            } => {
                let Some(db_id) = self.find_agent_by_id(&agent_id).map(|a| a.id) else {
                    return;
                };
                let app_state = self.app_state.clone();
                let locale = self.app_state.read(cx).locale();
                let client = self.client.clone();
                let weak = cx.entity().downgrade();
                let aid_confirm = agent_id;
                let description = if is_custom_agent {
                    format_rotate_and_install_custom_desc(
                        &aid_confirm,
                        allow_production,
                        allow_connection_management,
                        granted_connections,
                        locale,
                    )
                } else {
                    format_rotate_and_install_desc(&aid_confirm, locale)
                };
                let danger = is_custom_agent && (allow_production || allow_connection_management);
                cx.spawn_in(window, async move |_, cx| {
                    let prompt = ConfirmationPrompt::NoticeConfirm {
                        title: format_rotate_and_install_title(
                            &aid_confirm,
                            kind.label_for(locale),
                            locale,
                        ),
                        description,
                        confirm_label: McpMsg::ConfirmRotateAndConfigure.get(locale).into(),
                        danger,
                    };
                    let confirmed = request_confirmation(app_state, prompt, cx).await;
                    if confirmed.is_none() {
                        return;
                    }
                    let res = client.admin().rotate_mcp_agent_key(db_id).await;
                    update_weak(&weak, cx, |this, window, cx| match res {
                        Ok(rotated) => {
                            let new_key = rotated.credential;
                            this.revealed_api_key = Some((aid_confirm.clone(), new_key.clone()));
                            this.write_client_config_with_key(
                                ClientConfigWriteParams {
                                    kind,
                                    config_path,
                                    agent_id: aid_confirm.clone(),
                                    api_key: new_key,
                                    auto_created: false,
                                },
                                window,
                                cx,
                            );
                        }
                        Err(err) => {
                            this.status_msg = Some((false, err.message));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn one_click_uninstall_client(
        &mut self,
        kind: McpClientGuideKind,
        config_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.client_io_busy || !self.app_state.read(cx).capabilities().local_mcp_client_config {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        let path_display = config_path.display().to_string();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: McpMsg::ConfirmUninstallClientTitle.get(locale).into(),
                    description: format_confirm_uninstall_client_desc(
                        kind.label_for(locale),
                        &path_display,
                        locale,
                    ),
                    confirm_label: McpMsg::BtnConfirmDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            update_weak(&weak, cx, |this, _, cx| {
                this.client_io_busy = true;
                cx.notify();
            });
            let path_for_io = config_path.clone();
            let io_res = cx
                .background_executor()
                .spawn(async move { uninstall_mcp_client_config_for(kind, &path_for_io, locale) })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                this.client_io_busy = false;
                match io_res {
                    Ok(bak) => {
                        let bak_str = bak.as_ref().map(|p| p.display().to_string());
                        let cfg_str = config_path.display().to_string();
                        this.refresh_detected_clients_for(cur_locale, window, cx);
                        this.status_msg = Some((
                            true,
                            format_client_config_uninstalled(
                                &cfg_str,
                                bak_str.as_deref(),
                                cur_locale,
                            ),
                        ));
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_origin_confirmed(
        &mut self,
        origin: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let next_origins: Vec<String> = self
            .origins
            .iter()
            .filter(|o| !o.eq_ignore_ascii_case(&origin))
            .cloned()
            .collect();
        let limits = mcp_settings_to_limits_map(&self.settings);
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: McpMsg::ConfirmRemoveOriginTitle.get(locale).into(),
                    description: format_confirm_remove_origin_desc(&origin, locale),
                    confirm_label: McpMsg::BtnConfirmDelete.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client
                .admin()
                .update_mcp_config(McpConfigUpdateRequest {
                    allowed_origins: next_origins,
                    limits,
                })
                .await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cfg) => {
                        this.status_msg = Some((true, format_origin_removed(&origin, cur_locale)));
                        this.apply_config_view(cfg, false, window, cx);
                    }
                    Err(e) => {
                        this.status_msg = Some((false, e.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn rotate_agent_key_confirmed(
        &mut self,
        agent_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db_id) = self.find_agent_by_id(&agent_id).map(|a| a.id) else {
            return;
        };
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title: McpMsg::ConfirmRotateKeyTitle.get(locale).into(),
                    description: format_confirm_rotate_key_desc(&agent_id, locale),
                    confirm_label: McpMsg::ConfirmRotateKeyBtn.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.admin().rotate_mcp_agent_key(db_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(rotated) => {
                        this.revealed_api_key = Some((agent_id.clone(), rotated.credential));
                        this.status_msg =
                            Some((true, format_agent_key_rotated(&agent_id, cur_locale)));
                        this.update_guide_text(window, cx);
                        cx.notify();
                    }
                    Err(e) => {
                        this.status_msg = Some((false, e.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn update_agent_flags_with_guard(
        &mut self,
        update: AgentFlagsUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AgentFlagsUpdate {
            agent_id,
            next_enabled,
            next_allow_prod,
            next_allow_conn_mgmt,
            enabling_prod,
            enabling_conn_mgmt,
        } = update;
        let Some(agent) = self.find_agent_by_id(&agent_id) else {
            return;
        };
        let req = McpAgentUpsertRequest {
            agent_id: Some(agent.agent_id.clone()),
            enabled: Some(next_enabled),
            grants: agent
                .connections
                .iter()
                .map(|g| McpAgentGrantInput {
                    connection_id: g.connection_id,
                    access_level: g.access_level,
                })
                .collect(),
            allow_production: next_allow_prod,
            allow_connection_management: next_allow_conn_mgmt,
        };
        let db_id = agent.id;
        let client = self.client.clone();

        if !enabling_prod && !enabling_conn_mgmt {
            let weak = cx.entity().downgrade();
            cx.spawn_in(window, async move |_, cx| {
                let res = client.admin().update_mcp_agent(db_id, req).await;
                update_weak(&weak, cx, |this, window, cx| match res {
                    Ok(_) => this.reload_all(window, cx),
                    Err(e) => {
                        this.status_msg = Some((false, e.message));
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let (title, description) = if enabling_prod {
            (
                McpMsg::ConfirmEnableProdTitle.get(locale).to_string(),
                format_confirm_enable_prod_desc(&agent_id, locale),
            )
        } else {
            (
                McpMsg::ConfirmEnableConnMgmtTitle.get(locale).to_string(),
                format_confirm_enable_conn_mgmt_desc(&agent_id, locale),
            )
        };
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::NoticeConfirm {
                    title,
                    description,
                    confirm_label: McpMsg::BtnConfirmAction.get(locale).into(),
                    danger: true,
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.admin().update_mcp_agent(db_id, req).await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => this.reload_all(window, cx),
                Err(e) => {
                    this.status_msg = Some((false, e.message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn delete_agent_confirmed(
        &mut self,
        agent_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db_id) = self.find_agent_by_id(&agent_id).map(|a| a.id) else {
            return;
        };
        let locale = self.app_state.read(cx).locale();
        let app_state = self.app_state.clone();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state,
                ConfirmationPrompt::DangerAction {
                    title: McpMsg::ConfirmDeleteAgentTitle.get(locale).into(),
                    description: format_confirm_delete_agent_desc(&agent_id, locale),
                    confirm_text: agent_id.clone(),
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let res = client.admin().delete_mcp_agent(db_id).await;
            update_weak(&weak, cx, |this, window, cx| {
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(()) => {
                        if this
                            .revealed_api_key
                            .as_ref()
                            .is_some_and(|(aid, _)| aid.eq_ignore_ascii_case(&agent_id))
                        {
                            this.revealed_api_key = None;
                        }
                        this.status_msg = Some((true, format_agent_deleted(&agent_id, cur_locale)));
                        this.reload_all(window, cx);
                    }
                    Err(e) => {
                        this.status_msg = Some((false, e.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn render_settings_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let num_cell = |label: &'static str, input: &Entity<InputState>| {
            labeled_field(label, Input::new(input).into_any_element(), None, tokens)
        };
        let enabled = self.settings.enabled;
        let endpoint_url = self.live_mcp_endpoint_url(cx);
        let endpoint_copy = endpoint_url.clone();
        let mono_font = cx.theme().mono_font_family.clone();

        let endpoint_slot = div()
            .h(px(CONTROL_SM))
            .pl(px(SPACE_SM))
            .pr(px(SPACE_2XS))
            .rounded(ThemeTokens::radius_sm())
            .bg(control_well_bg(tokens))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .font_family(mono_font)
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(if enabled {
                        tokens.code_keyword
                    } else {
                        tokens.text_muted
                    }))
                    .child(endpoint_url),
            )
            .child(
                zql_icon_button("mcp-copy-endpoint", IconName::Copy)
                    .tooltip(McpMsg::CopyEndpointTooltip.get(locale))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(endpoint_copy.clone()));
                    }),
            );

        div()
            .id("mcp-set-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(tokens)
                            .gap(px(SPACE_SM))
                            .child(
                                panel_toolbar()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .min_w_0()
                                            .flex_wrap()
                                            .child(status_beacon(
                                                if enabled {
                                                    tokens.success
                                                } else {
                                                    tokens.text_disabled
                                                },
                                                12.0,
                                                tokens,
                                            ))
                                            .child(
                                                Switch::new("mcp-enabled-toggle")
                                                    .checked(enabled)
                                                    .label(
                                                        McpMsg::EnableEmbeddedServerLabel
                                                            .get(locale),
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            this.settings.enabled = *checked;
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                            .child(if enabled {
                                                tinted_badge(
                                                    McpMsg::StatusLoopbackRunning.get(locale),
                                                    tokens.success,
                                                    tokens,
                                                )
                                            } else {
                                                neutral_badge(
                                                    McpMsg::StatusDisabled.get(locale),
                                                    tokens,
                                                )
                                            })
                                            .child(endpoint_slot),
                                    )
                                    .child(
                                        Button::new("mcp-save-settings")
                                            .primary()
                                            .small()
                                            .icon(IconName::Save)
                                            .label(McpMsg::SaveConfigButton.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_settings(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .pt(px(SPACE_XS))
                                    .border_t_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::ToolTierLabel.get(locale)),
                                    )
                                    .child(tinted_badge(
                                        McpMsg::ToolTierReadOnly.get(locale),
                                        tokens.success,
                                        tokens,
                                    ))
                                    .child(tinted_badge(
                                        McpMsg::ToolTierDml.get(locale),
                                        tokens.warning,
                                        tokens,
                                    ))
                                    .child(tinted_badge(
                                        McpMsg::ToolTierDdl.get(locale),
                                        tokens.danger,
                                        tokens,
                                    )),
                            ),
                    )
                    .child(section_group(
                        McpMsg::SectionQueryLimitsTitle.get(locale),
                        Some(McpMsg::SectionQueryLimitsSubtitle.get(locale).into()),
                        None,
                        settings_card(tokens)
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldDefaultQueryRows.get(locale),
                                        &self.f_default_rows,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldMaxQueryRows.get(locale),
                                        &self.f_max_rows,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldMaxResultCells.get(locale),
                                        &self.f_max_cells,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldMaxResultTextChars.get(locale),
                                        &self.f_max_text_chars,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldMaxCellTextChars.get(locale),
                                        &self.f_max_cell_chars,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldMaxSqlChars.get(locale),
                                        &self.f_max_sql_chars,
                                    )),
                            ),
                        tokens,
                    ))
                    .child(section_group(
                        McpMsg::SectionQuotasTitle.get(locale),
                        Some(McpMsg::SectionQuotasSubtitle.get(locale).into()),
                        None,
                        settings_card(tokens)
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldQueryTimeout.get(locale),
                                        &self.f_query_timeout,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldExecTimeout.get(locale),
                                        &self.f_exec_timeout,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldExportMaxKb.get(locale),
                                        &self.f_export_kb,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldScriptMaxConc.get(locale),
                                        &self.f_script_conc,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldMetaPageSize.get(locale),
                                        &self.f_meta_page,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldMaxMetaPageSize.get(locale),
                                        &self.f_max_meta_page,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldTablePageSize.get(locale),
                                        &self.f_table_page,
                                    ))
                                    .child(num_cell(
                                        McpMsg::FieldMaxTablePageSize.get(locale),
                                        &self.f_max_table_page,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(num_cell(
                                        McpMsg::FieldSessionTtl.get(locale),
                                        &self.f_session_ttl,
                                    ))
                                    .child(form_cell()),
                            ),
                        tokens,
                    ))
                    .child(section_group(
                        format_origins_title(self.origins.len(), locale),
                        Some(McpMsg::SectionOriginsSubtitle.get(locale).into()),
                        None,
                        settings_card(tokens)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.new_origin_input)),
                                    )
                                    .child(
                                        Button::new("mcp-add-origin")
                                            .secondary()
                                            .icon(IconName::Plus)
                                            .label(McpMsg::AddOriginButton.get(locale))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_origin(window, cx);
                                            })),
                                    ),
                            )
                            .when(!self.origins.is_empty(), |d| {
                                d.child(div().flex().flex_col().children(
                                    self.origins.iter().enumerate().map(|(i, origin)| {
                                        let orig_del = origin.clone();
                                        flat_row(tokens)
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(origin.clone()),
                                            )
                                            .child(
                                                Button::new(("mcp-del-orig", i))
                                                    .ghost()
                                                    .small()
                                                    .icon(IconName::Trash)
                                                    .label(McpMsg::RemoveButton.get(locale))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.remove_origin_confirmed(
                                                                orig_del.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                    }),
                                ))
                            }),
                        tokens,
                    )),
            )
    }

    fn render_agents_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connections = self.app_state.read(cx).connections.clone();
        let agents = self.agents.clone();
        let revealed = self.revealed_api_key.clone();
        let mono_font = cx.theme().mono_font_family.clone();
        let entity = cx.entity().clone();

        div()
            .id("mcp-agents-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(section_group(
                        McpMsg::IssueNewAgentTitle.get(locale),
                        None,
                        Some(
                            Button::new("mcp-create-agent")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label(McpMsg::CreateAgentButton.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_agent(window, cx);
                                }))
                                .into_any_element(),
                        ),
                        settings_card(tokens).child(
                            form_row()
                                .child(labeled_field(
                                    McpMsg::FieldNewAgentId.get(locale),
                                    Input::new(&self.new_agent_id_input).into_any_element(),
                                    None,
                                    tokens,
                                ))
                                .child(labeled_field(
                                    McpMsg::FieldGlobalPrivileges.get(locale),
                                    div()
                                        .min_h(px(CONTROL_MD))
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(SPACE_LG))
                                        .child(
                                            Checkbox::new("mcp-new-prod")
                                                .checked(self.new_agent_allow_prod)
                                                .label(
                                                    McpMsg::CheckboxAllowProduction.get(locale),
                                                )
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.new_agent_allow_prod = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .child(
                                            Checkbox::new("mcp-new-cmgmt")
                                                .checked(self.new_agent_allow_conn_mgmt)
                                                .label(
                                                    McpMsg::CheckboxAllowConnMgmt.get(locale),
                                                )
                                                .on_change(cx.listener(
                                                    |this, checked: &bool, _, cx| {
                                                        this.new_agent_allow_conn_mgmt = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .into_any_element(),
                                    None,
                                    tokens,
                                )),
                        ),
                        tokens,
                    ))
                    // One-time API Key reveal banner (security-critical highlight)
                    .when_some(revealed, |d, (aid, key)| {
                        let key_copy = key.clone();
                        let aid_grant = aid.clone();
                        let mono = mono_font.clone();
                        d.child(
                            callout_box(tokens.warning).child(
                                div()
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
                                            .gap(px(SPACE_2XS))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child(format_onetime_key_banner(&aid, locale)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(mono)
                                                    .text_size(px(FONT_MONO))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(key),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .flex_shrink_0()
                                            .child(
                                                Button::new("mcp-revealed-open-grants")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::SlidersHorizontal)
                                                    .label(
                                                        McpMsg::ConfigureGrantsButton.get(locale),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.open_grants_drawer(
                                                                aid_grant.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("mcp-copy-key")
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::Copy)
                                                    .label(McpMsg::CopyKeyButton.get(locale))
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                key_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                            )
                                            .child(
                                                Button::new("mcp-dismiss-key")
                                                    .ghost()
                                                    .small()
                                                    .label(McpMsg::DismissButton.get(locale))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.revealed_api_key = None;
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            ),
                        )
                    })
                    // Grouped Agent & Connection Grant section (external caption + borderless card)
                    .child(section_group(
                        format_agents_list_title(agents.len(), locale),
                        Some(McpMsg::AgentsListSubtitle.get(locale).into()),
                        None,
                        section_card(tokens).child(if agents.is_empty() {
                                PanelEmpty::render(
                                    IconName::Key,
                                    McpMsg::EmptyAgentsTitle.get(locale),
                                    Some(McpMsg::EmptyAgentsSubtitle.get(locale).into()),
                                    tokens,
                                )
                                .into_any_element()
                            } else {
                                let total_conns = connections.len();
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(agents.into_iter().map(|ag| {
                                        let ag_id_row = ag.id as usize;
                                        let aid_drawer = ag.agent_id.clone();
                                        let aid_rot = ag.agent_id.clone();
                                        let aid_menu = ag.agent_id.clone();
                                        let en = ag.enabled;
                                        let allow_p = ag.allow_production;
                                        let allow_c = ag.allow_connection_management;
                                        let ent_menu = entity.clone();

                                        let prefix_len: usize = ag
                                            .agent_id
                                            .chars()
                                            .take(4)
                                            .map(char::len_utf8)
                                            .sum();
                                        let key_mask = format!(
                                            "zql_mcp_{}••••",
                                            &ag.agent_id[..prefix_len]
                                        );

                                        let granted_rows = sorted_agent_grants(&ag, &connections);
                                        let granted_count = granted_rows.len();
                                        const MAX_SUMMARY_PILLS: usize = 4;
                                        let extra_count =
                                            granted_count.saturating_sub(MAX_SUMMARY_PILLS);

                                        let mut summary_strip = div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .flex_wrap();

                                        if total_conns == 0 {
                                            summary_strip = summary_strip.child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_muted,
                                                    ))
                                                    .child(
                                                        McpMsg::NoConnectionsConfiguredTitle
                                                            .get(locale),
                                                    ),
                                            );
                                        } else if granted_count == 0 {
                                            summary_strip = summary_strip
                                                .child(neutral_badge(
                                                    format_granted_ratio(0, total_conns, locale),
                                                    tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_muted,
                                                        ))
                                                        .child(
                                                            McpMsg::NoConnectionsGranted
                                                                .get(locale),
                                                        ),
                                                );
                                        } else {
                                            let has_high_risk = granted_rows.iter().any(|(_, l)| {
                                                matches!(
                                                    l,
                                                    McpAccessLevel::DataWrite
                                                        | McpAccessLevel::Full
                                                )
                                            });
                                            let ratio_accent = if has_high_risk {
                                                tokens.warning
                                            } else {
                                                tokens.primary
                                            };
                                            summary_strip = summary_strip.child(tinted_badge(
                                                format_granted_ratio(
                                                    granted_count,
                                                    total_conns,
                                                    locale,
                                                ),
                                                ratio_accent,
                                                tokens,
                                            ));
                                            for (conn, lvl) in
                                                granted_rows.iter().take(MAX_SUMMARY_PILLS)
                                            {
                                                let lvl_label = match lvl {
                                                    McpAccessLevel::ReadOnly => {
                                                        McpMsg::GrantReadOnly.get(locale)
                                                    }
                                                    McpAccessLevel::DataWrite => {
                                                        McpMsg::GrantDataWrite.get(locale)
                                                    }
                                                    McpAccessLevel::Full => {
                                                        McpMsg::GrantFull.get(locale)
                                                    }
                                                };
                                                let blocked_prod =
                                                    conn.environment == Environment::Prod
                                                        && !allow_p;
                                                let pill_accent = if blocked_prod {
                                                    tokens.warning
                                                } else {
                                                    match lvl {
                                                        McpAccessLevel::ReadOnly => tokens.primary,
                                                        McpAccessLevel::DataWrite => tokens.warning,
                                                        McpAccessLevel::Full => tokens.danger,
                                                    }
                                                };
                                                let short_name =
                                                    truncate_display_name(&conn.name, 22);
                                                let pill_text = if blocked_prod {
                                                    format!(
                                                        "{} · {} ({})",
                                                        short_name,
                                                        lvl_label,
                                                        McpMsg::GrantDrawerProdBlockedBadge
                                                            .get(locale)
                                                    )
                                                } else if conn.environment == Environment::Prod {
                                                    format!("PROD · {} · {}", short_name, lvl_label)
                                                } else {
                                                    format!("{} · {}", short_name, lvl_label)
                                                };
                                                summary_strip = summary_strip.child(
                                                    tinted_badge(pill_text, pill_accent, tokens),
                                                );
                                            }
                                            if extra_count > 0 {
                                                summary_strip = summary_strip.child(neutral_badge(
                                                    format_more_grants_badge(extra_count, locale),
                                                    tokens,
                                                ));
                                            }
                                        }

                                        list_row(("mcp-ag-row", ag_id_row), false, tokens)
                                            .items_start()
                                            .when(!en, |r| r.opacity(0.62))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_SM))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .flex_wrap()
                                                            .child(
                                                                Icon::new(IconName::Key)
                                                                    .size(px(ICON_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        if en {
                                                                            tokens.primary
                                                                        } else {
                                                                            tokens.text_muted
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(ag.agent_id.clone()),
                                                            )
                                                            .child(mono_code_badge(key_mask, tokens))
                                                            .child(if en {
                                                                tinted_badge(
                                                                    McpMsg::StatusEnabled
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    tokens,
                                                                )
                                                            } else {
                                                                neutral_badge(
                                                                    McpMsg::StatusDisabled
                                                                        .get(locale),
                                                                    tokens,
                                                                )
                                                            })
                                                            .when(allow_p, |d| {
                                                                d.child(tinted_badge(
                                                                    McpMsg::BadgeAllowProduction
                                                                        .get(locale),
                                                                    tokens.danger,
                                                                    tokens,
                                                                ))
                                                            })
                                                            .when(allow_c, |d| {
                                                                d.child(tinted_badge(
                                                                    McpMsg::BadgeAllowConnMgmt
                                                                        .get(locale),
                                                                    tokens.warning,
                                                                    tokens,
                                                                ))
                                                            }),
                                                    )
                                                    .child(summary_strip),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("mcp-ag-grants", ag_id_row))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::SlidersHorizontal)
                                                            .label(
                                                                McpMsg::ConfigureGrantsButton
                                                                    .get(locale),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.open_grants_drawer(
                                                                        aid_drawer.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("mcp-ag-rot", ag_id_row))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::RefreshCw)
                                                            .label(
                                                                McpMsg::RotateKeyButton.get(locale),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.rotate_agent_key_confirmed(
                                                                        aid_rot.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("mcp-ag-more", ag_id_row),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip(
                                                            McpMsg::MoreActionsTooltip.get(locale),
                                                        )
                                                            .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let e3 = ent_menu.clone();
                                                                    let e4 = ent_menu.clone();
                                                                    let a1 = aid_menu.clone();
                                                                    let a2 = aid_menu.clone();
                                                                    let a3 = aid_menu.clone();
                                                                    let a4 = aid_menu.clone();
                                                                    menu.min_w(px(256.0))
                                                                        .item(
                                                                            PopupMenuItem::new(if en {
                                                                                McpMsg::MenuDisableAgent
                                                                                    .get(locale)
                                                                            } else {
                                                                                McpMsg::MenuEnableAgent
                                                                                    .get(locale)
                                                                            })
                                                                            .on_click(move |_, window, cx| {
                                                                                let aid = a1.clone();
                                                                                e1.update(cx, |this, cx| {
                                                                                    this.update_agent_flags_with_guard(
                                                                                        AgentFlagsUpdate {
                                                                                            agent_id: aid,
                                                                                            next_enabled: !en,
                                                                                            next_allow_prod: allow_p,
                                                                                            next_allow_conn_mgmt: allow_c,
                                                                                            enabling_prod: false,
                                                                                            enabling_conn_mgmt: false,
                                                                                        },
                                                                                        window,
                                                                                        cx,
                                                                                    );
                                                                                });
                                                                            }),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if allow_p {
                                                                                    McpMsg::MenuDisableProduction
                                                                                        .get(locale)
                                                                                } else {
                                                                                    McpMsg::MenuEnableProduction
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(move |_, window, cx| {
                                                                                let aid = a2.clone();
                                                                                e2.update(cx, |this, cx| {
                                                                                    this.update_agent_flags_with_guard(
                                                                                        AgentFlagsUpdate {
                                                                                            agent_id: aid,
                                                                                            next_enabled: en,
                                                                                            next_allow_prod: !allow_p,
                                                                                            next_allow_conn_mgmt: allow_c,
                                                                                            enabling_prod: !allow_p,
                                                                                            enabling_conn_mgmt: false,
                                                                                        },
                                                                                        window,
                                                                                        cx,
                                                                                    );
                                                                                });
                                                                            }),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if allow_c {
                                                                                    McpMsg::MenuDisableConnMgmt
                                                                                        .get(locale)
                                                                                } else {
                                                                                    McpMsg::MenuEnableConnMgmt
                                                                                        .get(locale)
                                                                                },
                                                                            )
                                                                            .on_click(move |_, window, cx| {
                                                                                let aid = a3.clone();
                                                                                e3.update(cx, |this, cx| {
                                                                                    this.update_agent_flags_with_guard(
                                                                                        AgentFlagsUpdate {
                                                                                            agent_id: aid,
                                                                                            next_enabled: en,
                                                                                            next_allow_prod: allow_p,
                                                                                            next_allow_conn_mgmt: !allow_c,
                                                                                            enabling_prod: false,
                                                                                            enabling_conn_mgmt: !allow_c,
                                                                                        },
                                                                                        window,
                                                                                        cx,
                                                                                    );
                                                                                });
                                                                            }),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                McpMsg::MenuDeleteAgent
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .danger()
                                                                            .on_click(move |_, window, cx| {
                                                                                let aid = a4.clone();
                                                                                e4.update(cx, |this, cx| {
                                                                                    this.delete_agent_confirmed(
                                                                                        aid, window, cx,
                                                                                    );
                                                                                });
                                                                            }),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                        tokens,
                    )),
            )
    }

    fn render_grants_drawer(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let open_id = self.grant_drawer_agent_id.as_ref()?;
        let agent = self
            .agents
            .iter()
            .find(|a| a.agent_id.eq_ignore_ascii_case(open_id))?
            .clone();

        let connections = self.app_state.read(cx).connections.clone();
        let total_conns = connections.len();
        let granted_count = agent
            .connections
            .iter()
            .filter(|g| connections.iter().any(|c| c.id == g.connection_id))
            .count();
        let has_prod_conns = connections
            .iter()
            .any(|c| c.environment == Environment::Prod);
        let search_query = self.grant_search_input.read(cx).value().to_string();
        let filtered_refs = filter_and_sort_connections_for_drawer(
            &connections,
            &agent,
            &search_query,
            self.grant_filter,
        );
        let filtered_conns: Vec<ConnectionProfile> =
            filtered_refs.into_iter().cloned().collect();
        let shown_count = filtered_conns.len();

        let entity = cx.entity().clone();
        let close_ent = entity.clone();
        let on_close: OverlayCloseCallback = Rc::new(move |_window, cx| {
            close_ent.update(cx, |this, cx| this.close_grants_drawer(cx));
        });

        let filter_opts = [
            (GrantDrawerFilter::All, "all", McpMsg::GrantFilterAll, DropdownTone::Normal),
            (
                GrantDrawerFilter::GrantedOnly,
                "granted",
                McpMsg::GrantFilterGranted,
                DropdownTone::SemanticDot(tokens.primary),
            ),
            (
                GrantDrawerFilter::UngrantedOnly,
                "ungranted",
                McpMsg::GrantFilterUngranted,
                DropdownTone::Normal,
            ),
            (
                GrantDrawerFilter::EnvProd,
                "prod",
                McpMsg::GrantFilterProd,
                DropdownTone::Danger,
            ),
            (
                GrantDrawerFilter::EnvTest,
                "test",
                McpMsg::GrantFilterTest,
                DropdownTone::SemanticDot(tokens.env_test),
            ),
            (
                GrantDrawerFilter::EnvDev,
                "dev",
                McpMsg::GrantFilterDev,
                DropdownTone::SemanticDot(tokens.success),
            ),
        ]
        .into_iter()
        .map(|(f, key, msg, tone)| {
            let ent = entity.clone();
            DropdownOption::new(
                SharedString::from(format!("mcp-grant-filter-{key}")),
                msg.get(locale),
            )
            .selected(self.grant_filter == f)
            .tone(tone)
            .on_select(move |_, cx| {
                ent.update(cx, |this, cx| {
                    this.grant_filter = f;
                    cx.notify();
                });
            })
        });

        let ag_for_bulk_ro = agent.clone();
        let visible_for_bulk_ro = filtered_conns.clone();
        let aid_for_bulk_revoke = agent.agent_id.clone();
        let ent_bulk = entity.clone();
        let bulk_menu_btn = Button::new("mcp-grant-drawer-bulk")
            .secondary()
            .small()
            .dropdown_caret(true)
            .label(McpMsg::GrantBulkActionsButton.get(locale))
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let ag_ro = ag_for_bulk_ro.clone();
                let vis_ro = visible_for_bulk_ro.clone();
                let aid_rev = aid_for_bulk_revoke.clone();
                let e_ro = ent_bulk.clone();
                let e_rev = ent_bulk.clone();
                menu.min_w(px(260.0))
                    .item(
                        PopupMenuItem::new(McpMsg::GrantBulkGrantVisibleReadOnly.get(locale))
                            .icon(IconName::ShieldCheck)
                            .disabled(vis_ro.is_empty())
                            .on_click(move |_, window, cx| {
                                let ag_c = ag_ro.clone();
                                let vis_c = vis_ro.clone();
                                e_ro.update(cx, |this, cx| {
                                    this.bulk_grant_visible_readonly(&ag_c, vis_c, window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(McpMsg::GrantBulkRevokeAll.get(locale))
                            .icon(IconName::Trash)
                            .danger()
                            .disabled(granted_count == 0)
                            .on_click(move |_, window, cx| {
                                let aid_c = aid_rev.clone();
                                e_rev.update(cx, |this, cx| {
                                    this.bulk_revoke_all_grants_confirmed(
                                        aid_c,
                                        granted_count,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
            });

        let ag_for_enable_prod = agent.clone();
        let prod_blocked_banner = (has_prod_conns && !agent.allow_production).then(|| {
            callout_box(tokens.warning).child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(McpMsg::GrantDrawerProdBlockedNotice.get(locale)),
                    )
                    .child(
                        Button::new("mcp-drawer-enable-prod")
                            .secondary()
                            .small()
                            .icon(IconName::ShieldAlert)
                            .label(McpMsg::GrantDrawerEnableProdBtn.get(locale))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.update_agent_flags_with_guard(
                                    AgentFlagsUpdate {
                                        agent_id: ag_for_enable_prod.agent_id.clone(),
                                        next_enabled: ag_for_enable_prod.enabled,
                                        next_allow_prod: true,
                                        next_allow_conn_mgmt: ag_for_enable_prod
                                            .allow_connection_management,
                                        enabling_prod: true,
                                        enabling_conn_mgmt: false,
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
        });

        let list_body = if total_conns == 0 {
            PanelEmpty::render(
                IconName::Database,
                McpMsg::NoConnectionsConfiguredTitle.get(locale),
                Some(McpMsg::NoConnectionsConfiguredSubtitle.get(locale).into()),
                tokens,
            )
            .into_any_element()
        } else if filtered_conns.is_empty() {
            PanelEmpty::render(
                IconName::Search,
                McpMsg::GrantDrawerEmptyFilterTitle.get(locale),
                Some(McpMsg::GrantDrawerEmptyFilterSubtitle.get(locale).into()),
                tokens,
            )
            .into_any_element()
        } else {
            let ag_id_row = agent.id as usize;
            let allow_prod = agent.allow_production;
            div()
                .id("mcp-grants-drawer-list")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .child(div().flex().flex_col().children(filtered_conns.into_iter().map(
                    |conn| {
                        let cid = conn.id;
                        let is_ro = conn.readonly;
                        let is_prod = conn.environment == Environment::Prod;
                        let prod_write_blocked = is_prod && !allow_prod;
                        let lvl = agent
                            .connections
                            .iter()
                            .find(|g| g.connection_id == cid)
                            .map(|g| g.access_level);
                        let meta_line = summarize_connection_endpoint(&conn);
                        let ent_grant = entity.clone();

                        let grant_opts = [
                            (
                                "none",
                                None,
                                McpMsg::GrantNone,
                                DropdownTone::Normal,
                                false,
                                None,
                            ),
                            (
                                "ro",
                                Some(McpAccessLevel::ReadOnly),
                                McpMsg::GrantReadOnly,
                                DropdownTone::SemanticDot(tokens.primary),
                                false,
                                None,
                            ),
                            (
                                "rw",
                                Some(McpAccessLevel::DataWrite),
                                McpMsg::GrantDataWrite,
                                DropdownTone::SemanticDot(tokens.warning),
                                is_ro || prod_write_blocked,
                                if is_ro {
                                    Some(McpMsg::GrantReadonlyDisabledSub)
                                } else if prod_write_blocked {
                                    Some(McpMsg::GrantProdRequiresAllowSub)
                                } else {
                                    None
                                },
                            ),
                            (
                                "full",
                                Some(McpAccessLevel::Full),
                                McpMsg::GrantFull,
                                DropdownTone::Danger,
                                is_ro || prod_write_blocked,
                                if is_ro {
                                    Some(McpMsg::GrantReadonlyDisabledSub)
                                } else if prod_write_blocked {
                                    Some(McpMsg::GrantProdRequiresAllowSub)
                                } else {
                                    None
                                },
                            ),
                        ]
                        .into_iter()
                        .map(|(key, target_lvl, msg, tone, disabled, sub_msg)| {
                            let ag_c = agent.clone();
                            let ent = ent_grant.clone();
                            let mut opt = DropdownOption::new(
                                SharedString::from(format!(
                                    "mcp-drawer-gr-{ag_id_row}-{cid}-{key}"
                                )),
                                msg.get(locale),
                            )
                            .selected(lvl == target_lvl)
                            .tone(tone)
                            .disabled(disabled)
                            .on_select(move |window, cx| {
                                let ag_ref = ag_c.clone();
                                ent.update(cx, |this, cx| {
                                    this.set_agent_connection_grant(
                                        &ag_ref,
                                        cid,
                                        target_lvl,
                                        window,
                                        cx,
                                    );
                                });
                            });
                            if let Some(sub) = sub_msg {
                                opt = opt.subtitle(sub.get(locale));
                            }
                            opt
                        });

                        flat_row(tokens)
                            .py(px(SPACE_SM))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(connection_avatar(
                                        Some(conn.db_type),
                                        Some(conn.environment),
                                        28.0,
                                        tokens,
                                    ))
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
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_wrap()
                                                    .child(
                                                        div()
                                                            .max_w(px(230.0))
                                                            .overflow_hidden()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(conn.name.clone()),
                                                    )
                                                    .child(connection_env_badge(
                                                        conn.environment,
                                                        &conn.tags,
                                                        tokens,
                                                    ))
                                                    .when(is_ro, |d| {
                                                        d.child(readonly_badge_for(locale, tokens))
                                                    })
                                                    .when(prod_write_blocked, |d| {
                                                        d.child(tinted_badge(
                                                            McpMsg::GrantDrawerProdBlockedBadge
                                                                .get(locale),
                                                            tokens.warning,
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
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_muted,
                                                    ))
                                                    .child(meta_line),
                                            ),
                                    ),
                            )
                            .child(
                                div().w(px(124.0)).flex_shrink_0().child(
                                    DropdownSelect::new(SharedString::from(format!(
                                        "mcp-drawer-gr-{ag_id_row}-{cid}"
                                    )))
                                    .sm()
                                    .full_width()
                                    .locale(locale)
                                    .items(grant_opts),
                                ),
                            )
                    },
                )))
                .into_any_element()
        };

        let mut drawer = DrawerShell::new(
            "mcp-agent-grants-drawer",
            IconName::ShieldCheck,
            format_grant_drawer_title(&agent.agent_id, locale),
        )
        .width(DRAWER_BROWSE_WIDTH)
        .icon_color(if agent.allow_production {
            tokens.danger
        } else {
            tokens.primary
        })
        .locale(locale)
        .focus_handle(self.grant_drawer_focus.clone())
        .on_close(on_close)
        .header_badge(tinted_badge(
            format_granted_ratio(granted_count, total_conns, locale),
            if granted_count > 0 {
                tokens.primary
            } else {
                tokens.text_muted
            },
            tokens,
        ));

        if agent.allow_production {
            drawer = drawer.header_badge(tinted_badge(
                McpMsg::BadgeAllowProduction.get(locale),
                tokens.danger,
                tokens,
            ));
        }
        if agent.allow_connection_management {
            drawer = drawer.header_badge(tinted_badge(
                McpMsg::BadgeAllowConnMgmt.get(locale),
                tokens.warning,
                tokens,
            ));
        }

        let done_ent = entity.clone();
        let footer_left = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(neutral_badge(
                format_grant_drawer_showing(shown_count, total_conns, locale),
                tokens,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(McpMsg::GrantDrawerFooterHint.get(locale)),
            )
            .into_any_element();

        let footer_right = Button::new("mcp-grants-drawer-done")
            .primary()
            .small()
            .label(McpMsg::BtnDone.get(locale))
            .on_click(move |_, _, cx| {
                done_ent.update(cx, |this, cx| this.close_grants_drawer(cx));
            })
            .into_any_element();

        Some(
            drawer
                .body(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .p(px(SPACE_XL))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_MD))
                        .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                            d.child(inline_feedback_banner(ok, msg, tokens))
                        })
                        .when_some(prod_blocked_banner, |d, b| d.child(b))
                        .child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&self.grant_search_input)
                                            .small()
                                            .cleanable(true),
                                    ),
                                )
                                .child(
                                    div().w(px(140.0)).flex_shrink_0().child(
                                        DropdownSelect::new("mcp-grant-drawer-filter")
                                            .sm()
                                            .full_width()
                                            .locale(locale)
                                            .items(filter_opts),
                                    ),
                                )
                                .child(div().flex_shrink_0().child(bulk_menu_btn)),
                        )
                        .child(list_body),
                )
                .footer(Some(footer_left), Some(footer_right))
                .render(window, tokens),
        )
    }

    fn render_guides_tab(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_txt = self.guide_editor.read(cx).value().to_string();
        let endpoint = self.live_mcp_endpoint_url(cx);
        let installed_count = self.detected_clients.iter().filter(|c| c.installed).count();
        let configured_count = self
            .detected_clients
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    McpClientConfigStatus::ConfiguredCurrent
                        | McpClientConfigStatus::ConfiguredStale(_)
                )
            })
            .count();
        let env_recommendation = build_mcp_env_var_recommendation(self.guide_kind, &endpoint);
        let env_recommendation_copy = env_recommendation.clone();
        let io_busy = self.client_io_busy;
        let auto_config_hint = format_auto_config_hint(
            self.revealed_api_key.as_ref().map(|(aid, _)| aid.as_str()),
            locale,
        );
        let mono_font = cx.theme().mono_font_family.clone();
        let all_agents = self.agents.clone();
        let revealed_ref = self.revealed_api_key.clone();
        let entity = cx.entity().clone();

        let client_picker = div().w(px(280.0)).child(
            styled_form_select(&self.guide_kind_select, tokens, false)
                .id("mcp-guide-client-select")
                .small()
                .menu_width(px(280.0)),
        );

        let detected_rows = self
            .detected_clients
            .iter()
            .enumerate()
            .map(|(ix, client)| {
                let kind = client.kind;
                let path = client.config_path.clone();
                let path_display = path.display().to_string();
                let is_configured = matches!(
                    client.status,
                    McpClientConfigStatus::ConfiguredCurrent
                        | McpClientConfigStatus::ConfiguredStale(_)
                );
                let status_pill = match &client.status {
                    McpClientConfigStatus::ConfiguredCurrent => tinted_badge(
                        McpMsg::ClientStatusConfigured.get(locale),
                        tokens.success,
                        tokens,
                    ),
                    McpClientConfigStatus::ConfiguredStale(_) => tinted_badge(
                        McpMsg::ClientStatusStale.get(locale),
                        tokens.warning,
                        tokens,
                    ),
                    McpClientConfigStatus::InvalidConfig(_) => tinted_badge(
                        McpMsg::ClientStatusInvalid.get(locale),
                        tokens.danger,
                        tokens,
                    ),
                    McpClientConfigStatus::NotConfigured if client.installed => tinted_badge(
                        McpMsg::ClientStatusInstalledUnconfigured.get(locale),
                        tokens.primary,
                        tokens,
                    ),
                    McpClientConfigStatus::NotConfigured => {
                        neutral_badge(McpMsg::ClientStatusNotDetected.get(locale), tokens)
                    }
                };
                let subtitle = match &client.status {
                    McpClientConfigStatus::InvalidConfig(err) => {
                        format!("{path_display} · {err}")
                    }
                    McpClientConfigStatus::ConfiguredStale(old_url) if !old_url.is_empty() => {
                        format_client_stale_subtitle(&path_display, old_url, locale)
                    }
                    _ => match &client.detected_via {
                        Some(via) => format!("{path_display} · {via}"),
                        None => path_display.clone(),
                    },
                };
                let primary_btn_label = if is_configured {
                    McpMsg::UpdateConfigButton.get(locale)
                } else {
                    McpMsg::OneClickConfigButton.get(locale)
                };
                let path_install = path.clone();
                let path_uninstall = path;

                // Per-client target Agent binding selector (default: isolated dedicated Agent,
                // optional: any existing custom Agent).
                let current_binding = self.effective_binding_for_client(kind);
                let default_aid = kind.default_agent_id();
                let dedicated_record = all_agents
                    .iter()
                    .find(|a| a.agent_id.eq_ignore_ascii_case(default_aid));

                let mut binding_options: Vec<DropdownOption> = Vec::new();
                {
                    let ent_sel = entity.clone();
                    let dedicated_live =
                        reusable_revealed_key_for_client(revealed_ref.as_ref(), kind).is_some();
                    let (ded_tone, ded_sub, ded_disabled) = match dedicated_record {
                        None => (
                            DropdownTone::Normal,
                            McpMsg::ClientBindingWillAutoCreate.get(locale).to_string(),
                            false,
                        ),
                        Some(rec) if !rec.enabled => (
                            DropdownTone::Normal,
                            McpMsg::ClientBindingDisabledSub.get(locale).to_string(),
                            true,
                        ),
                        Some(rec) => {
                            let tone = if rec.allow_production {
                                DropdownTone::Danger
                            } else if rec.allow_connection_management {
                                DropdownTone::SemanticDot(tokens.warning)
                            } else {
                                DropdownTone::SemanticDot(tokens.primary)
                            };
                            (
                                tone,
                                format_client_binding_grants_sub(
                                    rec.connections.len(),
                                    rec.allow_production,
                                    rec.allow_connection_management,
                                    dedicated_live,
                                    locale,
                                ),
                                false,
                            )
                        }
                    };
                    binding_options.push(
                        DropdownOption::new(
                            SharedString::from(format!("mcp-bind-{ix}-default")),
                            format_client_binding_dedicated_label(default_aid, locale),
                        )
                        .icon(IconName::Key)
                        .selected(matches!(
                            current_binding,
                            ClientAgentBinding::DedicatedDefault
                        ))
                        .tone(ded_tone)
                        .disabled(ded_disabled)
                        .subtitle(ded_sub)
                        .on_select(move |window, cx| {
                            ent_sel.update(cx, |this, cx| {
                                this.set_client_agent_binding(
                                    kind,
                                    ClientAgentBinding::DedicatedDefault,
                                    window,
                                    cx,
                                );
                            });
                        }),
                    );
                }

                for ag in &all_agents {
                    if ag.agent_id.eq_ignore_ascii_case(default_aid) {
                        continue;
                    }
                    let aid_opt = ag.agent_id.clone();
                    let ent_sel = entity.clone();
                    let is_selected = matches!(
                        &current_binding,
                        ClientAgentBinding::Existing(sel) if sel.eq_ignore_ascii_case(&aid_opt)
                    );
                    let has_live =
                        reusable_revealed_key_for_agent(revealed_ref.as_ref(), &aid_opt).is_some();
                    let tone = if !ag.enabled {
                        DropdownTone::Normal
                    } else if ag.allow_production {
                        DropdownTone::Danger
                    } else if ag.allow_connection_management {
                        DropdownTone::SemanticDot(tokens.warning)
                    } else {
                        DropdownTone::SemanticDot(tokens.primary)
                    };
                    let sub = if !ag.enabled {
                        McpMsg::ClientBindingDisabledSub.get(locale).to_string()
                    } else {
                        format_client_binding_grants_sub(
                            ag.connections.len(),
                            ag.allow_production,
                            ag.allow_connection_management,
                            has_live,
                            locale,
                        )
                    };
                    binding_options.push(
                        DropdownOption::new(
                            SharedString::from(format!("mcp-bind-{ix}-ag-{}", ag.id)),
                            aid_opt.clone(),
                        )
                        .icon(IconName::Key)
                        .selected(is_selected)
                        .tone(tone)
                        .disabled(!ag.enabled)
                        .subtitle(sub)
                        .on_select(move |window, cx| {
                            let target = aid_opt.clone();
                            ent_sel.update(cx, |this, cx| {
                                this.set_client_agent_binding(
                                    kind,
                                    ClientAgentBinding::Existing(target),
                                    window,
                                    cx,
                                );
                            });
                        }),
                    );
                }

                let selected_agent_id = match &current_binding {
                    ClientAgentBinding::DedicatedDefault => default_aid.to_string(),
                    ClientAgentBinding::Existing(aid) => aid.clone(),
                };
                let selected_agent_exists = all_agents
                    .iter()
                    .any(|a| a.agent_id.eq_ignore_ascii_case(&selected_agent_id));
                let aid_for_grants_btn = selected_agent_id.clone();

                div()
                    .w_full()
                    .min_w_0()
                    .py(px(SPACE_SM))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_XS))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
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
                                    .gap(px(SPACE_SM))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(if client.installed {
                                                tokens.text
                                            } else {
                                                tokens.text_secondary
                                            }))
                                            .child(kind.label_for(locale)),
                                    )
                                    .child(mono_code_badge(kind.format_badge(), tokens))
                                    .child(status_pill),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .flex_shrink_0()
                                    .child(
                                        zql_icon_button(
                                            ("mcp-client-preview", ix),
                                            IconName::Code,
                                        )
                                        .tooltip(McpMsg::PreviewSnippetTooltip.get(locale))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.guide_kind = kind;
                                            this.guide_kind_user_selected = true;
                                            this.guide_kind_select.update(cx, |s, cx| {
                                                s.set_selected_value(&kind, window, cx);
                                            });
                                            this.update_guide_text(window, cx);
                                            cx.notify();
                                        })),
                                    )
                                    .when(is_configured, |d| {
                                        d.child(
                                            Button::new(("mcp-client-remove", ix))
                                                .ghost()
                                                .small()
                                                .icon(IconName::Trash)
                                                .label(McpMsg::RemoveButton.get(locale))
                                                .disabled(io_busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.one_click_uninstall_client(
                                                            kind,
                                                            path_uninstall.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    })
                                    .child(
                                        Button::new(("mcp-client-install", ix))
                                            .secondary()
                                            .small()
                                            .icon(IconName::Plug)
                                            .label(primary_btn_label)
                                            .loading(io_busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.one_click_configure_client(
                                                    kind,
                                                    path_install.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .truncate()
                                    .font_family(mono_font.clone())
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(subtitle),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .flex_shrink_0()
                                    .child(
                                        div().w(px(204.0)).child(
                                            DropdownSelect::new(SharedString::from(format!(
                                                "mcp-client-bind-{ix}"
                                            )))
                                            .sm()
                                            .full_width()
                                            .menu_min_width(280.0)
                                            .tooltip(McpMsg::ClientBindingTooltip.get(locale))
                                            .locale(locale)
                                            .items(binding_options),
                                        ),
                                    )
                                    .child(
                                        Button::new(("mcp-client-grants", ix))
                                            .secondary()
                                            .small()
                                            .icon(IconName::SlidersHorizontal)
                                            .label(McpMsg::ClientManageGrantsBtn.get(locale))
                                            .disabled(!selected_agent_exists)
                                            .tooltip(if selected_agent_exists {
                                                McpMsg::ClientManageGrantsTooltip.get(locale)
                                            } else {
                                                McpMsg::ClientBindingWillAutoCreate.get(locale)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_grants_drawer(
                                                    aid_for_grants_btn.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
            });

        let local_mcp_cfg = self.app_state.read(cx).capabilities().local_mcp_client_config;
        div()
            .id("mcp-guides-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .when(local_mcp_cfg, |d| {
                        d.child(section_group(
                            McpMsg::DetectedClientsTitle.get(locale),
                            Some(auto_config_hint.into()),
                            Some(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(tinted_badge(
                                        format_installed_count(installed_count, locale),
                                        tokens.primary,
                                        tokens,
                                    ))
                                    .child(tinted_badge(
                                        format_configured_count(configured_count, locale),
                                        tokens.success,
                                        tokens,
                                    ))
                                    .child(
                                        Button::new("mcp-redetect-clients")
                                            .secondary()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label(McpMsg::RedetectButton.get(locale))
                                            .loading(self.detecting_clients)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.refresh_detected_clients(window, cx);
                                            })),
                                    )
                                    .into_any_element(),
                            ),
                            section_card(tokens).child(
                                if self.detecting_clients && self.detected_clients.is_empty() {
                                    PanelLoading::render(
                                        McpMsg::DetectingClientsLoading.get(locale),
                                        tokens,
                                    )
                                    .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .children(detected_rows)
                                        .into_any_element()
                                },
                            ),
                            tokens,
                        ))
                    })
                    .child(section_group(
                        McpMsg::SnippetPreviewTitle.get(locale),
                        Some(format_active_endpoint_hint(&endpoint, locale).into()),
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .child(client_picker)
                                .child(
                                    Button::new("mcp-copy-guide")
                                        .primary()
                                        .small()
                                        .icon(IconName::Copy)
                                        .label(McpMsg::CopySnippetButton.get(locale))
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_txt.clone(),
                                            ));
                                        }),
                                )
                                .into_any_element(),
                        ),
                        settings_card(tokens).child(
                            div().w_full().h(px(230.0)).child(
                                Editor::new(&self.guide_editor)
                                    .h_full()
                                    .bordered(true)
                                    .readonly(true),
                            ),
                        ),
                        tokens,
                    ))
                    // UI-22: Persistent environment-variable recommendation (avoid inline plaintext keys)
                    .child(section_group(
                        McpMsg::GuideEnvVarTitle.get(locale),
                        Some(McpMsg::GuideEnvVarDesc.get(locale).into()),
                        Some(
                            Button::new("mcp-copy-env-guide")
                                .secondary()
                                .small()
                                .icon(IconName::Copy)
                                .label(McpMsg::BtnCopyEnvGuide.get(locale))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        env_recommendation_copy.clone(),
                                    ));
                                })
                                .into_any_element(),
                        ),
                        section_card(tokens).child(
                            div()
                                .w_full()
                                .font_family(mono_font.clone())
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(env_recommendation),
                        ),
                        tokens,
                    ))
                    // UI-22: MCP tool permission tiers + db_execute three safety gates
                    .child(section_group(
                        McpMsg::GuideToolTiersTitle.get(locale),
                        None,
                        None,
                        section_card(tokens)
                            .child(
                                flat_row(tokens)
                                    .child(tinted_badge(
                                        McpMsg::GrantReadOnly.get(locale),
                                        tokens.primary,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font.clone())
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::GuideTierReadOnlyTools.get(locale)),
                                    ),
                            )
                            .child(
                                flat_row(tokens)
                                    .child(tinted_badge(
                                        McpMsg::GrantDataWrite.get(locale),
                                        tokens.warning,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font.clone())
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::GuideTierDataWriteTools.get(locale)),
                                    ),
                            )
                            .child(
                                flat_row(tokens)
                                    .child(tinted_badge(
                                        McpMsg::GrantFull.get(locale),
                                        tokens.danger,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font.clone())
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::GuideTierFullTools.get(locale)),
                                    ),
                            )
                            .child(
                                flat_row(tokens)
                                    .child(tinted_badge(
                                        McpMsg::BadgeAllowConnMgmt.get(locale),
                                        tokens.warning,
                                        tokens,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(mono_font)
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(McpMsg::GuideTierConnAdminTools.get(locale)),
                                    ),
                            )
                            .child(
                                callout_box(tokens.danger)
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.danger))
                                            .child(McpMsg::GuideSafetyGatesTitle.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(McpMsg::GuideSafetyGate1.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(McpMsg::GuideSafetyGate2.get(locale)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(McpMsg::GuideSafetyGate3.get(locale)),
                                    ),
                            ),
                        tokens,
                    )),
            )
    }
}

impl Render for McpPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let app_state = self.app_state.read(cx);
            (app_state.tokens(), app_state.locale())
        };
        let ent_tab = cx.entity();
        let sub_bar = SegmentedControl::new("mcp-sub-tab-ctrl").md().items(
            [
                (
                    McpSubTab::Settings,
                    McpMsg::SubTabSettings.get(locale).to_string(),
                ),
                (
                    McpSubTab::Agents,
                    format_sub_tab_agents(self.agents.len(), locale),
                ),
                (
                    McpSubTab::Guides,
                    McpMsg::SubTabGuides.get(locale).to_string(),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (tab, lbl))| {
                let ent = ent_tab.clone();
                SegmentedOption::new(("mcp-sub-tab", ix), lbl)
                    .selected(self.sub_tab == tab)
                    .on_select(move |window, cx| {
                        ent.update(cx, |this, cx| {
                            this.sub_tab = tab;
                            if tab == McpSubTab::Guides {
                                this.refresh_detected_clients(window, cx);
                                this.update_guide_text(window, cx);
                            }
                            cx.notify();
                        });
                    })
            }),
        );

        let content = match self.sub_tab {
            McpSubTab::Settings => self
                .render_settings_tab(&tokens, locale, cx)
                .into_any_element(),
            McpSubTab::Agents => self
                .render_agents_tab(&tokens, locale, cx)
                .into_any_element(),
            McpSubTab::Guides => self
                .render_guides_tab(&tokens, locale, cx)
                .into_any_element(),
        };
        let grants_drawer = self.render_grants_drawer(&tokens, locale, window, cx);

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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(content),
            )
            .when_some(grants_drawer, |d, drawer| d.child(drawer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mcp_client_guide_snippets_for_all_3_clients() {
        let claude = build_mcp_client_guide_json(
            McpClientGuideKind::ClaudeDesktop,
            "http://127.0.0.1:15173/mcp",
            "zql_mcp_secret",
        );
        assert!(claude.contains("Bearer zql_mcp_secret"));
        assert!(claude.contains("\"zql\""));
        assert!(claude.contains("http://127.0.0.1:15173/mcp"));

        let cursor = build_mcp_client_guide_json(
            McpClientGuideKind::Cursor,
            "http://127.0.0.1:15173/mcp",
            "",
        );
        assert!(cursor.contains("zql_mcp_YOUR_AGENT_KEY"));

        let http = build_mcp_client_guide_json(
            McpClientGuideKind::GenericHttp,
            "http://127.0.0.1:15173/mcp",
            "k1",
        );
        assert!(http.contains("\"method\": \"initialize\""));
    }

    #[test]
    fn direct_agent_connection_grant_revokes_readonly_without_passing_through_write_or_full() {
        let initial = vec![
            (10, McpAccessLevel::ReadOnly),
            (20, McpAccessLevel::DataWrite),
        ];

        // Direct revoke from ReadOnly -> None removes grant in one step (never escalates).
        let revoked = apply_agent_connection_grant(&initial, 10, None);
        assert_eq!(revoked, vec![(20, McpAccessLevel::DataWrite)]);

        // Direct jump from None -> Full sets Full without intermediate writes.
        let granted_full = apply_agent_connection_grant(&revoked, 30, Some(McpAccessLevel::Full));
        assert_eq!(
            granted_full,
            vec![(20, McpAccessLevel::DataWrite), (30, McpAccessLevel::Full),]
        );

        // Direct downgrade from Full -> ReadOnly updates in-place.
        let downgraded =
            apply_agent_connection_grant(&granted_full, 30, Some(McpAccessLevel::ReadOnly));
        assert_eq!(
            downgraded,
            vec![
                (20, McpAccessLevel::DataWrite),
                (30, McpAccessLevel::ReadOnly),
            ]
        );
    }

    #[test]
    fn one_click_reusable_key_strictly_matches_target_client_agent_id() {
        let privileged = (
            "ops-prod-admin".to_string(),
            "zql_mcp_super_secret".to_string(),
        );
        // Privileged agent key must NEVER be reused when configuring Cursor / Codex / VS Code (P1-10).
        assert!(
            reusable_revealed_key_for_client(Some(&privileged), McpClientGuideKind::Cursor)
                .is_none()
        );
        assert!(
            reusable_revealed_key_for_client(Some(&privileged), McpClientGuideKind::CodexCli)
                .is_none()
        );
        assert!(
            reusable_revealed_key_for_client(Some(&privileged), McpClientGuideKind::VsCode)
                .is_none()
        );

        // Matching client agent key IS safely reused (case-insensitive).
        let cursor_key = ("Cursor".to_string(), "zql_mcp_cursor_key".to_string());
        assert_eq!(
            reusable_revealed_key_for_client(Some(&cursor_key), McpClientGuideKind::Cursor),
            Some(("Cursor", "zql_mcp_cursor_key"))
        );
    }

    #[test]
    fn mcp_grant_validation_blocks_readonly_writes_and_gates_production_writes() {
        use zql_core::{DbType, DriverMode, SshTunnelSummary};
        let make_conn = |readonly: bool, environment: Environment| ConnectionProfile {
            id: 1,
            name: "prod-orders".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://localhost:5432/orders".into(),
            username: "app".into(),
            environment,
            readonly,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let make_agent = |allow_production: bool| McpAgentRecord {
            id: 1,
            agent_id: "cursor".into(),
            enabled: true,
            allow_production,
            allow_connection_management: false,
            connections: vec![],
            created_at: String::new(),
            updated_at: String::new(),
        };

        // Readonly connection rejects DataWrite and Full, allows ReadOnly / None (UI-17).
        let ro_conn = make_conn(true, Environment::Dev);
        let ag = make_agent(true);
        assert!(
            validate_mcp_grant_change(&ro_conn, &ag, Some(McpAccessLevel::DataWrite), Locale::En)
                .is_err()
        );
        assert!(
            validate_mcp_grant_change(&ro_conn, &ag, Some(McpAccessLevel::Full), Locale::En)
                .is_err()
        );
        assert!(
            !validate_mcp_grant_change(&ro_conn, &ag, Some(McpAccessLevel::ReadOnly), Locale::En)
                .unwrap()
        );

        // Production connection write/full requires allow_production AND typed confirmation (UI-17).
        let prod_conn = make_conn(false, Environment::Prod);
        let ag_no_prod = make_agent(false);
        assert!(
            validate_mcp_grant_change(
                &prod_conn,
                &ag_no_prod,
                Some(McpAccessLevel::DataWrite),
                Locale::En
            )
            .is_err()
        );
        assert!(
            validate_mcp_grant_change(
                &prod_conn,
                &ag_no_prod,
                Some(McpAccessLevel::Full),
                Locale::En
            )
            .is_err()
        );
        assert!(
            !validate_mcp_grant_change(
                &prod_conn,
                &ag_no_prod,
                Some(McpAccessLevel::ReadOnly),
                Locale::En
            )
            .unwrap()
        );

        let ag_prod = make_agent(true);
        assert!(
            validate_mcp_grant_change(
                &prod_conn,
                &ag_prod,
                Some(McpAccessLevel::DataWrite),
                Locale::En
            )
            .unwrap()
        );
        assert!(
            validate_mcp_grant_change(&prod_conn, &ag_prod, Some(McpAccessLevel::Full), Locale::En)
                .unwrap()
        );
    }

    #[test]
    fn mcp_settings_validation_rejects_invalid_numbers_and_bound_conflicts() {
        let base = McpSettings {
            enabled: true,
            default_query_rows: 100,
            max_query_rows: 500,
            max_result_cells: 20_000,
            max_result_text_chars: 1_000_000,
            max_cell_text_chars: 20_000,
            max_sql_chars: 200_000,
            query_timeout_seconds: 30,
            execute_timeout_seconds: 60,
            export_max_kilobytes: 1024,
            script_max_concurrent_per_connection: 2,
            metadata_page_size: 50,
            max_metadata_page_size: 200,
            table_page_size: 50,
            max_table_page_size: 100,
            session_ttl_minutes: 120,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let valid_raw = RawMcpSettingsFields {
            default_query_rows: "100".into(),
            max_query_rows: "500".into(),
            max_result_cells: "20000".into(),
            max_result_text_chars: "1000000".into(),
            max_cell_text_chars: "20000".into(),
            max_sql_chars: "200000".into(),
            query_timeout_seconds: "30".into(),
            execute_timeout_seconds: "60".into(),
            export_max_kilobytes: "1024".into(),
            script_max_concurrent_per_connection: "2".into(),
            metadata_page_size: "50".into(),
            max_metadata_page_size: "200".into(),
            table_page_size: "50".into(),
            max_table_page_size: "100".into(),
            session_ttl_minutes: "120".into(),
        };
        assert!(parse_and_validate_mcp_settings(&valid_raw, &base, Locale::En).is_ok());

        // Non-numeric text rejected instead of silently falling back (P2-17).
        let mut bad_text = valid_raw.clone();
        bad_text.default_query_rows = "abc".into();
        assert!(parse_and_validate_mcp_settings(&bad_text, &base, Locale::En).is_err());

        // default_query_rows > max_query_rows rejected.
        let mut bad_bounds = valid_raw.clone();
        bad_bounds.default_query_rows = "600".into();
        bad_bounds.max_query_rows = "500".into();
        assert!(parse_and_validate_mcp_settings(&bad_bounds, &base, Locale::En).is_err());

        // Store-level out-of-range check (export_max_kilobytes < 64) rejected via validate_mcp_settings.
        let mut bad_export = valid_raw;
        bad_export.export_max_kilobytes = "16".into();
        assert!(parse_and_validate_mcp_settings(&bad_export, &base, Locale::En).is_err());
    }

    fn make_test_conn(
        id: i64,
        name: &str,
        db_type: DbType,
        env: Environment,
        readonly: bool,
        group: Option<&str>,
        jdbc_url: &str,
    ) -> ConnectionProfile {
        use zql_core::{DriverMode, SshTunnelSummary};
        ConnectionProfile {
            id,
            name: name.into(),
            db_type,
            jdbc_url: jdbc_url.into(),
            username: "app".into(),
            environment: env,
            readonly,
            driver_mode: DriverMode::Auto,
            group_name: group.map(ToString::to_string),
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn make_test_agent(
        id: i64,
        agent_id: &str,
        enabled: bool,
        allow_prod: bool,
        allow_conn_mgmt: bool,
        grants: &[(i64, McpAccessLevel)],
    ) -> McpAgentRecord {
        McpAgentRecord {
            id,
            agent_id: agent_id.into(),
            enabled,
            allow_production: allow_prod,
            allow_connection_management: allow_conn_mgmt,
            connections: grants
                .iter()
                .map(|&(cid, lvl)| McpAgentConnectionGrant {
                    agent_id: agent_id.into(),
                    connection_id: cid,
                    access_level: lvl,
                })
                .collect(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn resolve_one_click_agent_action_preserves_isolation_and_supports_custom_agents() {
        let mine = make_test_agent(
            1,
            "mine",
            true,
            true,
            true,
            &[(10, McpAccessLevel::ReadOnly), (20, McpAccessLevel::DataWrite)],
        );
        let cursor_agent = make_test_agent(2, "cursor", true, false, false, &[]);
        let disabled_agent = make_test_agent(3, "legacy", false, false, false, &[]);
        let agents = vec![mine, cursor_agent, disabled_agent];

        let revealed_mine = ("mine".to_string(), "zql_mcp_mine_live".to_string());

        // 1. DedicatedDefault MUST NOT leak custom agent `mine`'s live key to Codex (`P1-10`).
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::CodexCli,
                &ClientAgentBinding::DedicatedDefault,
                &agents,
                Some(&revealed_mine),
            ),
            OneClickAgentResolution::AutoCreateDedicated {
                agent_id: "codex".into(),
            }
        );

        // 2. DedicatedDefault for an existing dedicated agent without matching live key asks to rotate.
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::Cursor,
                &ClientAgentBinding::DedicatedDefault,
                &agents,
                Some(&revealed_mine),
            ),
            OneClickAgentResolution::ConfirmRotateExisting {
                agent_id: "cursor".into(),
                is_custom_agent: false,
                allow_production: false,
                allow_connection_management: false,
                granted_connections: 0,
            }
        );

        // 3. Explicit custom Agent `mine` WITH matching live key reuses key directly without rotation.
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::CodexCli,
                &ClientAgentBinding::Existing("mine".into()),
                &agents,
                Some(&revealed_mine),
            ),
            OneClickAgentResolution::ReuseRevealedKey {
                agent_id: "mine".into(),
                api_key: "zql_mcp_mine_live".into(),
            }
        );

        // 4. Explicit custom Agent `mine` WITHOUT live key prompts rotation with privilege warnings.
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::CodexCli,
                &ClientAgentBinding::Existing("mine".into()),
                &agents,
                None,
            ),
            OneClickAgentResolution::ConfirmRotateExisting {
                agent_id: "mine".into(),
                is_custom_agent: true,
                allow_production: true,
                allow_connection_management: true,
                granted_connections: 2,
            }
        );

        // 5. Disabled custom Agent is blocked.
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::CodexCli,
                &ClientAgentBinding::Existing("legacy".into()),
                &agents,
                None,
            ),
            OneClickAgentResolution::AgentDisabled {
                agent_id: "legacy".into(),
            }
        );

        // 6. Deleted/stale custom Agent binding gracefully falls back to client's DedicatedDefault.
        assert_eq!(
            resolve_one_click_agent_action(
                McpClientGuideKind::CodexCli,
                &ClientAgentBinding::Existing("deleted-agent".into()),
                &agents,
                Some(&revealed_mine),
            ),
            OneClickAgentResolution::AutoCreateDedicated {
                agent_id: "codex".into(),
            }
        );
    }

    #[test]
    fn drawer_filter_and_sort_prioritizes_highest_grants_and_matches_metadata() {
        let conns = vec![
            make_test_conn(
                1,
                "alpha-dev",
                DbType::PostgreSql,
                Environment::Dev,
                false,
                Some("Core"),
                "jdbc:postgresql://10.0.0.1:5432/app?sslmode=require",
            ),
            make_test_conn(
                2,
                "zeta-prod",
                DbType::Oracle,
                Environment::Prod,
                false,
                Some("Clearing"),
                "jdbc:oracle:thin:@//10.0.0.9:1521/ORCL",
            ),
            make_test_conn(
                3,
                "beta-test",
                DbType::OceanBaseOracle,
                Environment::Test,
                true,
                Some("Accounting"),
                "jdbc:oceanbase://10.0.0.5:2881/fbip",
            ),
            make_test_conn(
                4,
                "gamma-dev",
                DbType::Sqlite,
                Environment::Dev,
                false,
                None,
                "jdbc:sqlite:/tmp/demo.db",
            ),
        ];
        let agent = make_test_agent(
            1,
            "mine",
            true,
            true,
            false,
            &[
                (1, McpAccessLevel::ReadOnly),
                (2, McpAccessLevel::Full),
                (3, McpAccessLevel::DataWrite),
            ],
        );

        // Granted connections sorted by severity: Full(2) > DataWrite(3) > ReadOnly(1) > None(4).
        let all_ids: Vec<i64> =
            filter_and_sort_connections_for_drawer(&conns, &agent, "", GrantDrawerFilter::All)
                .into_iter()
                .map(|c| c.id)
                .collect();
        assert_eq!(all_ids, vec![2, 3, 1, 4]);

        let granted_ids: Vec<i64> = filter_and_sort_connections_for_drawer(
            &conns,
            &agent,
            "",
            GrantDrawerFilter::GrantedOnly,
        )
        .into_iter()
        .map(|c| c.id)
        .collect();
        assert_eq!(granted_ids, vec![2, 3, 1]);

        let ungranted_ids: Vec<i64> = filter_and_sort_connections_for_drawer(
            &conns,
            &agent,
            "",
            GrantDrawerFilter::UngrantedOnly,
        )
        .into_iter()
        .map(|c| c.id)
        .collect();
        assert_eq!(ungranted_ids, vec![4]);

        // Search by group name and host/dialect.
        let by_group: Vec<i64> = filter_and_sort_connections_for_drawer(
            &conns,
            &agent,
            "accounting",
            GrantDrawerFilter::All,
        )
        .into_iter()
        .map(|c| c.id)
        .collect();
        assert_eq!(by_group, vec![3]);

        let by_env: Vec<i64> =
            filter_and_sort_connections_for_drawer(&conns, &agent, "", GrantDrawerFilter::EnvProd)
                .into_iter()
                .map(|c| c.id)
                .collect();
        assert_eq!(by_env, vec![2]);

        // Endpoint summary hides JDBC query parameters and retains group + dialect + host.
        assert_eq!(
            summarize_connection_endpoint(&conns[0]),
            "Core · PostgreSQL · 10.0.0.1:5432/app"
        );
        assert_eq!(
            summarize_connection_endpoint(&conns[3]),
            "SQLite · /tmp/demo.db"
        );
    }

    #[test]
    fn bulk_readonly_grants_skip_prod_and_preserve_higher_existing_grants() {
        let conns = vec![
            make_test_conn(
                1,
                "dev-existing-write",
                DbType::PostgreSql,
                Environment::Dev,
                false,
                None,
                "jdbc:postgresql://localhost:5432/a",
            ),
            make_test_conn(
                2,
                "prod-ungranted",
                DbType::PostgreSql,
                Environment::Prod,
                false,
                None,
                "jdbc:postgresql://localhost:5432/b",
            ),
            make_test_conn(
                3,
                "test-ungranted",
                DbType::MySql,
                Environment::Test,
                false,
                None,
                "jdbc:mysql://localhost:3306/c",
            ),
            make_test_conn(
                4,
                "dev-ro-ungranted",
                DbType::Sqlite,
                Environment::Dev,
                true,
                None,
                "jdbc:sqlite:/tmp/d.db",
            ),
        ];

        let existing = vec![(1, McpAccessLevel::DataWrite)];
        let (next, added, skipped_prod) = compute_bulk_readonly_grants(&existing, &conns);
        assert_eq!(added, 2);
        assert_eq!(skipped_prod, 1);
        assert_eq!(
            next,
            vec![
                (1, McpAccessLevel::DataWrite),
                (3, McpAccessLevel::ReadOnly),
                (4, McpAccessLevel::ReadOnly),
            ]
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[gpui_kit::test]
    fn mcp_panel_agents_drawer_and_custom_client_binding_render_cleanly(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{AppContext as _, base::Root, px, size, test::TestWindowExt as _};
        use zql_client_local::LocalWorkbenchClient;
        use zql_core::i18n::LanguagePreference;
        use zql_core::{ConnectionRequest, DriverMode};
        use zql_ops::AppServices;
        use zql_store::Store;
        use zql_ui_shell::ThemeMode;

        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let store = Arc::new(Store::open_in_memory("mcp-panel-ui-test").unwrap());
        let c_dev = store
            .create_connection(&ConnectionRequest {
                name: "clearing-dev".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: Some("Clearing".into()),
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let c_test = store
            .create_connection(&ConnectionRequest {
                name: "valuation-test".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://127.0.0.1:5432/val".into(),
                username: "app".into(),
                password: None,
                environment: Environment::Test,
                readonly: true,
                driver_mode: DriverMode::Auto,
                group_name: Some("Accounting".into()),
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let c_prod = store
            .create_connection(&ConnectionRequest {
                name: "core-prod".into(),
                db_type: DbType::Oracle,
                jdbc_url: "jdbc:oracle:thin:@//127.0.0.1:1521/ORCL".into(),
                username: "ops".into(),
                password: None,
                environment: Environment::Prod,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: Some("Clearing".into()),
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let created_mine = store
            .create_mcp_agent("mine", true, true, &[(c_dev.id, McpAccessLevel::ReadOnly)])
            .unwrap();
        let _created_cursor = store.create_mcp_agent("cursor", false, false, &[]).unwrap();

        let services = AppServices::from_store(store.clone());
        let client: Arc<dyn WorkbenchClient> = Arc::new(LocalWorkbenchClient::new(services));

        let mut panel_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1440.0), px(900.0)), |window, cx| {
            let app_state = cx.new(|_| {
                let mut st = AppState::new_noop();
                st.connections = vec![c_dev.clone(), c_test.clone(), c_prod.clone()];
                st
            });
            let panel = cx.new(|cx| {
                let mut v = McpPanelView::new_with_auto_detect(
                    client.clone(),
                    app_state.clone(),
                    false,
                    window,
                    cx,
                );
                v.agents = store.list_mcp_agents().unwrap();
                v.revealed_api_key = Some(("mine".into(), created_mine.api_key.clone()));
                v.detected_clients = vec![
                    DetectedMcpClient {
                        kind: McpClientGuideKind::CodexCli,
                        installed: true,
                        detected_via: Some("CLI: /usr/local/bin/codex".into()),
                        config_path: PathBuf::from("/tmp/codex/config.toml"),
                        status: McpClientConfigStatus::NotConfigured,
                    },
                    DetectedMcpClient {
                        kind: McpClientGuideKind::Cursor,
                        installed: true,
                        detected_via: Some("App: /Applications/Cursor.app".into()),
                        config_path: PathBuf::from("/tmp/cursor/mcp.json"),
                        status: McpClientConfigStatus::ConfiguredCurrent,
                    },
                ];
                v
            });
            state_slot = Some(app_state);
            panel_slot = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = panel_slot.unwrap();
        let app_state = state_slot.unwrap();

        // 1. Render Agents tab and open the right-hand Connection Grants drawer for `mine`.
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            panel.update(cx, |this, cx| {
                this.sub_tab = McpSubTab::Agents;
                this.open_grants_drawer("mine".into(), window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // 2. Verify bulk ReadOnly inside drawer skips PROD and grants ungranted non-PROD.
        cx.update_window(window.into(), |_, window, cx| {
            panel.update(cx, |this, cx| {
                let mine = this
                    .agents
                    .iter()
                    .find(|a| a.agent_id == "mine")
                    .cloned()
                    .unwrap();
                this.bulk_grant_visible_readonly(
                    &mine,
                    vec![c_dev.clone(), c_test.clone(), c_prod.clone()],
                    window,
                    cx,
                );
            });
            window.render_frame(cx);
        })
        .unwrap();
        for _ in 0..50 {
            cx.run_until_parked();
            if store.get_mcp_agent("mine").unwrap().connections.len() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let reloaded_mine = store.get_mcp_agent("mine").unwrap();
        assert_eq!(reloaded_mine.connections.len(), 2);
        assert!(
            reloaded_mine
                .connections
                .iter()
                .any(|g| g.connection_id == c_test.id && g.access_level == McpAccessLevel::ReadOnly)
        );
        assert!(
            !reloaded_mine
                .connections
                .iter()
                .any(|g| g.connection_id == c_prod.id)
        );

        // 3. Close drawer, switch to Guides tab, bind Codex CLI to custom Agent `mine`,
        //    and verify snippet preview populates `mine`'s live key while Cursor stays isolated.
        cx.update_window(window.into(), |_, window, cx| {
            panel.update(cx, |this, cx| {
                this.close_grants_drawer(cx);
                this.sub_tab = McpSubTab::Guides;
                this.guide_kind = McpClientGuideKind::CodexCli;
                this.set_client_agent_binding(
                    McpClientGuideKind::CodexCli,
                    ClientAgentBinding::Existing("mine".into()),
                    window,
                    cx,
                );
                let snippet = this.guide_editor.read(cx).value().to_string();
                assert!(
                    snippet.contains(&created_mine.api_key),
                    "Codex snippet should include custom bound Agent `mine` live key"
                );
                assert_eq!(
                    this.effective_binding_for_client(McpClientGuideKind::Cursor),
                    ClientAgentBinding::DedicatedDefault
                );
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // 4. Exercise narrow window (1040x760), Dark theme, and zh-TW / English locales with drawer open.
        for (mode, lang) in [
            (ThemeMode::Dark, LanguagePreference::ZhTw),
            (ThemeMode::Light, LanguagePreference::En),
        ] {
            cx.update_window(window.into(), |_, window, cx| {
                app_state.update(cx, |s, cx| {
                    s.set_theme_mode(mode, cx);
                    s.set_language_preference(lang, cx);
                });
                panel.update(cx, |this, cx| {
                    this.open_grants_drawer("mine".into(), window, cx);
                });
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }
}
