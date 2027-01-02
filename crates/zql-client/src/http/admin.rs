//! `HttpWorkbenchClient` implementation of [`AdminApi`] (MCP, Audit, Config Archive, RBAC, PAT).

use super::HttpWorkbenchClient;
use super::transport::{HttpMethod, HttpRequestSpec, percent_encode};
use crate::{AdminApi, ClientFuture, box_client_future};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use zql_core::{
    AccessPolicy, AccessTemplate, AccessTokenView, AlertStatus, AppUserRecord,
    AuditChainVerification, AuditCsvExport, AuditDetailResponse, AuditFacets, AuditLogEntry,
    AuditLogQuery, ConfigArchiveExportOptions, ConfigArchiveImportOptions,
    ConfigArchiveImportSummary, ConnectionPermission, ConnectionPolicyView, CreateTokenRequest,
    CreatedAccessToken, EncryptedConfigArchive, GroupInput, McpAgentCredentialResult,
    McpAgentUpsertRequest, McpAgentView, McpConfigUpdateRequest, McpConfigView,
    TokenConnectionItem, TokenScopeUpdateRequest, UserGroupView, UserInput, ZqlResult,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuditPageWire {
    #[serde(default)]
    items: Vec<AuditLogEntry>,
}

fn apply_audit_query(spec: HttpRequestSpec, query: AuditLogQuery) -> HttpRequestSpec {
    spec.query_opt("actor", query.actor)
        .query_opt("action", query.action)
        .query_opt_display("connectionId", query.connection_id)
        .query_opt("keyword", query.keyword)
        .query_opt_display("fromMs", query.from_ms)
        .query_opt_display("toMs", query.to_ms)
        .query_opt_display("limit", query.limit)
        .query_opt_display("offset", query.offset)
}

impl AdminApi for HttpWorkbenchClient {
    // ── MCP ──────────────────────────────────────────────────────────────────

    fn mcp_config(&self) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/mcp/config"))
                .await
        })
    }

    fn update_mcp_config(
        &self,
        req: McpConfigUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, "/api/mcp/config").json(&req)?;
            client.send_json(spec).await
        })
    }

    fn set_mcp_status(&self, enabled: bool) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, "/api/mcp/status")
                .json(&json!({ "enabled": enabled }))?;
            client.send_json(spec).await
        })
    }

    fn create_mcp_agent(
        &self,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/mcp/agents").json(&req)?;
            client.send_json(spec).await
        })
    }

    fn update_mcp_agent(
        &self,
        id: i64,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, format!("/api/mcp/agents/{id}"))
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn delete_mcp_agent(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/mcp/agents/{id}"),
                ))
                .await
        })
    }

    fn rotate_mcp_agent_key(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/mcp/agents/{id}/rotate-key"),
                ))
                .await
        })
    }

    // ── Audit ────────────────────────────────────────────────────────────────

    fn query_audit_logs(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<AuditLogEntry>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = apply_audit_query(HttpRequestSpec::new(HttpMethod::Get, "/api/audit"), query);
            let page: AuditPageWire = client.send_json(spec).await?;
            Ok(page.items)
        })
    }

    fn get_audit_entry(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditLogEntry>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/audit/{id}"),
                ))
                .await
        })
    }

    fn get_audit_detail(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditDetailResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/audit/{id}/detail"),
                ))
                .await
        })
    }

    fn audit_facets(&self) -> ClientFuture<'_, ZqlResult<AuditFacets>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/audit/facets"))
                .await
        })
    }

    fn verify_audit_chain(
        &self,
        from_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<AuditChainVerification>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/audit/chain")
                .query_opt_display("fromId", from_id);
            client.send_json(spec).await
        })
    }

    fn export_audit_csv(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<AuditCsvExport>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = apply_audit_query(
                HttpRequestSpec::new(HttpMethod::Get, "/api/audit/export"),
                query,
            );
            let resp = client.send_raw(spec).await?;
            let row_count = resp
                .header("x-audit-export-rows")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let capped = resp
                .header("x-audit-export-capped")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            Ok(AuditCsvExport {
                csv_bytes: resp.body,
                row_count,
                capped,
            })
        })
    }

    fn audit_alert_status(&self) -> ClientFuture<'_, ZqlResult<AlertStatus>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/audit/alerts/status",
                ))
                .await
        })
    }

    fn test_audit_alert(&self) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Post,
                    "/api/audit/alerts/test",
                ))
                .await
        })
    }

    // ── Config Archive ───────────────────────────────────────────────────────

    fn export_config_archive(
        &self,
        passphrase: String,
        options: ConfigArchiveExportOptions,
    ) -> ClientFuture<'_, ZqlResult<EncryptedConfigArchive>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                "/api/admin/connections/archive/export",
            )
            .json(&json!({
                "passphrase": passphrase,
                "connectionIds": options.connection_ids,
                "includeMcp": options.include_mcp,
            }))?;
            client.send_json(spec).await
        })
    }

    fn import_config_archive(
        &self,
        archive: EncryptedConfigArchive,
        passphrase: String,
        options: ConfigArchiveImportOptions,
    ) -> ClientFuture<'_, ZqlResult<ConfigArchiveImportSummary>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                "/api/admin/connections/archive/import",
            )
            .json(&json!({
                "archive": archive,
                "passphrase": passphrase,
                "conflictStrategy": options.conflict_strategy.as_str(),
                "includeMcp": options.include_mcp,
            }))?;
            client.send_json(spec).await
        })
    }

    // ── RBAC Users / Groups / Policies / PAT ─────────────────────────────────

    fn list_users(&self) -> ClientFuture<'_, ZqlResult<Vec<AppUserRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/admin/users"))
                .await
        })
    }

    fn create_user(&self, input: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/admin/users").json(&input)?;
            client.send_json(spec).await
        })
    }

    fn update_user(
        &self,
        id: i64,
        input: UserInput,
    ) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Put, format!("/api/admin/users/{id}"))
                .json(&input)?;
            client.send_json(spec).await
        })
    }

    fn delete_user(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/admin/users/{id}"),
                ))
                .await
        })
    }

    fn list_groups(&self) -> ClientFuture<'_, ZqlResult<Vec<UserGroupView>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/admin/access/groups",
                ))
                .await
        })
    }

    fn create_group(&self, input: GroupInput) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, "/api/admin/access/groups").json(&input)?;
            client.send_json(spec).await
        })
    }

    fn update_group(
        &self,
        id: i64,
        input: GroupInput,
    ) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Put,
                format!("/api/admin/access/groups/{id}"),
            )
            .json(&input)?;
            client.send_json(spec).await
        })
    }

    fn delete_group(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/admin/access/groups/{id}"),
                ))
                .await
        })
    }

    fn access_templates(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTemplate>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/admin/access/templates",
                ))
                .await
        })
    }

    fn get_connection_policy(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/admin/access/connections/{conn_id}"),
                ))
                .await
        })
    }

    fn save_connection_policy(
        &self,
        conn_id: i64,
        policy: AccessPolicy,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Put,
                format!("/api/admin/access/connections/{conn_id}"),
            )
            .json(&policy)?;
            client.send_json(spec).await
        })
    }

    fn my_permissions(
        &self,
        conn_ids: Vec<i64>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<i64, Vec<ConnectionPermission>>>> {
        let client = self.clone();
        box_client_future(async move {
            if conn_ids.is_empty() {
                return Ok(HashMap::new());
            }
            let joined = conn_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/access/me")
                .query("connectionIds", joined);
            let raw: HashMap<String, Vec<ConnectionPermission>> = client.send_json(spec).await?;
            let mut out = HashMap::with_capacity(raw.len());
            for (k, v) in raw {
                if let Ok(id) = k.parse::<i64>() {
                    out.insert(id, v);
                }
            }
            Ok(out)
        })
    }

    fn list_my_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/tokens"))
                .await
        })
    }

    fn create_my_token(
        &self,
        req: CreateTokenRequest,
    ) -> ClientFuture<'_, ZqlResult<CreatedAccessToken>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/tokens").json(&req)?;
            client.send_json(spec).await
        })
    }

    fn revoke_my_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded = percent_encode(&id);
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/tokens/{encoded}"),
                ))
                .await
        })
    }

    fn list_token_connections(&self) -> ClientFuture<'_, ZqlResult<Vec<TokenConnectionItem>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/tokens/connections",
                ))
                .await
        })
    }

    fn update_token_scope(
        &self,
        id: String,
        req: TokenScopeUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<AccessTokenView>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded = percent_encode(&id);
            let spec = HttpRequestSpec::new(
                HttpMethod::Put,
                format!("/api/tokens/{encoded}/connections"),
            )
            .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn list_admin_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/admin/tokens"))
                .await
        })
    }

    fn admin_revoke_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded = percent_encode(&id);
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/admin/tokens/{encoded}"),
                ))
                .await
        })
    }
}
