//! Auth、系统信息、RBAC、PAT 与工作台扩展 REST 契约 DTO（与 `zql-server` JSON 1:1 对齐）。

use crate::dto::engine::DriverRuntimeSummary;
use crate::dto::ops::OperationKind;
use crate::dto::store::{AppAccessTokenRecord, AppUserGroupRecord, Grant};
use crate::enums::{AuthMode, ConnectionPermission, DbType, Environment, McpAccessLevel, ServerMode};
use crate::models::ConnectionProfile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ── Auth & System ────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub mode: ServerMode,
    pub auth_mode: AuthMode,
    pub enabled: bool,
    pub authenticated: bool,
    pub auth_type: String,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub role: Option<String>,
    pub provider: String,
    pub password_login: bool,
    pub login_url: Option<String>,
    pub csrf_token: Option<String>,
    pub csrf_header_name: Option<String>,
    #[serde(default)]
    pub redirect_loopback_host: bool,
}

impl std::fmt::Debug for AuthStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthStatus")
            .field("mode", &self.mode)
            .field("auth_mode", &self.auth_mode)
            .field("enabled", &self.enabled)
            .field("authenticated", &self.authenticated)
            .field("auth_type", &self.auth_type)
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("provider", &self.provider)
            .field("password_login", &self.password_login)
            .field("login_url", &self.login_url)
            .field("csrf_token", &self.csrf_token.as_ref().map(|_| "<redacted>"))
            .field("csrf_header_name", &self.csrf_header_name)
            .field("redirect_loopback_host", &self.redirect_loopback_host)
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WhoAmI {
    pub authenticated: bool,
    pub auth_type: String,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub role: Option<String>,
    pub token_id: Option<String>,
    pub token_name: Option<String>,
    pub connection_scope: Option<String>,
    pub allowed_connection_ids: Option<Vec<i64>>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoginResult {
    pub authenticated: bool,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub csrf_token: String,
}

impl std::fmt::Debug for LoginResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginResult")
            .field("authenticated", &self.authenticated)
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("csrf_token", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub product: String,
    pub version: String,
    pub api_version: u32,
    pub mode: ServerMode,
    pub auth_mode: AuthMode,
    pub driver_runtime: DriverRuntimeSummary,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverInstallRequest {
    pub db_type: Option<DbType>,
    /// `"jdbc"` or `"jre"` (defaults to `"jdbc"`).
    pub component: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverInstallHandle {
    pub operation_id: String,
    pub kind: OperationKind,
    pub status: String,
    pub component: String,
    pub db_type: Option<DbType>,
}

// ── Connections & Pools ──────────────────────────────────────────────────────

/// Connection profile paired with whether a saved encrypted password exists, without altering
/// [`ConnectionProfile`]'s strict MCP schema.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDetail {
    #[serde(flatten)]
    pub profile: ConnectionProfile,
    #[serde(default)]
    pub has_saved_password: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PoolReapReport {
    pub ok: bool,
    pub reaped_sessions: usize,
    pub reaped_pools: usize,
    pub reaped_agents: usize,
}

// ── Table Import Preview ─────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableImportPreview {
    pub preview_only: bool,
    pub statement_count: usize,
    pub row_count: usize,
    pub statements: Vec<String>,
    pub truncated: bool,
}

// ── Audit Facets & Detail ────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditFacets {
    pub actors: Vec<String>,
    pub actions: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditDetailResponse {
    pub detail: Option<String>,
}

// ── MCP Admin Views ──────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpConnectionSummary {
    pub id: i64,
    pub name: String,
    pub db_type: String,
    pub environment: Environment,
    pub readonly: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentGrantInput {
    pub connection_id: i64,
    pub access_level: McpAccessLevel,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentView {
    pub id: i64,
    pub agent_id: String,
    pub enabled: bool,
    pub allow_production: bool,
    pub allow_connection_management: bool,
    #[serde(default)]
    pub grants: Vec<McpAgentGrantInput>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpConfigView {
    pub enabled: bool,
    pub endpoint_path: String,
    pub allowed_origins: Vec<String>,
    pub limits: BTreeMap<String, i64>,
    pub agents: Vec<McpAgentView>,
    pub connections: Vec<McpConnectionSummary>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpConfigUpdateRequest {
    pub allowed_origins: Vec<String>,
    pub limits: BTreeMap<String, i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentUpsertRequest {
    pub agent_id: Option<String>,
    pub enabled: Option<bool>,
    pub grants: Vec<McpAgentGrantInput>,
    #[serde(default)]
    pub allow_production: bool,
    #[serde(default)]
    pub allow_connection_management: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentCredentialResult {
    pub agent: McpAgentView,
    pub credential: String,
}

impl std::fmt::Debug for McpAgentCredentialResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpAgentCredentialResult")
            .field("agent", &self.agent)
            .field("credential", &"<redacted>")
            .finish()
    }
}

// ── RBAC & PAT Admin Views ───────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessTemplate {
    pub key: String,
    pub name: String,
    pub description: String,
    pub permissions: Vec<ConnectionPermission>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UserGroupView {
    #[serde(flatten)]
    pub group: AppUserGroupRecord,
    #[serde(default)]
    pub external_member_user_ids: Vec<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPolicyView {
    pub connection_id: i64,
    pub access_mode: String,
    pub owner_user_id: Option<i64>,
    pub grants: Vec<Grant>,
    pub available_permissions: Vec<ConnectionPermission>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessTokenView {
    #[serde(flatten)]
    pub token: AppAccessTokenRecord,
    pub username: String,
    pub display_name: String,
    pub active: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateTokenRequest {
    pub name: String,
    #[serde(default)]
    pub connection_ids: Vec<i64>,
    pub expires_at: Option<String>,
    pub expires_in_days: Option<i64>,
    pub connection_scope: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenConnectionItem {
    pub id: i64,
    pub name: String,
    pub db_type: String,
    pub environment: Environment,
    pub shared: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenScopeUpdateRequest {
    pub connection_scope: String,
    pub connection_ids: Option<Vec<i64>>,
}
