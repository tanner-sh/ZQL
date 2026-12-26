use super::*;
use crate::auth::AuthContext;
use axum::body::Bytes;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use std::collections::BTreeMap;
use std::str::FromStr;
use zql_core::RestoreConflictMode;
use zql_ops::{RestoreNativeOptions, RestoreStartRequest};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UploadQuery {
    filename: Option<String>,
    source_db_type: Option<String>,
    file_format: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonUpload {
    original_name: String,
    content_base64: String,
    source_db_type: Option<String>,
}

fn check_format(format: Option<&str>) -> ApiResult<()> {
    if let Some(f) = format.map(str::trim).filter(|s| !s.is_empty()) {
        let up = f.to_ascii_uppercase();
        if !matches!(
            up.as_str(),
            "SQL" | "PG_DUMP" | "PGDUMP" | "DUMP" | "ORACLE_DMP" | "DMP" | "MYSQL"
        ) {
            return Err(ZqlError::bad_request(ApiMsg::RestoreFormatUnsupported.text()).into());
        }
    }
    Ok(())
}

fn parse_conflict_mode(raw: Option<&str>) -> ApiResult<(RestoreConflictMode, String)> {
    let text = raw.unwrap_or("SAFE").trim().to_ascii_uppercase();
    if text == "FAIL" || text.is_empty() {
        return Ok((RestoreConflictMode::Safe, "SAFE".into()));
    }
    let parsed = RestoreConflictMode::from_str(&text)
        .map_err(|_| ZqlError::bad_request(ApiMsg::RestoreConflictModeUnsupported.text()))?;
    let label = match parsed {
        RestoreConflictMode::Safe => "SAFE",
        RestoreConflictMode::Append => "APPEND",
        RestoreConflictMode::Overwrite => "OVERWRITE",
    };
    Ok((parsed, label.into()))
}

pub(super) async fn post_restore_upload(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    check_format(q.file_format.as_deref())?;
    let (name, bytes, db) = if let Some(name) = q.filename {
        (name, body, q.source_db_type)
    } else {
        let req: JsonUpload = serde_json::from_slice(&body).map_err(|_| {
            ZqlError::bad_request(ApiMsg::RestoreUploadRequiresFilenameOrJson.text())
        })?;
        let raw = BASE64
            .decode(req.content_base64.trim())
            .map_err(|_| ZqlError::bad_request(ApiMsg::RestoreUploadInvalidBase64.text()))?;
        (req.original_name, Bytes::from(raw), req.source_db_type)
    };
    if name.trim().is_empty() || bytes.is_empty() {
        return Err(ZqlError::bad_request(ApiMsg::RestoreFileAndNameEmpty.text()).into());
    }
    let upload = state.services.ops.restore.register_upload(
        name.trim(),
        &bytes,
        db.as_deref(),
        ctx.user.as_ref().map(|u| u.id),
    )?;
    let mut value = json!(upload);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("filePath");
    }
    Ok((StatusCode::CREATED, Json(value)))
}

#[derive(Deserialize)]
struct SourceRef {
    kind: String,
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RestoreRequest {
    source: Option<SourceRef>,
    upload_id: Option<i64>,
    source_kind: Option<String>,
    source_id: Option<i64>,
    target_connection_id: i64,
    source_db_type: Option<String>,
    file_format: Option<String>,
    conflict_mode: Option<String>,
    namespace_mapping: Option<BTreeMap<String, String>>,
    production_confirmation: Option<String>,
    plan_token: Option<String>,
    tool_path: Option<String>,
    extra_args: Option<String>,
    native_connect_name: Option<String>,
    schema_name: Option<String>,
    #[serde(default)]
    use_native_tool: bool,
    #[serde(default)]
    unscoped_mutation_confirmed: bool,
}

fn format_requires_native_tool(file_format: Option<&str>, source_name: Option<&str>) -> bool {
    if let Some(f) = file_format.map(str::trim).filter(|s| !s.is_empty()) {
        let up = f.to_ascii_uppercase();
        if matches!(
            up.as_str(),
            "PG_DUMP" | "PGDUMP" | "DUMP" | "ORACLE_DMP" | "DMP" | "MYSQL"
        ) {
            return true;
        }
    }
    if let Some(name) = source_name {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".dmp")
            || lower.ends_with(".dump")
            || lower.ends_with(".pgdump")
            || lower.ends_with(".custom")
        {
            return true;
        }
    }
    false
}

