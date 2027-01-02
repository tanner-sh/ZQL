//! `LocalWorkbenchClient` 对 `AdminApi` 的实现（MCP、审计、配置归档、RBAC 与 PAT）。

use crate::client::LocalWorkbenchClient;
use crate::i18n::LocalClientMsg;
use crate::runtime::{run_blocking_on_handle, run_on_handle};
use chrono::Utc;
use std::collections::{BTreeMap, HashMap, HashSet};
use zql_client::{AdminApi, ClientFuture};
use zql_core::{
    AccessPolicy, AccessTemplate, AccessTokenView, AlertStatus, AppAccessTokenRecord,
    AppUserGroupRecord, AppUserRecord, AuditChainVerification, AuditCsvExport, AuditDetailResponse,
    AuditFacets, AuditLogEntry, AuditLogQuery, ConfigArchiveExportOptions,
    ConfigArchiveImportOptions, ConfigArchiveImportSummary, ConnectionPermission,
    ConnectionPolicyView, CreateTokenRequest, CreatedAccessToken, EncryptedConfigArchive,
    Environment, ErrorCode, GroupInput, McpAccessLevel, McpAgentCredentialResult,
    McpAgentGrantInput, McpAgentRecord, McpAgentUpsertRequest, McpAgentView,
    McpConfigUpdateRequest, McpConfigView, McpConnectionSummary, McpSettings, TokenConnectionItem,
    TokenScopeUpdateRequest, UserGroupView, UserInput, ZqlError, ZqlResult,
    validate_mcp_allowed_origins, validate_mcp_settings,
};
use zql_ops::AppServices;
use zql_store::NewAuditEvent;

const ALL_PERMS: [ConnectionPermission; 7] = [
    ConnectionPermission::ViewMetadata,
    ConnectionPermission::Query,
    ConnectionPermission::Export,
    ConnectionPermission::DataWrite,
    ConnectionPermission::Ddl,
    ConnectionPermission::BackupRestore,
    ConnectionPermission::ConnectionAdmin,
];

fn to_agent_view(agent: &McpAgentRecord) -> McpAgentView {
    McpAgentView {
        id: agent.id,
        agent_id: agent.agent_id.clone(),
        enabled: agent.enabled,
        allow_production: agent.allow_production,
        allow_connection_management: agent.allow_connection_management,
        grants: agent
            .connections
            .iter()
            .map(|g| McpAgentGrantInput {
                connection_id: g.connection_id,
                access_level: g.access_level,
            })
            .collect(),
        created_at: agent.created_at.clone(),
        updated_at: agent.updated_at.clone(),
    }
}

fn build_mcp_config_view(services: &AppServices) -> ZqlResult<McpConfigView> {
    let settings = services.store.get_mcp_settings()?;
    let mut limits = BTreeMap::new();
    limits.insert("defaultQueryRows".into(), i64::from(settings.default_query_rows));
    limits.insert("maxQueryRows".into(), i64::from(settings.max_query_rows));
    limits.insert("maxResultCells".into(), i64::from(settings.max_result_cells));
    limits.insert(
        "maxResultTextChars".into(),
        i64::from(settings.max_result_text_chars),
    );
    limits.insert(
        "maxCellTextChars".into(),
        i64::from(settings.max_cell_text_chars),
    );
    limits.insert("maxSqlChars".into(), i64::from(settings.max_sql_chars));
    limits.insert(
        "queryTimeoutSeconds".into(),
        i64::from(settings.query_timeout_seconds),
    );
    limits.insert(
        "executeTimeoutSeconds".into(),
        i64::from(settings.execute_timeout_seconds),
    );
    limits.insert(
        "exportMaxKilobytes".into(),
        i64::from(settings.export_max_kilobytes),
    );
    limits.insert(
        "maxScriptsPerConnection".into(),
        i64::from(settings.script_max_concurrent_per_connection),
    );
    limits.insert(
        "metadataPageSize".into(),
        i64::from(settings.metadata_page_size),
    );
    limits.insert(
        "maxMetadataPageSize".into(),
        i64::from(settings.max_metadata_page_size),
    );
    limits.insert("tablePageSize".into(), i64::from(settings.table_page_size));
    limits.insert(
        "maxTablePageSize".into(),
        i64::from(settings.max_table_page_size),
    );
    limits.insert(
        "sessionTtlMinutes".into(),
        i64::from(settings.session_ttl_minutes),
    );

    let agents = services
        .store
        .list_mcp_agents()?
        .iter()
        .map(to_agent_view)
        .collect();
    let connections = services
        .engine
        .list_connections()?
        .into_iter()
        .map(|c| McpConnectionSummary {
            id: c.id,
            name: c.name,
            db_type: c.db_type.code().to_string(),
            environment: c.environment,
            readonly: c.readonly,
        })
        .collect();

    Ok(McpConfigView {
        enabled: settings.enabled,
        endpoint_path: "/mcp".to_string(),
        allowed_origins: services.store.list_mcp_allowed_origins()?,
        limits,
        agents,
        connections,
    })
}