fn validate_restore_schema_name(raw: Option<&str>) -> ApiResult<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > 128
        || trimmed.starts_with('-')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '#' | '.'))
    {
        return Err(ZqlError::bad_request(ApiMsg::RestoreInvalidSchemaName.text()).into());
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_native_connect_name(
    raw: Option<&str>,
    target: &zql_core::ConnectionProfile,
) -> ApiResult<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > 256
        || trimmed.starts_with('-')
        || trimmed.bytes().any(|b| {
            b.is_ascii_control() || b.is_ascii_whitespace() || b"\"'@=();&|`$<>".contains(&b)
        })
    {
        return Err(ZqlError::bad_request(ApiMsg::RestoreInvalidNativeConnectName.text()).into());
    }
    // If nativeConnectName embeds a host/port (EZConnect `//host[:port]/svc` or `host:port/svc`),
    // enforce that its host and port exactly match the target connection's `jdbc_url` so an
    // attacker cannot redirect `imp` to an arbitrary host to exfiltrate stored Oracle credentials.
    if trimmed.contains('/') || trimmed.contains(':') {
        let without_slashes = trimmed.strip_prefix("//").unwrap_or(trimmed);
        let host_port = without_slashes.split('/').next().unwrap_or("");
        let (nc_host, nc_port) = if let Some(rest) = host_port.strip_prefix('[') {
            let Some((addr, tail)) = rest.split_once(']') else {
                return Err(
                    ZqlError::bad_request(ApiMsg::RestoreInvalidNativeConnectName.text()).into(),
                );
            };
            let port = if tail.is_empty() {
                None
            } else {
                let Some(p) = tail.strip_prefix(':').and_then(|s| s.parse::<u16>().ok()) else {
                    return Err(ZqlError::bad_request(
                        ApiMsg::RestoreInvalidNativeConnectName.text(),
                    )
                    .into());
                };
                Some(p)
            };
            (addr, port)
        } else if let Some((h, p)) = host_port.split_once(':') {
            let port = p.parse::<u16>().map_err(|_| {
                ZqlError::bad_request(ApiMsg::RestoreInvalidNativeConnectName.text())
            })?;
            (h, Some(port))
        } else {
            (host_port, None)
        };
        if nc_host.is_empty() {
            return Err(
                ZqlError::bad_request(ApiMsg::RestoreInvalidNativeConnectName.text()).into(),
            );
        }
        let target_ep = zql_engine::drivers::parse_endpoint(target.db_type, &target.jdbc_url)
            .ok_or_else(|| ZqlError::bad_request(ApiMsg::RestoreNativeConnectMismatch.text()))?;
        let host_matches = nc_host.eq_ignore_ascii_case(&target_ep.host);
        let port_matches = nc_port.is_none_or(|p| p == target_ep.port);
        if !host_matches || !port_matches {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                ApiMsg::RestoreNativeConnectMismatch.text(),
            )
            .into());
        }
    }
    Ok(Some(trimmed.to_string()))
}

impl RestoreRequest {
    fn native_options(&self) -> RestoreNativeOptions {
        RestoreNativeOptions {
            file_format: self.file_format.clone(),
            tool_path: None,
            extra_args: None,
            native_connect_name: self
                .native_connect_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            schema_name: self
                .schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            use_native_tool: self.use_native_tool,
        }
    }