fn to_group_view(group: AppUserGroupRecord) -> UserGroupView {
    UserGroupView {
        group,
        external_member_user_ids: Vec::new(),
    }
}

fn to_token_view(user: &AppUserRecord, token: AppAccessTokenRecord) -> AccessTokenView {
    let active = user.enabled
        && user.auth_version == token.issued_auth_version
        && token.revoked_at.is_none()
        && token.expires_at.as_deref().is_none_or(|s| {
            chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|dt| dt > Utc::now())
        });
    AccessTokenView {
        token,
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        active,
    }
}

fn resolve_agent_id(services: &AppServices, id: i64) -> ZqlResult<String> {
    services
        .store
        .list_mcp_agents()?
        .into_iter()
        .find(|a| a.id == id)
        .map(|a| a.agent_id)
        .ok_or_else(|| {
            ZqlError::not_found(ErrorCode::NotFound, LocalClientMsg::McpAgentNotFound.text())
        })
}

fn validate_mcp_agent_grants(
    services: &AppServices,
    req: &McpAgentUpsertRequest,
) -> ZqlResult<Vec<(i64, McpAccessLevel)>> {
    if req.grants.len() > 200 || (req.grants.is_empty() && !req.allow_connection_management) {
        return Err(ZqlError::bad_request(
            LocalClientMsg::McpGrantsRequiredOrTooMany.text(),
        ));
    }
    let mut seen = HashSet::new();
    req.grants
        .iter()
        .map(|g| {
            let conn = services.store.get_connection(g.connection_id)?;
            if !seen.insert(conn.id)
                || (conn.readonly && g.access_level != McpAccessLevel::ReadOnly)
                || (conn.environment == Environment::Prod && !req.allow_production)
            {
                return Err(ZqlError::bad_request(
                    LocalClientMsg::McpGrantDuplicateOrConflict.text(),
                ));
            }
            Ok((conn.id, g.access_level))
        })
        .collect()
}

impl AdminApi for LocalWorkbenchClient {
    // ── MCP ──────────────────────────────────────────────────────────────────

    fn mcp_config(&self) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || build_mcp_config_view(&services))
    }

    fn update_mcp_config(
        &self,
        req: McpConfigUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let current = services.store.get_mcp_settings()?;
            let mut value = serde_json::to_value(&current)
                .map_err(|e| ZqlError::internal(format!("Failed to serialize MCP settings: {e}")))?;
            if let Some(obj) = value.as_object_mut() {
                for (k, v) in req.limits {
                    let key = if k == "maxScriptsPerConnection" {
                        "scriptMaxConcurrentPerConnection".to_string()
                    } else {
                        k
                    };
                    if obj.get(&key).is_some_and(|existing| existing.is_number()) {
                        obj.insert(key, serde_json::json!(v));
                    } else {
                        return Err(ZqlError::bad_request(
                            LocalClientMsg::McpLimitFieldInvalid.text(),
                        ));
                    }
                }
            }
            let updated: McpSettings = serde_json::from_value(value)
                .map_err(|e| ZqlError::bad_request(format!("Invalid MCP limits: {e}")))?;
            validate_mcp_settings(&updated)?;
            let origins = validate_mcp_allowed_origins(&req.allowed_origins)?;
            services
                .store
                .save_mcp_configuration(&updated, Some(&origins))?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_CONFIG_UPDATE".into(),
                ..Default::default()
            });
            build_mcp_config_view(&services)
        })
    }

    fn set_mcp_status(&self, enabled: bool) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        let on_mcp_disabled = self.on_mcp_disabled.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let mut settings = services.store.get_mcp_settings()?;
            settings.enabled = enabled;
            services.store.update_mcp_settings(&settings)?;
            if !enabled
                && let Some(ref cb) = on_mcp_disabled
            {
                cb();
            }
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_STATUS_UPDATE".into(),
                ..Default::default()
            });
            build_mcp_config_view(&services)
        })
    }

    fn create_mcp_agent(
        &self,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let id = req.agent_id.as_deref().unwrap_or_default().trim();
            if id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            {
                return Err(ZqlError::bad_request(LocalClientMsg::McpAgentIdInvalid.text()));
            }
            let grants = validate_mcp_agent_grants(&services, &req)?;
            let saved = services.store.create_mcp_agent(
                id,
                req.allow_production,
                req.allow_connection_management,
                &grants,
            )?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_AGENT_CREATE".into(),
                target: Some(id.to_string()),
                ..Default::default()
            });
            Ok(McpAgentCredentialResult {
                agent: to_agent_view(&saved.agent),
                credential: format!("{id}.{}", saved.api_key),
            })
        })
    }

    fn update_mcp_agent(
        &self,
        id: i64,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let agent_id = resolve_agent_id(&services, id)?;
            let enabled = req
                .enabled
                .ok_or_else(|| ZqlError::bad_request(LocalClientMsg::McpMissingEnabled.text()))?;
            let grants = validate_mcp_agent_grants(&services, &req)?;
            let record = services.store.save_mcp_agent(
                &agent_id,
                &grants,
                Some((
                    enabled,
                    req.allow_production,
                    req.allow_connection_management,
                )),
            )?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_AGENT_UPDATE".into(),
                target: Some(agent_id),
                ..Default::default()
            });
            Ok(to_agent_view(&record))
        })
    }

    fn delete_mcp_agent(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let agent_id = resolve_agent_id(&services, id)?;
            services.store.delete_mcp_agent(&agent_id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_AGENT_DELETE".into(),
                target: Some(agent_id),
                ..Default::default()
            });
            Ok(())
        })
    }

    fn rotate_mcp_agent_key(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let agent_id = resolve_agent_id(&services, id)?;
            let key = services.store.rotate_mcp_agent_key(&agent_id)?;
            let agent = services.store.get_mcp_agent(&agent_id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MCP_AGENT_ROTATE".into(),
                target: Some(agent_id.clone()),
                ..Default::default()
            });
            Ok(McpAgentCredentialResult {
                agent: to_agent_view(&agent),
                credential: format!("{agent_id}.{key}"),
            })
        })
    }

    // ── Audit ────────────────────────────────────────────────────────────────

    fn query_audit_logs(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<AuditLogEntry>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.query_audit_logs(&query)
        })
    }

    fn get_audit_entry(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditLogEntry>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.get_audit_log_by_id(id)?.ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, LocalClientMsg::AuditNotFound.text())
            })
        })
    }

    fn get_audit_detail(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditDetailResponse>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let detail = services.store.audit_detail(id)?;
            Ok(AuditDetailResponse {
                detail: Some(detail),
            })
        })
    }

    fn audit_facets(&self) -> ClientFuture<'_, ZqlResult<AuditFacets>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let (actors, actions) = services.store.audit_facets()?;
            Ok(AuditFacets { actors, actions })
        })
    }

    fn verify_audit_chain(
        &self,
        from_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<AuditChainVerification>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.verify_audit_chain_from(from_id)
        })
    }

    fn export_audit_csv(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<AuditCsvExport>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.export_audit_csv(&query)
        })
    }

    fn audit_alert_status(&self) -> ClientFuture<'_, ZqlResult<AlertStatus>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || Ok(services.store.alert_status()))
    }

    fn test_audit_alert(&self) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "AUDIT_ALERT_TEST".into(),
                target: Some("audit:webhook".into()),
                detail: Some("reason=admin_test_alert".into()),
                ..Default::default()
            })?;
            Ok(())
        })
    }

    // ── Config Archive ───────────────────────────────────────────────────────

    fn export_config_archive(
        &self,
        passphrase: String,
        mut options: ConfigArchiveExportOptions,
    ) -> ClientFuture<'_, ZqlResult<EncryptedConfigArchive>> {
        let services = self.services.clone();
        if options.actor.is_none() {
            options.actor = Some(self.actor.clone());
        }
        run_blocking_on_handle(self.handle.clone(), move || {
            services.export_config_archive_with_options(&passphrase, &options)
        })
    }

    fn import_config_archive(
        &self,
        archive: EncryptedConfigArchive,
        passphrase: String,
        mut options: ConfigArchiveImportOptions,
    ) -> ClientFuture<'_, ZqlResult<ConfigArchiveImportSummary>> {
        let services = self.services.clone();
        if options.actor.is_none() {
            options.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services
                .import_config_archive_with_options(&archive, &passphrase, &options)
                .await
        })
    }

    // ── RBAC & PAT ───────────────────────────────────────────────────────────

    fn list_users(&self) -> ClientFuture<'_, ZqlResult<Vec<AppUserRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || services.store.list_users())
    }

    fn create_user(&self, input: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let user = services.store.save_local_user(None, None, &input)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "USER_CREATE".into(),
                target: Some(user.id.to_string()),
                ..Default::default()
            });
            Ok(user)
        })
    }

    fn update_user(&self, id: i64, input: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let user = services.store.save_local_user(Some(id), None, &input)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "USER_UPDATE".into(),
                target: Some(id.to_string()),
                ..Default::default()
            });
            Ok(user)
        })
    }

    fn delete_user(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.delete_local_user(id, None)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "USER_DELETE".into(),
                target: Some(id.to_string()),
                ..Default::default()
            });
            Ok(())
        })
    }

    fn list_groups(&self) -> ClientFuture<'_, ZqlResult<Vec<UserGroupView>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            Ok(services
                .store
                .list_user_groups()?
                .into_iter()
                .map(to_group_view)
                .collect())
        })
    }

    fn create_group(&self, input: GroupInput) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let group = services.store.save_user_group(None, &input)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "GROUP_CREATE".into(),
                target: Some(group.id.to_string()),
                ..Default::default()
            });
            Ok(to_group_view(group))
        })
    }

    fn update_group(
        &self,
        id: i64,
        input: GroupInput,
    ) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let group = services.store.save_user_group(Some(id), &input)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "GROUP_UPDATE".into(),
                target: Some(id.to_string()),
                ..Default::default()
            });
            Ok(to_group_view(group))
        })
    }

    fn delete_group(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.delete_user_group(id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "GROUP_DELETE".into(),
                target: Some(id.to_string()),
                ..Default::default()
            });
            Ok(())
        })
    }

    fn access_templates(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTemplate>>> {
        run_blocking_on_handle(self.handle.clone(), move || {
            Ok(vec![
                AccessTemplate {
                    key: "READ_ONLY".into(),
                    name: LocalClientMsg::TemplateReadOnlyName.text().into(),
                    description: LocalClientMsg::TemplateReadOnlyDesc.text().into(),
                    permissions: ALL_PERMS[..3].to_vec(),
                },
                AccessTemplate {
                    key: "DEVELOPER".into(),
                    name: LocalClientMsg::TemplateDeveloperName.text().into(),
                    description: LocalClientMsg::TemplateDeveloperDesc.text().into(),
                    permissions: ALL_PERMS[..5].to_vec(),
                },
                AccessTemplate {
                    key: "OPERATIONS".into(),
                    name: LocalClientMsg::TemplateOperationsName.text().into(),
                    description: LocalClientMsg::TemplateOperationsDesc.text().into(),
                    permissions: ALL_PERMS[..6].to_vec(),
                },
                AccessTemplate {
                    key: "CONNECTION_OWNER".into(),
                    name: LocalClientMsg::TemplateConnectionOwnerName.text().into(),
                    description: LocalClientMsg::TemplateConnectionOwnerDesc.text().into(),
                    permissions: vec![ConnectionPermission::ConnectionAdmin],
                },
            ])
        })
    }

    fn get_connection_policy(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let policy = services.store.access_policy(conn_id)?;
            Ok(ConnectionPolicyView {
                connection_id: conn_id,
                access_mode: policy.access_mode,
                owner_user_id: policy.owner_user_id,
                grants: policy.grants,
                available_permissions: ALL_PERMS.to_vec(),
            })
        })
    }

    fn save_connection_policy(
        &self,
        conn_id: i64,
        policy: AccessPolicy,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.replace_access_policy(conn_id, &policy)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "CONNECTION_ACCESS_UPDATE".into(),
                target: Some(conn_id.to_string()),
                ..Default::default()
            });
            let updated = services.store.access_policy(conn_id)?;
            Ok(ConnectionPolicyView {
                connection_id: conn_id,
                access_mode: updated.access_mode,
                owner_user_id: updated.owner_user_id,
                grants: updated.grants,
                available_permissions: ALL_PERMS.to_vec(),
            })
        })
    }

    fn my_permissions(
        &self,
        conn_ids: Vec<i64>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<i64, Vec<ConnectionPermission>>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let existing: std::collections::HashSet<i64> = services
                .engine
                .list_connections()?
                .into_iter()
                .map(|c| c.id)
                .collect();
            let mut out = HashMap::new();
            for id in conn_ids {
                if existing.contains(&id) {
                    out.insert(id, ALL_PERMS.to_vec());
                } else {
                    out.insert(id, Vec::new());
                }
            }
            Ok(out)
        })
    }

    fn list_my_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        run_blocking_on_handle(self.handle.clone(), move || Ok(Vec::new()))
    }

    fn create_my_token(
        &self,
        _req: CreateTokenRequest,
    ) -> ClientFuture<'_, ZqlResult<CreatedAccessToken>> {
        run_blocking_on_handle(self.handle.clone(), move || {
            Err(ZqlError::new(
                400,
                ErrorCode::AuthDisabled,
                LocalClientMsg::PatNotNeededInDesktop.text(),
            ))
        })
    }

    fn revoke_my_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.revoke_access_token(&id)
        })
    }

    fn list_token_connections(&self) -> ClientFuture<'_, ZqlResult<Vec<TokenConnectionItem>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let mut out = Vec::new();
            for c in services.engine.list_connections()? {
                let shared = services.store.access_policy(c.id)?.access_mode == "SHARED";
                out.push(TokenConnectionItem {
                    id: c.id,
                    name: c.name,
                    db_type: c.db_type.code().to_string(),
                    environment: c.environment,
                    shared,
                });
            }
            Ok(out)
        })
    }

    fn update_token_scope(
        &self,
        _id: String,
        _req: TokenScopeUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<AccessTokenView>> {
        run_blocking_on_handle(self.handle.clone(), move || {
            Err(ZqlError::new(
                400,
                ErrorCode::AuthDisabled,
                LocalClientMsg::PatNotNeededInDesktop.text(),
            ))
        })
    }

    fn list_admin_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let mut out = Vec::new();
            for user in services.store.list_users()? {
                for token in services.store.list_user_access_tokens(user.id)? {
                    out.push(to_token_view(&user, token));
                }
            }
            Ok(out)
        })
    }

    fn admin_revoke_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.revoke_access_token(&id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "ACCESS_TOKEN_REVOKE".into(),
                target: Some(id),
                ..Default::default()
            });
            Ok(())
        })
    }
}