    async fn resolve(
        &self,
        state: &ServerState,
        ctx: &AuthContext,
    ) -> ApiResult<(
        RestoreStartRequest,
        RestoreConflictMode,
        String,
        Option<zql_ops::backup::BackupFile>,
    )> {
        let store = &state.services.store;
        ctx.require_authenticated()?;
        ctx.require_permissions(
            store,
            self.target_connection_id,
            &[Perm::BackupRestore, Perm::Ddl, Perm::DataWrite],
        )?;
        check_format(self.file_format.as_deref())?;
        if self.tool_path.is_some() || self.extra_args.is_some() {
            return Err(ZqlError::bad_request(ApiMsg::RemoteRestoreNoLocalToolPath.text()).into());
        }
        let normalized_schema = validate_restore_schema_name(self.schema_name.as_deref())?;
        let explicit_native = self.use_native_tool
            || format_requires_native_tool(self.file_format.as_deref(), None)
            || self
                .native_connect_name
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        if explicit_native {
            ctx.require_non_pat()?;
            ctx.require_admin()?;
        }
        let (conflict_enum, mode) = parse_conflict_mode(self.conflict_mode.as_deref())?;
        let (kind, id) = match (
            &self.source,
            self.upload_id,
            &self.source_kind,
            self.source_id,
        ) {
            (Some(src), None, None, None) => (src.kind.as_str(), src.id),
            (None, Some(id), None, None) => ("UPLOAD", id),
            (None, None, Some(kind), Some(id)) => (kind.as_str(), id),
            _ => {
                return Err(
                    ZqlError::bad_request(ApiMsg::RestoreSingleSourceRequired.text()).into(),
                );
            }
        };
        let owner = ctx.user.as_ref().map(|u| u.id);
        let materialized = None;
        let (kind, name, path, expected) = match kind.to_ascii_uppercase().as_str() {
            "UPLOAD" => {
                let file = store.get_restore_upload(id)?;
                if file.owner_user_id != owner {
                    return Err(ZqlError::forbidden(
                        ErrorCode::RestoreUploadNotOwned,
                        ApiMsg::RestoreFileBelongsToOtherUser.text(),
                    )
                    .into());
                }
                if chrono::DateTime::parse_from_rfc3339(&file.expires_at)
                    .map_or(true, |d| d <= Utc::now())
                {
                    return Err(ZqlError::bad_request(ApiMsg::RestoreUploadExpired.text()).into());
                }
                (
                    "UPLOAD",
                    file.original_name,
                    file.file_path,
                    Some(file.checksum_sha256),
                )
            }
            "HISTORY" | "BACKUP_HISTORY" => {
                let file = store.get_backup_history(id)?;
                ctx.require_permissions(store, file.connection_id, &[Perm::BackupRestore])?;
                if file.status != "SUCCESS" {
                    return Err(
                        ZqlError::bad_request(ApiMsg::RestoreHistorySuccessOnly.text()).into(),
                    );
                }
                let cached_path = state
                    .services
                    .ops
                    .restore
                    .materialize_history_cached(&file)
                    .await?;
                let ext = cached_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("sql");
                let name = format!("backup-{}.{ext}", file.id);
                let path = cached_path.display().to_string();
                ("HISTORY", name, path, file.checksum_sha256)
            }
            _ => {
                return Err(ZqlError::bad_request(
                    ApiMsg::RestoreSourceMustBeUploadOrHistory.text(),
                )
                .into());
            }
        };
        let root = store
            .home()
            .backups_dir()
            .canonicalize()
            .map_err(|_| ZqlError::bad_request(ApiMsg::BackupDirNotFound.text()))?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| ZqlError::bad_request(ApiMsg::RestoreFileNotFound.text()))?;
        if !path.starts_with(root) || !path.is_file() {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                ApiMsg::RestoreFileOutOfScope.text(),
            )
            .into());
        }
        let path_for_hash = path.clone();
        let locale = zql_core::i18n::current_locale();
        let (checksum, _) = tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                zql_ops::sql_file::compute_file_checksum_and_charset(&path_for_hash)
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Restore checksum task failed: {e}")))??;
        if expected.is_some_and(|e| !e.eq_ignore_ascii_case(&checksum)) {
            return Err(ZqlError::bad_request(ApiMsg::RestoreFileChecksumFailed.text()).into());
        }
        let request = RestoreStartRequest {
            source_kind: kind.into(),
            source_id: id,
            source_name: name,
            source_file_path: path.display().to_string(),
            target_connection_id: self.target_connection_id,
            conflict_mode: mode,
            namespace_mapping: self
                .namespace_mapping
                .as_ref()
                .map(|m| json!(m).to_string()),
            production_confirmation: None,
            actor: Some(ctx.actor.clone()),
        };
        let target = store.get_connection(self.target_connection_id)?;
        if !explicit_native
            && format_requires_native_tool(self.file_format.as_deref(), Some(&request.source_name))
        {
            ctx.require_non_pat()?;
            ctx.require_admin()?;
        }
        let normalized_native_connect =
            validate_native_connect_name(self.native_connect_name.as_deref(), &target)?;
        let binding = json!([
            request.source_kind,
            request.source_id,
            request.target_connection_id,
            request.actor,
            request.namespace_mapping,
            request.conflict_mode,
            owner,
            checksum,
            self.source_db_type,
            self.file_format,
            self.use_native_tool,
            normalized_native_connect,
            normalized_schema,
            target.updated_at,
            target.jdbc_url
        ]);
        Ok((
            request,
            conflict_enum,
            format!("{:x}", Sha256::digest(binding.to_string())),
            materialized,
        ))
    }
}

pub(super) async fn post_restore_preflight(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<RestoreRequest>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let (request, conflict_enum, binding, _file) = req.resolve(&state, &ctx).await?;
    let preflight = state
        .services
        .ops
        .restore
        .preflight_inspect(
            std::path::Path::new(&request.source_file_path),
            request.target_connection_id,
            req.source_db_type.as_deref(),
            req.file_format.as_deref(),
            request.namespace_mapping.as_deref(),
            Some(conflict_enum),
        )
        .await?;
    if preflight.valid {
        let now = Utc::now().timestamp();
        let mut plans = state.restore_plans.lock().await;
        plans.retain(|_, (expiry, _)| *expiry > now);
        if plans.len() >= 1024 {
            return Err(ZqlError::conflict(
                ErrorCode::RestoreQueueFull,
                ApiMsg::RestoreQueueTooManyPlans.text(),
            )
            .into());
        }
        plans.insert(preflight.plan_token.clone(), (now + 600, binding));
    }
    Ok(Json(json!(preflight)))
}

fn public_job(job: &zql_store::RestoreJobRecord) -> Value {
    let mut value = json!(job);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("sourceFilePath");
    }
    value
}

pub(super) async fn post_restore_start(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<RestoreRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    let (mut request, _conflict_enum, binding, file) = req.resolve(&state, &ctx).await?;
    let native_opts = req.native_options();
    request.production_confirmation = req
        .production_confirmation
        .or_else(|| extract_production_confirmation(&headers));
    let token = req.plan_token.as_deref().unwrap_or_default();
    {
        let mut plans = state.restore_plans.lock().await;
        if !plans
            .get(token)
            .is_some_and(|(expiry, key)| *expiry > Utc::now().timestamp() && *key == binding)
        {
            return Err(ZqlError::conflict(
                ErrorCode::RestoreConfirmationRequired,
                ApiMsg::RestorePreflightInvalidOrExpired.text(),
            )
            .into());
        }
        let target = state
            .services
            .store
            .get_connection(request.target_connection_id)?;
        ExecutionGuard::check_execution(
            &target,
            StatementKind::Ddl,
            request.production_confirmation.as_deref(),
            &[],
            false,
        )?;
        plans.remove(token);
    }
    let job = state
        .services
        .ops
        .restore
        .submit_with_options(&request, req.unscoped_mutation_confirmed, native_opts, file)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(public_job(&job))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RestoreList {
    connection_id: Option<i64>,
    page: Option<usize>,
    page_size: Option<usize>,
    limit: Option<usize>,
}

pub(super) async fn get_restore_jobs(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<RestoreList>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let page = q.page.unwrap_or(0);
    let size = q.page_size.or(q.limit).unwrap_or(100).clamp(1, 1000);
    let mut items: Vec<_> = state
        .services
        .store
        .list_restore_jobs(1000)?
        .iter()
        .filter(|job| {
            q.connection_id
                .is_none_or(|id| id == job.target_connection_id)
                && ctx.has_permissions(
                    &state.services.store,
                    job.target_connection_id,
                    &[Perm::BackupRestore],
                )
        })
        .skip(page.saturating_mul(size))
        .take(size + 1)
        .map(public_job)
        .collect();
    let more = items.len() > size;
    items.truncate(size);
    Ok(Json(
        json!({"items":items,"page":page,"pageSize":size,"hasMore":more}),
    ))
}

pub(super) async fn get_restore_job(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let job = state.services.store.get_restore_job(id)?;
    ctx.require_permissions(
        &state.services.store,
        job.target_connection_id,
        &[Perm::BackupRestore],
    )?;
    Ok(Json(public_job(&job)))
}

pub(super) async fn cancel_restore(
    State(s): State<ServerState>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&s, &h, true)?;
    ctx.require_authenticated()?;
    let job = s.services.store.get_restore_job(id)?;
    ctx.require_permissions(
        &s.services.store,
        job.target_connection_id,
        &[Perm::BackupRestore],
    )?;
    if job.actor != ctx.actor {
        ctx.require_admin()?;
    }
    let updated = s.services.ops.restore.cancel_restore_job(id).await?;
    Ok(Json(public_job(&updated)))
}
