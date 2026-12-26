use crate::backup::BackupFile;
use crate::coordinator::{BackgroundTaskCoordinator, OperationGuard, OperationKind};
use crate::i18n::backup_restore as i18n;
use crate::i18n::backup_restore::BackupRestoreMsg;
use crate::native_tools::{
    MAX_NATIVE_STDERR_BYTES, NativeToolKind, NativeToolLocator, OracleParfile, finish_stderr_drain,
    open_native_ssh_tunnel, parse_and_validate_extra_args, redact_secrets,
    spawn_bounded_stderr_drain, validate_native_positional_arg, validate_oracle_parfile_token,
};
use crate::sql_file::{StreamingSqlFileReader, compute_file_checksum_and_charset};
use crate::storage::BackupStorageRegistry;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;
use zql_core::{
    DbType, ErrorCode, ExecutionGuard, RestoreConflictMode, StatementKind, ZqlError, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_engine::{EngineHub, sanitize_jdbc_url_for_display};
use zql_store::{BackupHistoryRecord, NewAuditEvent, RestoreJobRecord, RestoreUploadRecord, Store};

pub const RESTORE_CACHE_DIR_NAME: &str = ".restore-cache";
pub const RESTORE_CACHE_TTL_SECS: u64 = 1800;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreflightResponse {
    pub valid: bool,
    pub plan_token: String,
    pub file_format: String,
    pub source_db_type: Option<String>,
    pub target_db_type: String,
    pub statement_count: usize,
    pub ddl_commits_implicitly: bool,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub target_tables: Vec<String>,
    #[serde(default)]
    pub conflicting_tables: Vec<String>,
    #[serde(default)]
    pub requires_native_tool: bool,
    #[serde(default)]
    pub native_tool: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RestoreStartRequest {
    pub source_kind: String, // UPLOAD | BACKUP_HISTORY
    pub source_id: i64,
    pub source_name: String,
    pub source_file_path: String,
    pub target_connection_id: i64,
    pub conflict_mode: String,
    pub namespace_mapping: Option<String>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct RestoreNativeOptions {
    pub file_format: Option<String>,
    pub tool_path: Option<String>,
    pub extra_args: Option<String>,
    pub native_connect_name: Option<String>,
    pub schema_name: Option<String>,
    #[serde(default)]
    pub use_native_tool: bool,
}

pub struct RestoreService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
    native_tools: Arc<NativeToolLocator>,
}

impl RestoreService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        dialects: Arc<DialectRegistry>,
        coordinator: Arc<BackgroundTaskCoordinator>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects,
            coordinator,
            native_tools: Arc::new(NativeToolLocator::default()),
        }
    }

    pub fn with_native_tools(mut self, native_tools: Arc<NativeToolLocator>) -> Self {
        self.native_tools = native_tools;
        self
    }

    pub fn restore_cache_dir(&self) -> PathBuf {
        self.store.home().backups_dir().join(RESTORE_CACHE_DIR_NAME)
    }

    /// Download a remote backup history artifact into `<home>/backups/.restore-cache/` once and
    /// reuse it across preflight + start until execution finishes or the cache TTL expires.
    pub async fn materialize_history_cached(
        &self,
        history: &BackupHistoryRecord,
    ) -> ZqlResult<PathBuf> {
        let backups_root = self.store.home().backups_dir();
        if let Some(lp) = history
            .file_path
            .as_deref()
            .or(history.staging_file_path.as_deref())
        {
            let path = std::fs::canonicalize(lp).map_err(|_| {
                ZqlError::not_found(
                    ErrorCode::ArtifactFileMissing,
                    BackupRestoreMsg::BackupFileMissing.text(),
                )
            })?;
            if !path.is_file()
                || !path.starts_with(backups_root.canonicalize().unwrap_or(backups_root))
            {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    BackupRestoreMsg::BackupFileOutOfScope.text(),
                ));
            }
            return Ok(path);
        }

        let (Some(sp_id), Some(rp)) = (history.storage_profile_id, history.remote_path.as_deref())
        else {
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::BackupHistoryNoFile.text(),
            ));
        };

        let cache_dir = self.restore_cache_dir();
        std::fs::create_dir_all(&cache_dir)
            .map_err(|e| ZqlError::internal(i18n::format_restore_create_cache_dir_failed(e)))?;
        let _ = self.cleanup_restore_cache(std::time::Duration::from_secs(RESTORE_CACHE_TTL_SECS));

        let ext = Path::new(rp)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "sql" | "dump" | "dmp" | "tar"
                )
            })
            .unwrap_or("sql");
        let digest_tag: String = history
            .checksum_sha256
            .as_deref()
            .unwrap_or("nocsum")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(12)
            .collect();
        let cached_path = cache_dir.join(format!("history_{}_{}.{ext}", history.id, digest_tag));

        if let Ok(meta) = std::fs::metadata(&cached_path)
            && meta.is_file()
        {
            let fresh = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age.as_secs() < RESTORE_CACHE_TTL_SECS);
            let size_ok = history
                .file_size
                .map(|exp| u64::try_from(exp).is_ok_and(|u| u == meta.len()))
                .unwrap_or(true);
            if fresh && size_ok {
                return Ok(cached_path);
            }
            let _ = std::fs::remove_file(&cached_path);
        }

        let storage = BackupStorageRegistry::for_profile(
            self.store.get_storage_profile(sp_id)?,
            self.store.get_storage_profile_secrets(sp_id)?,
        )?;
        let part_path = cache_dir.join(format!(".history_{}_{}.part", history.id, Uuid::new_v4()));
        if let Err(err) = storage.download(rp, &part_path).await {
            let _ = std::fs::remove_file(&part_path);
            return Err(err);
        }
        if let Err(e) = std::fs::rename(&part_path, &cached_path) {
            let _ = std::fs::remove_file(&part_path);
            return Err(ZqlError::internal(
                i18n::format_restore_publish_cache_failed(e),
            ));
        }
        Ok(cached_path)
    }

    /// Remove cached remote restore downloads older than `max_age` (pass `Duration::ZERO` to purge all).
    pub fn cleanup_restore_cache(&self, max_age: std::time::Duration) -> usize {
        let dir = self.restore_cache_dir();
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let mut removed = 0usize;
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let expired = max_age.is_zero()
                || meta
                    .modified()
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age >= max_age);
            if expired && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    fn cleanup_cache_file_if_owned(&self, file_path: &str) {
        let cache_dir = self.restore_cache_dir();
        let Ok(cache_canon) = std::fs::canonicalize(&cache_dir) else {
            return;
        };
        let Ok(file_canon) = std::fs::canonicalize(file_path) else {
            return;
        };
        if file_canon.starts_with(&cache_canon) && file_canon.is_file() {
            let _ = std::fs::remove_file(&file_canon);
        }
    }

    /// Register an uploaded restore file on disk with a 24-hour TTL and SHA-256 digest.
    pub fn register_upload(
        &self,
        original_name: &str,
        bytes: &[u8],
        source_db_type: Option<&str>,
        owner_user_id: Option<i64>,
    ) -> ZqlResult<RestoreUploadRecord> {
        let dir = self.store.home().backups_dir().join("restore-uploads");
        std::fs::create_dir_all(&dir)
            .map_err(|e| ZqlError::internal(i18n::format_restore_create_upload_dir_failed(e)))?;
        let dest = dir.join(format!(
            "{}_{}",
            Uuid::new_v4(),
            sanitize_name(original_name)
        ));
        std::fs::write(&dest, bytes)
            .map_err(|e| ZqlError::internal(i18n::format_restore_save_upload_failed(e)))?;
        let file_format = detect_restore_file_format(&dest, None);
        let checksum = format!("{:x}", Sha256::digest(bytes));
        let now = Utc::now();
        let rec = RestoreUploadRecord {
            id: 0,
            original_name: original_name.to_string(),
            file_path: dest.display().to_string(),
            file_size: bytes.len() as i64,
            checksum_sha256: checksum,
            file_format,
            source_db_type: source_db_type.map(Into::into),
            owner_user_id,
            created_at: now.to_rfc3339(),
            expires_at: (now + Duration::hours(24)).to_rfc3339(),
        };
        self.store.insert_restore_upload(&rec)
    }

    /// Synchronous streaming preflight check: detects `.sql` / `.dump` / `.dmp` format,
    /// counts statements and target tables without loading multi-GB files into RAM,
    /// and warns when target dialect commits DDL implicitly.
    pub fn preflight(
        &self,
        source_file_path: &Path,
        target_connection_id: i64,
        source_db_type: Option<&str>,
    ) -> ZqlResult<RestorePreflightResponse> {
        self.preflight_static(
            source_file_path,
            target_connection_id,
            source_db_type,
            None,
            None,
            false,
        )
        .map(|(response, _)| response)
    }

    /// Full async preflight check: parses target tables (applying optional namespace mapping),
    /// queries target DB for existing conflicting tables, and emits conflict-mode advisories.
    pub async fn preflight_inspect(
        &self,
        source_file_path: &Path,
        target_connection_id: i64,
        source_db_type: Option<&str>,
        file_format: Option<&str>,
        namespace_mapping: Option<&str>,
        conflict_mode: Option<RestoreConflictMode>,
    ) -> ZqlResult<RestorePreflightResponse> {
        let (mut resp, tables) = self.preflight_static(
            source_file_path,
            target_connection_id,
            source_db_type,
            file_format,
            namespace_mapping,
            conflict_mode == Some(RestoreConflictMode::Overwrite),
        )?;
        if resp.file_format == "MYSQL" && conflict_mode == Some(RestoreConflictMode::Append) {
            return Err(mysql_append_error());
        }
        if !tables.is_empty() {
            let profile = self.store.get_connection(target_connection_id)?;
            let pooled = self.engine.pools.borrow(target_connection_id).await?;
            let conflicts: Vec<_> =
                conflicting_tables(pooled.session().as_ref(), profile.db_type, tables)
                    .await?
                    .into_iter()
                    .map(|table| table.display)
                    .collect();
            if !conflicts.is_empty() {
                let mode = conflict_mode.unwrap_or(RestoreConflictMode::Safe);
                match mode {
                    RestoreConflictMode::Safe => resp.warnings.push(
                        i18n::format_restore_conflict_safe(conflicts.len(), &conflicts),
                    ),
                    RestoreConflictMode::Append => resp.warnings.push(
                        i18n::format_restore_conflict_append(conflicts.len(), &conflicts),
                    ),
                    RestoreConflictMode::Overwrite => resp.warnings.push(
                        i18n::format_restore_conflict_overwrite(conflicts.len(), &conflicts),
                    ),
                }
                resp.conflicting_tables = conflicts;
            }
        }
        Ok(resp)
    }

    fn preflight_static(
        &self,
        source_file_path: &Path,
        target_connection_id: i64,
        source_db_type: Option<&str>,
        explicit_format: Option<&str>,
        namespace_mapping: Option<&str>,
        overwrite: bool,
    ) -> ZqlResult<(RestorePreflightResponse, Vec<RestoreTable>)> {
        let profile = self.store.get_connection(target_connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let format = detect_restore_file_format(source_file_path, explicit_format);
        let mut warnings = Vec::new();
        let implicit_ddl = dialect.ddl_commits_implicitly();

        if let Some(src) = source_db_type
            && !src.eq_ignore_ascii_case(profile.db_type.code())
        {
            warnings.push(i18n::format_restore_cross_db_warning(
                src,
                profile.db_type.code(),
            ));
        }

        if format == "PG_DUMP" || format == "ORACLE_DMP" {
            let meta = std::fs::metadata(source_file_path)
                .map_err(|e| ZqlError::bad_request(i18n::format_restore_file_access_failed(e)))?;
            let (native_tool, expected_db_ok) = if format == "PG_DUMP" {
                (
                    "pg_restore",
                    zql_engine::uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url),
                )
            } else {
                ("imp", profile.db_type.is_oracle_family())
            };
            if !expected_db_ok {
                warnings.push(i18n::format_restore_native_tool_mismatch(
                    &format,
                    native_tool,
                    profile.db_type.label(),
                ));
            }
            if format == "PG_DUMP" && !file_starts_with(source_file_path, b"PGDMP") {
                warnings.push(BackupRestoreMsg::RestorePgDumpHeaderMissing.text().into());
            }
            return Ok((
                RestorePreflightResponse {
                    valid: meta.len() > 0 && expected_db_ok,
                    plan_token: Uuid::new_v4().to_string(),
                    file_format: format,
                    source_db_type: source_db_type.map(Into::into),
                    target_db_type: profile.db_type.code().into(),
                    statement_count: 0,
                    ddl_commits_implicitly: implicit_ddl,
                    warnings,
                    target_tables: Vec::new(),
                    conflicting_tables: Vec::new(),
                    requires_native_tool: true,
                    native_tool: Some(native_tool.into()),
                },
                Vec::new(),
            ));
        }

        let ns_map = parse_namespace_mapping(namespace_mapping);
        let (statement_count, tables) = extract_sql_target_tables(
            source_file_path,
            profile.db_type,
            dialect.as_ref(),
            &ns_map,
            overwrite,
        )?;
        let target_tables = tables.iter().map(|table| table.display.clone()).collect();

        if !dialect.supports_transactions() {
            warnings.push(i18n::format_restore_no_transactions_warning(
                profile.db_type.label(),
            ));
        } else if implicit_ddl {
            warnings.push(i18n::format_restore_implicit_ddl_warning(
                profile.db_type.label(),
            ));
        }

        Ok((
            RestorePreflightResponse {
                valid: statement_count > 0,
                plan_token: Uuid::new_v4().to_string(),
                file_format: format.clone(),
                source_db_type: source_db_type.map(Into::into),
                target_db_type: profile.db_type.code().into(),
                statement_count,
                ddl_commits_implicitly: implicit_ddl,
                warnings,
                target_tables,
                conflicting_tables: Vec::new(),
                requires_native_tool: format == "MYSQL",
                native_tool: (format == "MYSQL").then(|| "mysql".to_owned()),
            },
            tables,
        ))
    }

    /// Stream-execute a SQL (or auto-detected native `.dump`/`.dmp`) restore job with safety gates,
    /// namespace mapping, transaction wrapping, RAII coordinator guard, cancellation, and audit.
    pub async fn execute_restore(&self, req: &RestoreStartRequest) -> ZqlResult<RestoreJobRecord> {
        self.execute_confirmed_restore(req, false).await
    }

    pub async fn execute_confirmed_restore(
        &self,
        req: &RestoreStartRequest,
        unscoped_confirmed: bool,
    ) -> ZqlResult<RestoreJobRecord> {
        self.execute_restore_with_options(req, unscoped_confirmed, &RestoreNativeOptions::default())
            .await
    }

    pub async fn execute_restore_with_options(
        &self,
        req: &RestoreStartRequest,
        unscoped_confirmed: bool,
        native: &RestoreNativeOptions,
    ) -> ZqlResult<RestoreJobRecord> {
        let (job, guard, profile, preflight_tables) =
            self.prepare(req, unscoped_confirmed, native).await?;
        self.run_prepared(job, guard, None, native.clone(), profile, preflight_tables)
            .await
    }

    pub async fn submit(
        self: &Arc<Self>,
        req: &RestoreStartRequest,
        unscoped_confirmed: bool,
        file: Option<BackupFile>,
    ) -> ZqlResult<RestoreJobRecord> {
        self.submit_with_options(
            req,
            unscoped_confirmed,
            RestoreNativeOptions::default(),
            file,
        )
        .await
    }

    pub async fn submit_with_options(
        self: &Arc<Self>,
        req: &RestoreStartRequest,
        unscoped_confirmed: bool,
        native: RestoreNativeOptions,
        file: Option<BackupFile>,
    ) -> ZqlResult<RestoreJobRecord> {
        let (job, guard, profile, preflight_tables) =
            self.prepare(req, unscoped_confirmed, &native).await?;
        let service = self.clone();
        let pending = job.clone();
        crate::i18n::spawn_with_current_locale(async move {
            let _ = service
                .run_prepared(pending, guard, file, native, profile, preflight_tables)
                .await;
        });
        Ok(job)
    }

    /// Persist a cancellation request (`CANCELLING` / `cancel_requested = 1` without overriding an
    /// in-flight `COMMITTING` phase) and signal the coordinator token (R-19 / P-08).
    pub async fn cancel_restore_job(&self, id: i64) -> ZqlResult<RestoreJobRecord> {
        let updated = self.store.request_restore_job_cancel(id)?;
        let _ = self.coordinator.cancel(&format!("restore:{id}")).await;
        Ok(updated)
    }

    async fn prepare(
        &self,
        req: &RestoreStartRequest,
        unscoped_confirmed: bool,
        native: &RestoreNativeOptions,
    ) -> ZqlResult<(
        RestoreJobRecord,
        OperationGuard,
        zql_core::ConnectionProfile,
        Option<Vec<RestoreTable>>,
    )> {
        let profile = self.store.get_connection(req.target_connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let path_owned = PathBuf::from(&req.source_file_path);
        let file_size = tokio::fs::metadata(&path_owned)
            .await
            .map_err(|e| ZqlError::bad_request(i18n::format_restore_file_access_failed(e)))?
            .len();
        let file_format = detect_restore_file_format(&path_owned, native.file_format.as_deref());
        let is_binary_native = matches!(file_format.as_str(), "PG_DUMP" | "ORACLE_DMP");
        let use_native = is_binary_native || native.use_native_tool || file_format == "MYSQL";
        let conflict_mode = parse_restore_conflict_mode(&req.conflict_mode);
        let ns_map = parse_namespace_mapping(req.namespace_mapping.as_deref());

        if use_native
            && profile.db_type.is_mysql_compatible()
            && conflict_mode == RestoreConflictMode::Append
        {
            return Err(mysql_append_error());
        }
        let scan_db_type = profile.db_type;
        let scan_jdbc_url = profile.jdbc_url.clone();
        let scan_ns_map = ns_map.clone();
        let collect_overwrite_tables =
            !use_native && conflict_mode == RestoreConflictMode::Overwrite;
        let dialects = self.dialects.clone();
        let locale = zql_core::i18n::current_locale();
        let (checksum, overwrite_tables) = tokio::task::spawn_blocking(
            move || -> ZqlResult<(String, Option<Vec<RestoreTable>>)> {
                zql_core::i18n::with_locale(locale, || {
                    if use_native {
                        let (checksum, _) = compute_file_checksum_and_charset(&path_owned)?;
                        return Ok((checksum, None));
                    }
                    let dialect = dialects.dialect_for(scan_db_type, &scan_jdbc_url);
                    let check_managed_tx = dialect.supports_transactions();
                    if unscoped_confirmed && !collect_overwrite_tables && !check_managed_tx {
                        let (checksum, _) = compute_file_checksum_and_charset(&path_owned)?;
                        return Ok((checksum, None));
                    }
                    scan_sql_restore_single_pass(
                        &path_owned,
                        scan_db_type,
                        dialect.as_ref(),
                        &scan_ns_map,
                        conflict_mode,
                        !unscoped_confirmed,
                        collect_overwrite_tables,
                        check_managed_tx,
                    )
                })
            },
        )
        .await
        .map_err(|e| ZqlError::internal(format!("Restore preflight task failed: {e}")))??;

        // Validate extra_args early if native tool will be invoked
        if use_native {
            let kind = resolve_native_restore_kind(&profile, &file_format)?;
            let _ = parse_and_validate_extra_args(kind, native.extra_args.as_deref())?;
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "RESTORE_START".into(),
            connection_id: Some(profile.id),
            target: Some(format!(
                "connection:{} restore:{}",
                profile.id, req.source_name
            )),
            detail: Some(format!(
                "format={file_format}, mode={}, bytes={file_size}, namespace_mappings={}",
                req.conflict_mode,
                ns_map.len()
            )),
            ..Default::default()
        });

        let started_at = Utc::now().to_rfc3339();
        let job = RestoreJobRecord {
            id: 0,
            source_kind: req.source_kind.clone(),
            source_id: req.source_id,
            source_name: req.source_name.clone(),
            source_file_path: req.source_file_path.clone(),
            source_checksum: Some(checksum),
            file_format,
            source_db_type: None,
            target_connection_id: profile.id,
            target_db_type: profile.db_type.code().into(),
            conflict_mode: req.conflict_mode.clone(),
            namespace_mapping: req.namespace_mapping.clone(),
            status: "RUNNING".into(),
            phase: Some("EXECUTING".into()),
            progress_current: 0,
            progress_total: file_size as i64,
            message: None,
            cancel_requested: false,
            actor: actor.into(),
            started_at: Some(started_at.clone()),
            finished_at: None,
            created_at: started_at,
        };
        let mut job = self.store.insert_restore_job(&job)?;
        let guard = self
            .coordinator
            .register_guarded(
                format!("restore:{}", job.id),
                OperationKind::Restore,
                Some(profile.id),
                i18n::format_restore_op_title(&req.source_name),
                file_size.max(1),
            )
            .await;
        match guard {
            Ok(guard) => Ok((job, guard, profile, overwrite_tables)),
            Err(err) => {
                job.status = "FAILED".into();
                job.message = Some(err.message.clone());
                job.finished_at = Some(Utc::now().to_rfc3339());
                self.store.finish_restore_job(&job)?;
                Err(err)
            }
        }
    }

    async fn run_prepared(
        &self,
        mut job: RestoreJobRecord,
        guard: OperationGuard,
        file: Option<BackupFile>,
        native: RestoreNativeOptions,
        profile: zql_core::ConnectionProfile,
        preflight_tables: Option<Vec<RestoreTable>>,
    ) -> ZqlResult<RestoreJobRecord> {
        let use_native = matches!(job.file_format.as_str(), "PG_DUMP" | "ORACLE_DMP" | "MYSQL")
            || native.use_native_tool;
        let result = if use_native {
            self.run_native_restore(&mut job, &guard, &native, &profile)
                .await
        } else {
            self.run_sql(&mut job, &guard, &profile, preflight_tables)
                .await
        };
        let source_path_for_cache = job.source_file_path.clone();
        drop(file);
        self.cleanup_cache_file_if_owned(&source_path_for_cache);

        if let Err(err) = &result
            && job.status != "UNKNOWN"
        {
            job.status = if guard.is_cancelled() {
                "CANCELLED"
            } else {
                "FAILED"
            }
            .into();
            job.message = Some(err.message.clone());
        }
        job.cancel_requested = job.cancel_requested || job.status == "CANCELLED";
        if job.status == "UNKNOWN" {
            job.phase = Some("UNKNOWN".into());
        } else {
            job.phase = Some("FINISHED".into());
        }
        job.finished_at = Some(Utc::now().to_rfc3339());
        self.engine
            .metadata
            .invalidate_connection(job.target_connection_id)
            .await;
        self.store.finish_restore_job(&job)?;
        guard.finish();
        let audit_action = if job.status == "UNKNOWN" {
            "RESTORE_COMMIT_UNKNOWN".to_string()
        } else {
            format!("RESTORE_{}", job.status)
        };
        let audit_detail = if job.status == "UNKNOWN" {
            format!("statements={}, reason=commit_unknown", job.progress_current)
        } else {
            format!("statements={}", job.progress_current)
        };
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: job.actor.clone(),
            action: audit_action,
            connection_id: Some(job.target_connection_id),
            target: Some(format!("restore:{}", job.id)),
            detail: Some(audit_detail),
            ..Default::default()
        });
        result?;
        if job.status == "CANCELLED" {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                BackupRestoreMsg::RestoreCancelled.text(),
            ));
        }
        Ok(job)
    }

    async fn run_native_restore(
        &self,
        job: &mut RestoreJobRecord,
        op_guard: &OperationGuard,
        native: &RestoreNativeOptions,
        profile: &zql_core::ConnectionProfile,
    ) -> ZqlResult<()> {
        let cancel = op_guard.cancel_token();
        self.engine.pools.ensure_current(profile)?;
        let kind = resolve_native_restore_kind(profile, &job.file_format)?;
        let extra_args = parse_and_validate_extra_args(kind, native.extra_args.as_deref())?;
        let bin = self
            .native_tools
            .resolve_or_err(kind, native.tool_path.as_deref())
            .await?;
        let ep =
            zql_engine::parse_endpoint(profile.db_type, &profile.jdbc_url).ok_or_else(|| {
                let safe_url = sanitize_jdbc_url_for_display(&profile.jdbc_url);
                ZqlError::bad_request(i18n::format_restore_parse_endpoint_failed(&safe_url))
            })?;
        let secrets = self.store.get_connection_secrets(profile.id)?;
        let password = secrets.password.clone().unwrap_or_default();
        let (eff_host, eff_port, _ssh_tunnel) =
            open_native_ssh_tunnel(profile, &secrets, &ep.host, ep.port).await?;

        let conflict_mode = parse_restore_conflict_mode(&job.conflict_mode);
        let ns_map = parse_namespace_mapping(job.namespace_mapping.as_deref());
        let source_path = Path::new(&job.source_file_path);

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.kill_on_drop(true);
        cmd.stderr(std::process::Stdio::piped());
        cmd.stdout(std::process::Stdio::null());

        let mut _oracle_parfile: Option<OracleParfile> = None;

        match kind {
            NativeToolKind::Mysql => {
                cmd.arg("-h")
                    .arg(&eff_host)
                    .arg("-P")
                    .arg(eff_port.to_string())
                    .arg("-u")
                    .arg(&profile.username);
                if !password.is_empty() {
                    cmd.env("MYSQL_PWD", &password);
                }
                if conflict_mode == RestoreConflictMode::Append {
                    return Err(mysql_append_error());
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                let db_name = native
                    .schema_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| ns_map.values().next().map(String::as_str))
                    .unwrap_or(&ep.database);
                if !db_name.is_empty() {
                    validate_native_positional_arg("schemaName", db_name)?;
                    // Terminate option parsing before positional database argument (P1-2)
                    cmd.arg("--").arg(db_name);
                }
                let in_file = std::fs::File::open(source_path)
                    .map_err(|e| ZqlError::bad_request(i18n::format_restore_open_sql_failed(e)))?;
                cmd.stdin(std::process::Stdio::from(in_file));
            }
            NativeToolKind::PgRestore => {
                cmd.arg("-h")
                    .arg(&eff_host)
                    .arg("-p")
                    .arg(eff_port.to_string())
                    .arg("-U")
                    .arg(&profile.username)
                    .arg("-d")
                    .arg(&ep.database)
                    .arg("--single-transaction")
                    .arg("--exit-on-error");
                if !password.is_empty() {
                    cmd.env("PGPASSWORD", &password);
                }
                match conflict_mode {
                    RestoreConflictMode::Append => {
                        cmd.arg("--data-only");
                    }
                    RestoreConflictMode::Overwrite => {
                        cmd.arg("--clean").arg("--if-exists");
                    }
                    RestoreConflictMode::Safe => {}
                }
                if let Some(schema) = native
                    .schema_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| ns_map.values().next().map(String::as_str))
                {
                    validate_native_positional_arg("schemaName", schema)?;
                    cmd.arg("--schema").arg(schema);
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                cmd.arg("--").arg(source_path);
            }
            NativeToolKind::OracleImp => {
                let connect_target = if _ssh_tunnel.is_some() {
                    format!("//{eff_host}:{eff_port}/{}", ep.database)
                } else {
                    native
                        .native_connect_name
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("//{eff_host}:{eff_port}/{}", ep.database))
                };
                let parfile = OracleParfile::create(
                    &self.store.home().backups_dir(),
                    &profile.username,
                    &password,
                    &connect_target,
                )?;
                cmd.arg(format!("parfile={}", parfile.path().display()));
                cmd.arg(format!("file={}", source_path.display()));
                match conflict_mode {
                    RestoreConflictMode::Append => {
                        cmd.arg("ignore=y");
                    }
                    RestoreConflictMode::Overwrite => {
                        cmd.arg("ignore=y").arg("destroy=y");
                    }
                    RestoreConflictMode::Safe => {
                        cmd.arg("ignore=n");
                    }
                }
                if ns_map.len() == 1
                    && let Some((from_u, to_u)) = ns_map.iter().next()
                {
                    validate_oracle_parfile_token("fromuser", from_u)?;
                    validate_oracle_parfile_token("touser", to_u)?;
                    cmd.arg(format!("fromuser={from_u}"))
                        .arg(format!("touser={to_u}"));
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                _oracle_parfile = Some(parfile);
            }
            _ => {
                return Err(ZqlError::bad_request(
                    i18n::format_restore_unsupported_native_tool(kind.display_name()),
                ));
            }
        }

        self.engine.pools.ensure_current(profile)?;
        let mut child = cmd.spawn().map_err(|e| {
            ZqlError::internal(i18n::format_restore_spawn_native_failed(
                kind.display_name(),
                e,
            ))
        })?;
        // Concurrently drain piped stderr to EOF so verbose output cannot deadlock the child (P1-5).
        let stderr_drain = spawn_bounded_stderr_drain(child.stderr.take(), MAX_NATIVE_STDERR_BYTES);

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                stderr_drain.abort();
                return Err(ZqlError::new(
                    409,
                    ErrorCode::SqlCancelled,
                    BackupRestoreMsg::RestoreNativeCancelled.text(),
                ));
            }
            res = tokio::time::timeout(std::time::Duration::from_secs(3600), child.wait()) => {
                match res {
                    Ok(Ok(st)) => st,
                    Ok(Err(e)) => {
                        stderr_drain.abort();
                        return Err(ZqlError::internal(i18n::format_restore_wait_native_failed(e)));
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        stderr_drain.abort();
                        return Err(ZqlError::new(
                            408,
                            ErrorCode::SqlTimeout,
                            BackupRestoreMsg::RestoreNativeTimeout.text(),
                        ));
                    }
                }
            }
        };

        let err_text = finish_stderr_drain(stderr_drain).await;
        if !status.success() {
            let secret_refs: Vec<&str> = [
                Some(password.as_str()),
                secrets.ssh_password.as_deref(),
                secrets.ssh_passphrase.as_deref(),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
            let detail = redact_secrets(err_text.trim(), &secret_refs);
            return Err(ZqlError::internal(i18n::format_restore_native_exit_failed(
                kind.display_name(),
                status.code(),
                &detail,
            )));
        }

        job.status = "SUCCESS".into();
        job.progress_current = job.progress_total.max(1);
        job.message = Some(i18n::format_restore_native_success(kind.display_name()));
        op_guard
            .update_progress(
                Some("FINISHED"),
                job.progress_total.max(1) as u64,
                Some(job.progress_total.max(1) as u64),
            )
            .await;
        Ok(())
    }

    async fn run_sql(
        &self,
        req: &mut RestoreJobRecord,
        op_guard: &OperationGuard,
        profile: &zql_core::ConnectionProfile,
        preflight_tables: Option<Vec<RestoreTable>>,
    ) -> ZqlResult<()> {
        let cancel = op_guard.cancel_token();
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let file_size = req.progress_total as u64;
        let path = Path::new(&req.source_file_path);
        let ns_map = parse_namespace_mapping(req.namespace_mapping.as_deref());
        let is_legacy_skip = req.conflict_mode.eq_ignore_ascii_case("SKIP");
        let conflict_mode = parse_restore_conflict_mode(&req.conflict_mode);
        let (session, _tunnel) = self.engine.pools.open_dedicated_for(profile).await?;

        // If mapping targets a single explicit destination schema, activate it when supported
        let target_schema = if ns_map.len() == 1 {
            ns_map.values().next().map(String::as_str)
        } else {
            None
        };
        if let Some(target_ns) = target_schema {
            session.activate_namespace(target_ns).await?;
        }

        // In Overwrite mode, discover existing conflicting tables upfront so we can drop them
        let mut overwrite_drops: Vec<String> = Vec::new();
        if conflict_mode == RestoreConflictMode::Overwrite {
            // Double-check read-only guard before dropping any tables
            ExecutionGuard::check_readonly(profile, StatementKind::Ddl)?;
            let tables = match preflight_tables {
                Some(t) => t,
                None => {
                    let (_, t) = extract_sql_target_tables(
                        path,
                        profile.db_type,
                        dialect.as_ref(),
                        &ns_map,
                        true,
                    )?;
                    t
                }
            };
            for table in conflicting_tables(session.as_ref(), profile.db_type, tables)
                .await?
                .into_iter()
                .rev()
            {
                // 只有确实会重建的表才可预删。仅含 INSERT 的脚本不能触发删表。
                if table.create {
                    overwrite_drops
                        .push(dialect.drop_table_sql(table.schema.as_deref(), &table.name));
                }
            }
        }

        // Wrap in a transaction whenever supported; for dialects whose DDL commits implicitly
        // (MySQL/MariaDB/Oracle/DM), still wrap pure-DML and APPEND restores so failures roll back
        // atomically (P-06).
        let use_tx = should_use_restore_transaction(
            dialect.as_ref(),
            path,
            profile.db_type,
            &ns_map,
            conflict_mode,
            &overwrite_drops,
        )?;
        if use_tx {
            session.begin_transaction().await?;
        }

        let mut failure_msg: Option<String> = None;
        let mut drops_done = 0usize;
        for drop_sql in &overwrite_drops {
            if cancel.is_cancelled() {
                failure_msg = Some(BackupRestoreMsg::RestoreSqlCancelled.text().into());
                break;
            }
            if let Err(err) = session
                .execute_update(drop_sql, &[], 300, cancel.clone())
                .await
            {
                failure_msg = Some(i18n::format_restore_overwrite_drop_failed(&err.message));
                break;
            }
            drops_done += 1;
        }

        let (mut reader, _) = StreamingSqlFileReader::open(path, profile.db_type, None)?;
        let mut done = 0usize;
        let mut skipped_ddl = 0usize;
        let mut total_seen = 0usize;

        while failure_msg.is_none() {
            let Some(stmt) = reader.next_statement()? else {
                break;
            };
            total_seen += 1;
            if cancel.is_cancelled() {
                failure_msg = Some(BackupRestoreMsg::RestoreSqlCancelled.text().into());
                break;
            }
            let effective_sql = apply_namespace_mapping(&stmt.sql, &ns_map);
            if conflict_mode == RestoreConflictMode::Append
                && is_skippable_append_ddl(&effective_sql)
            {
                skipped_ddl += 1;
                continue;
            }
            // Defense-in-depth: prevent embedded transaction control from breaking the managed
            // restore transaction even if the SQL file changed on disk after preflight.
            if use_tx {
                let plain_insert = try_extract_insert_target_lexically(
                    &effective_sql,
                    profile.db_type,
                    dialect.as_ref(),
                    target_schema,
                )
                .is_some()
                    && !contains_ascii_word_ignore_case(&effective_sql, b"COMMIT")
                    && !contains_ascii_word_ignore_case(&effective_sql, b"ROLLBACK")
                    && !contains_ascii_word_ignore_case(&effective_sql, b"BEGIN");
                if !plain_insert {
                    let parsed = zql_dialects::SqlClassifier::parse_statement(
                        &effective_sql,
                        profile.db_type,
                    );
                    if let Err(err) =
                        zql_engine::sql::validate_managed_parsed(&parsed, profile.db_type)
                    {
                        failure_msg = Some(i18n::format_restore_stmt_failed(
                            total_seen,
                            stmt.start_line,
                            &err.message,
                        ));
                        break;
                    }
                }
            }
            // Route row-returning statements (e.g. SELECT / SQLite PRAGMA) via execute_query (P2-8)
            let exec_res = if crate::statement_returns_rows(&effective_sql, profile.db_type) {
                session
                    .execute_query(&effective_sql, &[], 1, 300, cancel.clone())
                    .await
                    .map(|_| 0i64)
            } else {
                session
                    .execute_update(&effective_sql, &[], 300, cancel.clone())
                    .await
            };
            if let Err(err) = exec_res {
                if is_legacy_skip {
                    done += 1;
                    continue;
                }
                failure_msg = Some(i18n::format_restore_stmt_failed(
                    total_seen,
                    stmt.start_line,
                    &err.message,
                ));
                break;
            }
            done += 1;
            if done == 1 || done.is_multiple_of(100) {
                self.store.update_restore_progress(
                    req.id,
                    stmt.processed_bytes,
                    file_size as i64,
                )?;
            }
            op_guard
                .update_progress(
                    Some("EXECUTING"),
                    stmt.processed_bytes.max(0) as u64,
                    Some(file_size.max(1)),
                )
                .await;
        }

        if total_seen == 0 && failure_msg.is_none() {
            if use_tx && let Err(rb_err) = session.rollback_transaction().await {
                tracing::warn!(
                    job_id = req.id,
                    "Failed to roll back empty restore transaction: {}",
                    rb_err.message
                );
            }
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::RestoreNoExecutableSql.text(),
            ));
        }

        req.progress_current = done as i64;
        req.progress_total = total_seen as i64;

        if use_tx {
            finalize_restore_transaction(
                &self.store,
                session.as_ref(),
                req,
                &cancel,
                Some(op_guard),
                &mut failure_msg,
            )
            .await?;
        } else {
            req.status = if cancel.is_cancelled() {
                "CANCELLED"
            } else if failure_msg.is_some() {
                "FAILED"
            } else {
                "SUCCESS"
            }
            .into();
            req.cancel_requested = cancel.is_cancelled();
            if (cancel.is_cancelled() || failure_msg.is_some()) && (done > 0 || drops_done > 0) {
                let cause = failure_msg.as_deref().unwrap_or_else(|| {
                    if cancel.is_cancelled() {
                        BackupRestoreMsg::RestoreSqlCancelled.text()
                    } else {
                        BackupRestoreMsg::RestoreRollbackUnknownFallback.text()
                    }
                });
                failure_msg = Some(i18n::format_restore_non_transactional_partial(
                    cause, done, drops_done,
                ));
            }
        }

        req.message = failure_msg.or_else(|| {
            if skipped_ddl > 0 {
                Some(i18n::format_restore_executed_with_skipped_ddl(
                    done,
                    skipped_ddl,
                ))
            } else {
                Some(i18n::format_restore_executed(done))
            }
        });
        Ok(())
    }
}

/// Decide whether a SQL restore should run inside an explicit transaction (P-06).
pub(crate) fn should_use_restore_transaction(
    dialect: &dyn zql_dialects::DatabaseDialect,
    path: &Path,
    db_type: DbType,
    ns_map: &BTreeMap<String, String>,
    conflict_mode: RestoreConflictMode,
    overwrite_drops: &[String],
) -> ZqlResult<bool> {
    if !dialect.supports_transactions() {
        return Ok(false);
    }
    if !dialect.ddl_commits_implicitly() {
        return Ok(true);
    }
    if !overwrite_drops.is_empty() {
        return Ok(false);
    }
    let (mut reader, _) = StreamingSqlFileReader::open(path, db_type, None)?;
    while let Some(stmt) = reader.next_statement()? {
        let effective = apply_namespace_mapping(&stmt.sql, ns_map);
        if conflict_mode == RestoreConflictMode::Append && is_skippable_append_ddl(&effective) {
            continue;
        }
        if zql_dialects::SqlClassifier::classify(&effective, db_type).kind == StatementKind::Ddl {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Commit or roll back a transactional restore with atomic `COMMITTING` phase handoff, ensuring
/// late cancellations during commit never overwrite `SUCCESS`/`UNKNOWN` and `COMMIT` errors land
/// in `UNKNOWN` with an explicit no-blind-retry warning (R-19).
pub(crate) async fn finalize_restore_transaction(
    store: &Store,
    session: &dyn zql_engine::DbSession,
    req: &mut RestoreJobRecord,
    cancel: &tokio_util::sync::CancellationToken,
    op_guard: Option<&OperationGuard>,
    failure_msg: &mut Option<String>,
) -> ZqlResult<()> {
    if cancel.is_cancelled() || failure_msg.is_some() {
        let _ = store.update_restore_phase(req.id, "ROLLING_BACK");
        if let Err(rb_err) = session.rollback_transaction().await {
            req.status = "UNKNOWN".into();
            req.phase = Some("UNKNOWN".into());
            req.cancel_requested = cancel.is_cancelled();
            let cause = failure_msg.as_deref().unwrap_or_else(|| {
                if cancel.is_cancelled() {
                    BackupRestoreMsg::RestoreSqlCancelled.text()
                } else {
                    BackupRestoreMsg::RestoreRollbackUnknownFallback.text()
                }
            });
            *failure_msg = Some(i18n::format_restore_rollback_failed(cause, &rb_err.message));
            return Ok(());
        }
        req.status = if cancel.is_cancelled() {
            "CANCELLED"
        } else {
            "FAILED"
        }
        .into();
        req.cancel_requested = cancel.is_cancelled();
        return Ok(());
    }

    // Atomically claim COMMITTING phase only if cancel_requested == 0 in SQLite.
    let entered_committing = store.mark_restore_job_committing(req.id)?;
    if !entered_committing {
        let _ = store.update_restore_phase(req.id, "ROLLING_BACK");
        if let Err(rb_err) = session.rollback_transaction().await {
            req.status = "UNKNOWN".into();
            req.phase = Some("UNKNOWN".into());
            req.cancel_requested = true;
            *failure_msg = Some(i18n::format_restore_rollback_failed(
                BackupRestoreMsg::RestoreSqlCancelled.text(),
                &rb_err.message,
            ));
            return Ok(());
        }
        req.status = "CANCELLED".into();
        req.phase = Some("CANCELLED".into());
        req.cancel_requested = true;
        *failure_msg = Some(BackupRestoreMsg::RestoreSqlCancelled.text().into());
        return Ok(());
    }

    req.phase = Some("COMMITTING".into());
    if let Some(guard) = op_guard {
        let total = req.progress_total.max(1) as u64;
        guard
            .update_progress(Some("COMMITTING"), total, Some(total))
            .await;
    }

    match session.commit_transaction().await {
        Ok(()) => {
            // Commit succeeded: do NOT overwrite status to CANCELLED even if cancel arrived mid-commit.
            req.status = "SUCCESS".into();
            req.phase = Some("FINISHED".into());
            req.cancel_requested = cancel.is_cancelled();
        }
        Err(err) => {
            // Commit failed/disconnected: outcome is ambiguous (UNKNOWN), must NOT be CANCELLED or FAILED.
            req.status = "UNKNOWN".into();
            req.phase = Some("UNKNOWN".into());
            req.cancel_requested = cancel.is_cancelled();
            *failure_msg = Some(i18n::format_restore_commit_unknown(&err.message));
        }
    }
    Ok(())
}

pub fn detect_restore_file_format(path: &Path, explicit_format: Option<&str>) -> String {
    if let Some(fmt) = explicit_format.map(str::trim).filter(|s| !s.is_empty()) {
        return match fmt.to_ascii_uppercase().as_str() {
            "PG_DUMP" | "PG_CUSTOM" | "CUSTOM" | "DUMP" => "PG_DUMP".into(),
            "ORACLE_DMP" | "ORACLE_IMP" | "DMP" => "ORACLE_DMP".into(),
            "MYSQL" | "MYSQL_SQL" => "MYSQL".into(),
            _ => "SQL".into(),
        };
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "dump" || file_starts_with(path, b"PGDMP") {
        return "PG_DUMP".into();
    }
    if ext == "dmp" {
        return "ORACLE_DMP".into();
    }
    "SQL".into()
}

fn file_starts_with(path: &Path, magic: &[u8]) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; magic.len()];
    f.read_exact(&mut buf).is_ok() && buf == magic
}

fn parse_restore_conflict_mode(raw: &str) -> RestoreConflictMode {
    match raw.trim().to_ascii_uppercase().as_str() {
        "APPEND" => RestoreConflictMode::Append,
        "OVERWRITE" => RestoreConflictMode::Overwrite,
        other => RestoreConflictMode::from_str(other).unwrap_or(RestoreConflictMode::Safe),
    }
}

fn resolve_native_restore_kind(
    profile: &zql_core::ConnectionProfile,
    file_format: &str,
) -> ZqlResult<NativeToolKind> {
    match file_format {
        "PG_DUMP" => {
            if zql_engine::uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url) {
                Ok(NativeToolKind::PgRestore)
            } else {
                Err(ZqlError::bad_request(
                    i18n::format_restore_pg_dump_target_mismatch(profile.db_type.label()),
                ))
            }
        }
        "ORACLE_DMP" => {
            if profile.db_type.is_oracle_family() {
                Ok(NativeToolKind::OracleImp)
            } else {
                Err(ZqlError::bad_request(
                    i18n::format_restore_oracle_dmp_target_mismatch(profile.db_type.label()),
                ))
            }
        }
        "MYSQL" | "SQL" => {
            if profile.db_type.is_mysql_compatible() {
                Ok(NativeToolKind::Mysql)
            } else if zql_engine::uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url) {
                Ok(NativeToolKind::PgRestore)
            } else if profile.db_type.is_oracle_family() {
                Ok(NativeToolKind::OracleImp)
            } else {
                Err(ZqlError::bad_request(
                    i18n::format_restore_native_cli_unsupported(profile.db_type.label()),
                ))
            }
        }
        other => Err(ZqlError::bad_request(
            i18n::format_restore_unsupported_format(other),
        )),
    }
}

fn is_skippable_append_ddl(sql: &str) -> bool {
    let tokens: Vec<String> = sql
        .split_whitespace()
        .take(5)
        .map(|t| t.to_ascii_uppercase())
        .collect();
    if tokens.len() < 2 {
        return false;
    }
    match tokens[0].as_str() {
        "CREATE" => matches!(
            tokens[1].as_str(),
            "TABLE" | "TEMPORARY" | "TEMP" | "INDEX" | "UNIQUE" | "SEQUENCE" | "SCHEMA"
        ),
        "DROP" => matches!(tokens[1].as_str(), "TABLE" | "INDEX" | "SEQUENCE"),
        _ => false,
    }
}

fn mysql_append_error() -> ZqlError {
    ZqlError::bad_request(BackupRestoreMsg::RestoreMysqlAppendUnsupported.text())
}

#[derive(Debug)]
struct RestoreTable {
    schema: Option<String>,
    name: String,
    display: String,
    create: bool,
}

async fn conflicting_tables(
    session: &dyn zql_engine::DbSession,
    db_type: DbType,
    tables: Vec<RestoreTable>,
) -> ZqlResult<Vec<RestoreTable>> {
    let mut objects = BTreeMap::<Option<String>, HashSet<String>>::new();
    let mut conflicts = Vec::new();
    for table in tables {
        if !objects.contains_key(&table.schema) {
            let existing = session
                .list_objects(table.schema.as_deref())
                .await?
                .into_iter()
                .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
                .map(|o| table_key(db_type, &o.name))
                .collect();
            objects.insert(table.schema.clone(), existing);
        }
        if objects[&table.schema].contains(&table_key(db_type, &table.name)) {
            conflicts.push(table);
        }
    }
    Ok(conflicts)
}

fn table_key(db_type: DbType, name: &str) -> String {
    if db_type == DbType::Sqlite {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

fn extract_sql_target_tables(
    path: &Path,
    db_type: DbType,
    dialect: &dyn zql_dialects::DatabaseDialect,
    ns_map: &BTreeMap<String, String>,
    overwrite: bool,
) -> ZqlResult<(usize, Vec<RestoreTable>)> {
    let default_schema = if ns_map.len() == 1 {
        ns_map.values().next().cloned()
    } else {
        None
    };
    let (mut reader, _) = StreamingSqlFileReader::open(path, db_type, None)?;
    let mut statement_count = 0usize;
    let mut tables: Vec<RestoreTable> = Vec::new();
    let mut seen = BTreeMap::new();
    while let Some(stmt) = reader.next_statement()? {
        statement_count += 1;
        let effective = apply_namespace_mapping(&stmt.sql, ns_map);
        record_statement_target_table(
            &effective,
            stmt.start_line,
            db_type,
            dialect,
            default_schema.as_deref(),
            overwrite,
            &mut seen,
            &mut tables,
        )?;
    }
    Ok((statement_count, tables))
}

/// Single-pass streaming restore preflight: computes the exact full-file SHA-256 digest while
/// simultaneously enforcing `ExecutionGuard` unscoped-mutation checks, managed-transaction
/// boundary validation (rejecting embedded `BEGIN`/`COMMIT`/`ROLLBACK` before any drops/writes),
/// and (for Overwrite mode) collecting target tables without invoking `sqlparser` on plain `INSERT`s.
#[allow(clippy::too_many_arguments)]
fn scan_sql_restore_single_pass(
    path: &Path,
    db_type: DbType,
    dialect: &dyn zql_dialects::DatabaseDialect,
    ns_map: &BTreeMap<String, String>,
    conflict_mode: RestoreConflictMode,
    check_unscoped: bool,
    collect_overwrite_tables: bool,
    check_managed_tx: bool,
) -> ZqlResult<(String, Option<Vec<RestoreTable>>)> {
    let default_schema = if ns_map.len() == 1 {
        ns_map.values().next().cloned()
    } else {
        None
    };
    let (mut reader, _) = StreamingSqlFileReader::open_with_checksum(path, db_type, None)?;
    let mut tables: Vec<RestoreTable> = Vec::new();
    let mut seen = BTreeMap::new();
    let implicit_ddl = dialect.ddl_commits_implicitly();
    let mut has_executed_ddl = false;
    let mut deferred_tx_boundary_err: Option<ZqlError> = None;

    while let Some(stmt) = reader.next_statement()? {
        let effective = if ns_map.is_empty() {
            std::borrow::Cow::Borrowed(stmt.sql.as_str())
        } else {
            std::borrow::Cow::Owned(apply_namespace_mapping(&stmt.sql, ns_map))
        };

        let skipped_append_ddl =
            conflict_mode == RestoreConflictMode::Append && is_skippable_append_ddl(&effective);

        let insert_target = try_extract_insert_target_lexically(
            &effective,
            db_type,
            dialect,
            default_schema.as_deref(),
        );

        let safe_plain_insert = insert_target.is_some()
            && !contains_ascii_word_ignore_case(&effective, b"DELETE")
            && !contains_ascii_word_ignore_case(&effective, b"UPDATE")
            && !contains_ascii_word_ignore_case(&effective, b"MERGE")
            && !contains_ascii_word_ignore_case(&effective, b"COMMIT")
            && !contains_ascii_word_ignore_case(&effective, b"ROLLBACK")
            && !contains_ascii_word_ignore_case(&effective, b"BEGIN");

        if !safe_plain_insert && (check_unscoped || (check_managed_tx && !skipped_append_ddl)) {
            let parsed = zql_dialects::SqlClassifier::parse_statement(&effective, db_type);
            if check_unscoped && parsed.classified.is_unscoped_mutation {
                ExecutionGuard::check_unscoped_mutations(&[effective.as_ref().to_owned()], false)?;
            }
            if check_managed_tx && !skipped_append_ddl {
                if !implicit_ddl {
                    zql_engine::sql::validate_managed_parsed(&parsed, db_type)?;
                } else if parsed.classified.kind == StatementKind::Ddl {
                    has_executed_ddl = true;
                } else if deferred_tx_boundary_err.is_none()
                    && let Err(err) = zql_engine::sql::validate_managed_parsed(&parsed, db_type)
                {
                    deferred_tx_boundary_err = Some(err);
                }
            }
        }

        if collect_overwrite_tables {
            if let Some((schema, bare, display)) = insert_target {
                push_restore_table(
                    db_type,
                    schema,
                    bare,
                    display,
                    false,
                    &mut seen,
                    &mut tables,
                );
            } else {
                record_statement_target_table(
                    &effective,
                    stmt.start_line,
                    db_type,
                    dialect,
                    default_schema.as_deref(),
                    true,
                    &mut seen,
                    &mut tables,
                )?;
            }
        }
    }

    if check_managed_tx
        && implicit_ddl
        && !has_executed_ddl
        && let Some(err) = deferred_tx_boundary_err
    {
        return Err(err);
    }

    let checksum = reader.finish_sha256()?.unwrap_or_default();
    Ok((
        checksum,
        if collect_overwrite_tables {
            Some(tables)
        } else {
            None
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn record_statement_target_table(
    effective: &str,
    start_line: i64,
    db_type: DbType,
    dialect: &dyn zql_dialects::DatabaseDialect,
    default_schema: Option<&str>,
    overwrite: bool,
    seen: &mut BTreeMap<(Option<String>, String), usize>,
    tables: &mut Vec<RestoreTable>,
) -> ZqlResult<()> {
    use sqlparser::ast::{Statement, TableObject};

    // Fast lexical path for standard `INSERT [INTO] [schema.]table (...) VALUES (...)` statements
    // avoids building millions of `sqlparser` ASTs on large SQL dumps.
    if let Some((schema, bare, display)) =
        try_extract_insert_target_lexically(effective, db_type, dialect, default_schema)
    {
        push_restore_table(db_type, schema, bare, display, false, seen, tables);
        return Ok(());
    }

    let invalid = || ZqlError::bad_request(i18n::format_restore_unreliable_target(start_line));
    let parsed = match zql_dialects::parse_dialect_ast(effective, db_type) {
        Some(parsed) if parsed.len() == 1 => parsed,
        _ if overwrite => return Err(invalid()),
        _ => return Ok(()),
    };
    let (name, create) = match &parsed[0] {
        Statement::CreateTable(table) if !table.temporary => (&table.name, true),
        Statement::Insert(insert) => match &insert.table {
            TableObject::TableName(name) => (name, false),
            _ => return Ok(()),
        },
        _ => return Ok(()),
    };
    let part = |part: &sqlparser::ast::ObjectNamePart| {
        let id = part.as_ident().ok_or_else(invalid)?;
        Ok::<_, ZqlError>(if id.quote_style.is_some() {
            id.value.clone()
        } else {
            dialect.fold_unquoted_identifier(&id.value)
        })
    };
    let (schema, bare) = match name.0.as_slice() {
        [table] => (default_schema.map(str::to_string), part(table)?),
        [schema, table] => (Some(part(schema)?), part(table)?),
        _ if overwrite => return Err(invalid()),
        _ => return Ok(()),
    };
    if schema
        .as_ref()
        .is_some_and(|s| s.trim() != s || s.is_empty())
        || bare.is_empty()
    {
        return Err(invalid());
    }
    let display = if name.0.len() == 1 && !bare.contains('.') {
        bare.clone()
    } else {
        name.to_string()
    };
    push_restore_table(db_type, schema, bare, display, create, seen, tables);
    Ok(())
}

fn push_restore_table(
    db_type: DbType,
    schema: Option<String>,
    bare: String,
    display: String,
    create: bool,
    seen: &mut BTreeMap<(Option<String>, String), usize>,
    tables: &mut Vec<RestoreTable>,
) {
    let key = (
        schema
            .as_deref()
            .map(|s| table_key(db_type, s))
            .or_else(|| (db_type == DbType::Sqlite).then(|| "main".into())),
        table_key(db_type, &bare),
    );
    let idx = *seen.entry(key).or_insert_with(|| {
        tables.push(RestoreTable {
            schema,
            name: bare,
            display,
            create,
        });
        tables.len() - 1
    });
    tables[idx].create |= create;
}

fn contains_ascii_word_ignore_case(haystack: &str, needle_upper: &[u8]) -> bool {
    let bytes = haystack.as_bytes();
    let n = needle_upper.len();
    if n == 0 || bytes.len() < n {
        return false;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    for i in 0..=(bytes.len() - n) {
        if bytes[i..i + n].eq_ignore_ascii_case(needle_upper)
            && (i == 0 || !is_word(bytes[i - 1]))
            && (i + n == bytes.len() || !is_word(bytes[i + n]))
        {
            return true;
        }
    }
    false
}

/// Skip leading ASCII whitespace and SQL comments (`--`, `#`, `/* ... */`).
fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    let len = bytes.len();
    loop {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i < len && bytes[i] == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        break;
    }
    i
}

fn read_ascii_word(sql: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = sql.as_bytes();
    if start >= bytes.len() || !(bytes[start].is_ascii_alphabetic() || bytes[start] == b'_') {
        return None;
    }
    let mut end = start + 1;
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    Some((&sql[start..end], end))
}

/// Parse one SQL identifier using quote styles legal for `db_type`, returning
/// `(normalized_name, raw_token, next_offset)`.
fn read_sql_ident(
    sql: &str,
    start: usize,
    db_type: DbType,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> Option<(String, String, usize)> {
    let bytes = sql.as_bytes();
    let first = *bytes.get(start)?;
    let quote_allowed = match first {
        b'"' => true,
        b'`' => matches!(
            db_type,
            DbType::MySql
                | DbType::MariaDb
                | DbType::OceanBaseMySql
                | DbType::Sqlite
                | DbType::ClickHouse
        ),
        b'[' => matches!(db_type, DbType::SqlServer | DbType::Sqlite),
        _ => false,
    };
    if quote_allowed {
        let close = if first == b'[' { b']' } else { first };
        let mut i = start + 1;
        let mut val = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            if b == close {
                if i + 1 < bytes.len() && bytes[i + 1] == close {
                    val.push(close as char);
                    i += 2;
                    continue;
                }
                let raw = sql[start..=i].to_string();
                if val.is_empty() || val.trim() != val {
                    return None;
                }
                return Some((val, raw, i + 1));
            }
            let ch = sql[i..].chars().next()?;
            val.push(ch);
            i += ch.len_utf8();
        }
        None
    } else {
        let ch = sql[start..].chars().next()?;
        if !(ch.is_alphabetic() || ch == '_') {
            return None;
        }
        let mut end = start + ch.len_utf8();
        while end < bytes.len() {
            let c = sql[end..].chars().next()?;
            if c.is_alphanumeric() || c == '_' || c == '$' {
                end += c.len_utf8();
            } else {
                break;
            }
        }
        let raw = &sql[start..end];
        Some((dialect.fold_unquoted_identifier(raw), raw.to_string(), end))
    }
}

/// Lightweight lexical fast path extracting `(schema, bare_table, display)` from standard
/// `INSERT [modifiers] [INTO] [schema.]table [(...) | VALUES | DEFAULT]`
/// statements without constructing a full `sqlparser` AST. Returns `None` on anything exotic
/// (including SQL Server batches containing `;` or `INSERT ... SELECT`/`WITH`) so the caller
/// falls back to `sqlparser`.
fn try_extract_insert_target_lexically(
    sql: &str,
    db_type: DbType,
    dialect: &dyn zql_dialects::DatabaseDialect,
    default_schema: Option<&str>,
) -> Option<(Option<String>, String, String)> {
    // SQL Server batches are split on `GO`, so a chunk containing `;` may hold multiple statements.
    if db_type == DbType::SqlServer && sql.contains(';') {
        return None;
    }
    let bytes = sql.as_bytes();
    let mut i = skip_ws_and_comments(bytes, 0);
    let (kw, next) = read_ascii_word(sql, i)?;
    if !kw.eq_ignore_ascii_case("INSERT") {
        return None;
    }
    i = skip_ws_and_comments(bytes, next);

    // Optional modifiers: LOW_PRIORITY / DELAYED / HIGH_PRIORITY / IGNORE / OR <action>
    while let Some((word, after)) = read_ascii_word(sql, i) {
        if word.eq_ignore_ascii_case("IGNORE")
            || word.eq_ignore_ascii_case("LOW_PRIORITY")
            || word.eq_ignore_ascii_case("DELAYED")
            || word.eq_ignore_ascii_case("HIGH_PRIORITY")
        {
            i = skip_ws_and_comments(bytes, after);
            continue;
        }
        if word.eq_ignore_ascii_case("OR") {
            let i2 = skip_ws_and_comments(bytes, after);
            let (action, after2) = read_ascii_word(sql, i2)?;
            if action.eq_ignore_ascii_case("REPLACE")
                || action.eq_ignore_ascii_case("IGNORE")
                || action.eq_ignore_ascii_case("ABORT")
                || action.eq_ignore_ascii_case("FAIL")
                || action.eq_ignore_ascii_case("ROLLBACK")
            {
                i = skip_ws_and_comments(bytes, after2);
                continue;
            }
            return None;
        }
        if word.eq_ignore_ascii_case("ALL") || word.eq_ignore_ascii_case("FIRST") {
            // Oracle multi-table `INSERT ALL ...`: defer to AST parser
            return None;
        }
        break;
    }

    // Optional INTO
    if let Some((word, after)) = read_ascii_word(sql, i)
        && word.eq_ignore_ascii_case("INTO")
    {
        i = skip_ws_and_comments(bytes, after);
    }

    let (id1, raw1, after1) = read_sql_ident(sql, i, db_type, dialect)?;
    i = skip_ws_and_comments(bytes, after1);

    let (schema, bare, display) = if bytes.get(i) == Some(&b'.') {
        i = skip_ws_and_comments(bytes, i + 1);
        let (id2, raw2, after2) = read_sql_ident(sql, i, db_type, dialect)?;
        i = skip_ws_and_comments(bytes, after2);
        // 3-part name (`catalog.schema.table`): defer to AST parser for strict overwrite validation
        if bytes.get(i) == Some(&b'.') {
            return None;
        }
        (Some(id1), id2, format!("{raw1}.{raw2}"))
    } else {
        let disp = if !id1.contains('.') {
            id1.clone()
        } else {
            raw1
        };
        (default_schema.map(str::to_string), id1, disp)
    };

    // Confirm a standard INSERT VALUES / column-list body follows so complex `INSERT ... SELECT`,
    // `INSERT ... WITH`, or malformed SQL always falls back to `sqlparser`.
    let next_byte = *bytes.get(i)?;
    let valid_body = if next_byte == b'(' {
        true
    } else if let Some((body_kw, _)) = read_ascii_word(sql, i) {
        body_kw.eq_ignore_ascii_case("VALUES")
            || body_kw.eq_ignore_ascii_case("VALUE")
            || body_kw.eq_ignore_ascii_case("DEFAULT")
    } else {
        false
    };
    if !valid_body {
        return None;
    }

    Some((schema, bare, display))
}

/// Parse namespace mapping from either JSON object `{"src":"dst"}` or `src=dst,src2=dst2` syntax.
pub(crate) fn parse_namespace_mapping(raw: Option<&str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return map;
    };
    if text.starts_with('{')
        && let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(text)
    {
        for (k, v) in parsed {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                map.insert(k.to_string(), v.to_string());
            }
        }
        return map;
    }
    for pair in text.split([',', ';', '\n']) {
        if let Some((src, dst)) = pair.split_once('=').or_else(|| pair.split_once("->")) {
            let src = src.trim();
            let dst = dst.trim();
            if !src.is_empty() && !dst.is_empty() {
                map.insert(src.to_string(), dst.to_string());
            }
        }
    }
    map
}

struct SchemaRewriteRule {
    src: String,
    dst: String,
    src_dq: String,
    dst_dq: String,
    src_bt: String,
    dst_bt: String,
    src_br: String,
    dst_br: String,
}

/// Rewrite schema/namespace qualifiers in a SQL statement according to `ns_map` in a single pass
/// (preventing chained/swap corruption like `a->b, b->a`), strictly escaping destination quotes,
/// preserving string literals/comments, handling multi-byte UTF-8 safely, and avoiding clobbering
/// bare table aliases in expression positions (P2-9).
pub(crate) fn apply_namespace_mapping(sql: &str, ns_map: &BTreeMap<String, String>) -> String {
    let mut rules: Vec<SchemaRewriteRule> = ns_map
        .iter()
        .filter(|(src, dst)| !src.is_empty() && src != dst)
        .map(|(src, dst)| SchemaRewriteRule {
            src: src.clone(),
            dst: dst.clone(),
            src_dq: format!("\"{}\".", src.replace('"', "\"\"")),
            dst_dq: format!("\"{}\".", dst.replace('"', "\"\"")),
            src_bt: format!("`{}`.", src.replace('`', "``")),
            dst_bt: format!("`{}`.", dst.replace('`', "``")),
            src_br: format!("[{}].", src.replace(']', "]]")),
            dst_br: format!("[{}].", dst.replace(']', "]]")),
        })
        .collect();
    if rules.is_empty() {
        return sql.to_string();
    }
    // Longest-source-first so prefixes never shadow longer schema names in single-pass matching.
    rules.sort_by(|a, b| {
        b.src
            .len()
            .cmp(&a.src.len())
            .then_with(|| a.src.cmp(&b.src))
    });

    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut prev_word = String::new();
    let mut prev_was_comma = false;
    let mut in_table_list = false;
    let mut after_join = false;

    while i < len {
        let rest = &sql[i..];
        let Some(ch) = rest.chars().next() else {
            break;
        };

        // Whitespace
        if ch.is_whitespace() {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        // Single-quoted string literal ('...' with '' and \')
        if ch == '\'' {
            out.push('\'');
            i += 1;
            while i < len {
                let Some(c) = sql[i..].chars().next() else {
                    break;
                };
                out.push(c);
                i += c.len_utf8();
                if c == '\\' && i < len {
                    if let Some(next) = sql[i..].chars().next() {
                        out.push(next);
                        i += next.len_utf8();
                    }
                } else if c == '\'' {
                    if i < len && bytes[i] == b'\'' {
                        out.push('\'');
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            prev_word.clear();
            prev_was_comma = false;
            continue;
        }

        // Line comment (-- ...\n)
        if ch == '-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len {
                let Some(c) = sql[i..].chars().next() else {
                    break;
                };
                out.push(c);
                i += c.len_utf8();
                if c == '\n' {
                    break;
                }
            }
            continue;
        }

        // Block comment (/* ... */)
        if ch == '/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str("/*");
            i += 2;
            while i < len {
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    out.push_str("*/");
                    i += 2;
                    break;
                }
                let Some(c) = sql[i..].chars().next() else {
                    break;
                };
                out.push(c);
                i += c.len_utf8();
            }
            continue;
        }

        // Quoted schema qualifiers outside literals/comments (escaped & single-pass).
        // Skip when preceded by `.` so a 3-part `"other"."src"."col"` table name matching
        // a source schema is never rewritten as if it were a schema qualifier.
        if ch == '"' || ch == '`' || ch == '[' {
            let preceded_by_dot = sql[..i].trim_end().ends_with('.');
            let mut matched = false;
            if !preceded_by_dot {
                for rule in &rules {
                    let (src_q, dst_q) = match ch {
                        '"' => (&rule.src_dq, &rule.dst_dq),
                        '`' => (&rule.src_bt, &rule.dst_bt),
                        _ => (&rule.src_br, &rule.dst_br),
                    };
                    if rest.starts_with(src_q.as_str()) {
                        out.push_str(dst_q);
                        i += src_q.len();
                        prev_word.clear();
                        prev_was_comma = false;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
            // Copy non-matching quoted identifier verbatim so internal dots/keywords don't confuse state
            let close = if ch == '[' { ']' } else { ch };
            out.push(ch);
            i += ch.len_utf8();
            while i < len {
                let Some(c) = sql[i..].chars().next() else {
                    break;
                };
                out.push(c);
                i += c.len_utf8();
                if c == close {
                    if i < len && sql[i..].starts_with(close) {
                        out.push(close);
                        i += close.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            prev_word.clear();
            prev_was_comma = false;
            continue;
        }

        // Unquoted identifier or keyword
        if is_unquoted_ident_char(ch) {
            let start = i;
            while i < len {
                let Some(c) = sql[i..].chars().next() else {
                    break;
                };
                if is_unquoted_ident_char(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let token = &sql[start..i];
            let preceded_by_dot = sql[..start].ends_with('.');
            let followed_by_dot = i < len && bytes[i] == b'.';

            if !preceded_by_dot && followed_by_dot {
                let is_three_part = has_second_dot_in_chain(sql, i + 1);
                let in_schema_context = is_three_part
                    || is_bare_schema_context_keyword(&prev_word, after_join)
                    || (prev_was_comma && in_table_list);
                if in_schema_context
                    && let Some(rule) = rules.iter().find(|r| r.src.eq_ignore_ascii_case(token))
                {
                    if rule.dst.chars().all(is_unquoted_ident_char) {
                        out.push_str(&rule.dst);
                    } else {
                        out.push('"');
                        out.push_str(&rule.dst.replace('"', "\"\""));
                        out.push('"');
                    }
                    out.push('.');
                    i += 1; // consume '.'
                    prev_word.clear();
                    prev_was_comma = false;
                    continue;
                }
            }

            out.push_str(token);
            let upper = token.to_ascii_uppercase();
            match upper.as_str() {
                "JOIN" => {
                    after_join = true;
                    in_table_list = true;
                }
                "FROM" | "TRUNCATE" => {
                    in_table_list = true;
                }
                "CREATE" | "ALTER" | "DROP" | "GRANT" | "REVOKE" | "COMMENT" => {
                    after_join = false;
                    in_table_list = false;
                }
                "WHERE" | "SET" | "VALUES" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "SELECT"
                | "UNION" | "INTERSECT" | "EXCEPT" => {
                    in_table_list = false;
                }
                "ON" if after_join => {
                    in_table_list = false;
                }
                _ => {}
            }
            prev_word = upper;
            prev_was_comma = false;
            continue;
        }

        if ch == ';' {
            prev_word.clear();
            prev_was_comma = false;
            in_table_list = false;
            after_join = false;
        } else if ch == ',' {
            prev_was_comma = true;
            prev_word.clear();
        } else if ch != '.' {
            prev_word.clear();
            prev_was_comma = false;
        }

        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_unquoted_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_bare_schema_context_keyword(prev_upper: &str, after_join: bool) -> bool {
    match prev_upper {
        "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE" | "VIEW" | "INDEX" | "SEQUENCE"
        | "TRIGGER" | "PROCEDURE" | "FUNCTION" | "PACKAGE" | "TYPE" | "REFERENCES" | "TRUNCATE"
        | "EXISTS" | "ONLY" | "SCHEMA" | "SYNONYM" | "BODY" => true,
        "ON" => !after_join,
        _ => false,
    }
}

/// Returns `true` when `sql[after_first_dot..]` starts with an identifier (quoted or bare)
/// immediately followed by another `.` (i.e. a 3-part `schema.table.column` reference).
fn has_second_dot_in_chain(sql: &str, after_first_dot: usize) -> bool {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if after_first_dot >= len {
        return false;
    }
    let mut j = after_first_dot;
    let Some(first) = sql[j..].chars().next() else {
        return false;
    };
    if first == '"' || first == '`' || first == '[' {
        let close = if first == '[' { ']' } else { first };
        j += first.len_utf8();
        while j < len {
            let Some(c) = sql[j..].chars().next() else {
                return false;
            };
            j += c.len_utf8();
            if c == close {
                if j < len && sql[j..].starts_with(close) {
                    j += close.len_utf8();
                } else {
                    break;
                }
            }
        }
    } else if is_unquoted_ident_char(first) {
        while j < len {
            let Some(c) = sql[j..].chars().next() else {
                break;
            };
            if is_unquoted_ident_char(c) {
                j += c.len_utf8();
            } else {
                break;
            }
        }
    } else {
        return false;
    }
    j < len && bytes[j] == b'.'
}

fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_mapping_handles_utf8_safely_and_preserves_string_literals() {
        let mut map = BTreeMap::new();
        map.insert("src".into(), "dst".into());
        let sql = "INSERT INTO \"src\".用户表 (名称, 说明) VALUES ('中文\"src\".保留', 'src.不替换'); SELECT src.列 FROM `src`.表 src WHERE 备注 = '你好世界';";
        let out = apply_namespace_mapping(sql, &map);
        // Bare `src.列` is a table-alias column reference and must NOT be clobbered (P2-9)
        assert_eq!(
            out,
            "INSERT INTO \"dst\".用户表 (名称, 说明) VALUES ('中文\"src\".保留', 'src.不替换'); SELECT src.列 FROM `dst`.表 src WHERE 备注 = '你好世界';"
        );

        let mut cn_map = BTreeMap::new();
        cn_map.insert("旧库".into(), "新库".into());
        let cn_sql = "SELECT * FROM 旧库.订单 WHERE 描述 = '旧库.原文'";
        assert_eq!(
            apply_namespace_mapping(cn_sql, &cn_map),
            "SELECT * FROM 新库.订单 WHERE 描述 = '旧库.原文'"
        );
    }

    #[test]
    fn single_pass_restore_scan_matches_checksum_extracts_inserts_and_blocks_unscoped() {
        let dialects = DialectRegistry::default();
        let pg = dialects.dialect_for(DbType::PostgreSql, "");
        let mysql = dialects.dialect_for(DbType::MySql, "");
        let sqlite = dialects.dialect_for(DbType::Sqlite, "");
        let mssql = dialects.dialect_for(DbType::SqlServer, "");

        assert_eq!(
            try_extract_insert_target_lexically(
                "INSERT INTO \"public\".\"Orders\" (id) VALUES (1)",
                DbType::PostgreSql,
                pg.as_ref(),
                None
            ),
            Some((
                Some("public".into()),
                "Orders".into(),
                "\"public\".\"Orders\"".into()
            ))
        );
        assert_eq!(
            try_extract_insert_target_lexically(
                "INSERT IGNORE INTO `shop`.`items` VALUES (1, 'a')",
                DbType::MySql,
                mysql.as_ref(),
                None
            ),
            Some((Some("shop".into()), "items".into(), "`shop`.`items`".into()))
        );
        assert_eq!(
            try_extract_insert_target_lexically(
                "INSERT OR REPLACE INTO items (id) VALUES (1)",
                DbType::Sqlite,
                sqlite.as_ref(),
                None
            ),
            Some((None, "items".into(), "items".into()))
        );
        // SQL Server chunks containing `;` and dialect-illegal quotes defer to full AST parser
        assert!(
            try_extract_insert_target_lexically(
                "INSERT INTO dbo.a VALUES (1); INSERT INTO dbo.b VALUES (2)",
                DbType::SqlServer,
                mssql.as_ref(),
                None
            )
            .is_none()
        );
        assert!(
            try_extract_insert_target_lexically(
                "INSERT INTO [bad] VALUES (1)",
                DbType::PostgreSql,
                pg.as_ref(),
                None
            )
            .is_none()
        );
        assert!(
            try_extract_insert_target_lexically(
                "CREATE TABLE items (id INT)",
                DbType::Sqlite,
                sqlite.as_ref(),
                None
            )
            .is_none()
        );
        assert!(
            try_extract_insert_target_lexically(
                "DELETE FROM items",
                DbType::Sqlite,
                sqlite.as_ref(),
                None
            )
            .is_none()
        );

        // Single-pass checksum parity across UTF-8, UTF-8-BOM, and UTF-16LE
        let dump = "CREATE TABLE items (id INT);\nINSERT INTO items VALUES (1);\nINSERT INTO items VALUES (2);\n";
        let mut utf8_bom = vec![0xEFu8, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(dump.as_bytes());
        let mut utf16le = vec![0xFFu8, 0xFE];
        for u in dump.encode_utf16() {
            utf16le.extend_from_slice(&u.to_le_bytes());
        }
        for payload in [dump.as_bytes(), utf8_bom.as_slice(), utf16le.as_slice()] {
            let tmp = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(tmp.path(), payload).unwrap();
            let (expected_sha, _) = compute_file_checksum_and_charset(tmp.path()).unwrap();
            let (single_sha, tables) = scan_sql_restore_single_pass(
                tmp.path(),
                DbType::Sqlite,
                sqlite.as_ref(),
                &BTreeMap::new(),
                RestoreConflictMode::Overwrite,
                true,
                true,
                true,
            )
            .unwrap();
            assert_eq!(single_sha, expected_sha);
            let tables = tables.unwrap();
            assert_eq!(tables.len(), 1);
            assert_eq!(tables[0].name, "items");
            assert!(tables[0].create);
        }

        // Unscoped DELETE hidden after plain INSERTs must still be blocked by ExecutionGuard
        let bad_dump = "INSERT INTO items VALUES (1);\nDELETE FROM items;\n";
        let tmp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(tmp.path(), bad_dump).unwrap();
        let err = scan_sql_restore_single_pass(
            tmp.path(),
            DbType::Sqlite,
            sqlite.as_ref(),
            &BTreeMap::new(),
            RestoreConflictMode::Safe,
            true,
            false,
            true,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::UnscopedMutationConfirmationRequired);
    }

    #[test]
    fn namespace_mapping_escapes_quotes_handles_swaps_chains_and_protects_aliases() {
        // P2-9: Simultaneous swap `a -> b, b -> a` and chain `c -> d, d -> e`
        let mut swap_map = BTreeMap::new();
        swap_map.insert("a".into(), "b".into());
        swap_map.insert("b".into(), "a".into());
        swap_map.insert("c".into(), "d".into());
        swap_map.insert("d".into(), "e".into());
        let swap_sql = "INSERT INTO a.t1 SELECT * FROM b.t2 JOIN c.t3 ON t1.id = t3.id UNION ALL SELECT * FROM d.t4;";
        assert_eq!(
            apply_namespace_mapping(swap_sql, &swap_map),
            "INSERT INTO b.t1 SELECT * FROM a.t2 JOIN d.t3 ON t1.id = t3.id UNION ALL SELECT * FROM e.t4;"
        );

        // P2-9: Quote escaping for double-quote, backtick, and bracket identifiers
        let mut quote_map = BTreeMap::new();
        quote_map.insert("src".into(), "d\"s`t]x".into());
        assert_eq!(
            apply_namespace_mapping("INSERT INTO \"src\".t VALUES (1);", &quote_map),
            "INSERT INTO \"d\"\"s`t]x\".t VALUES (1);"
        );
        assert_eq!(
            apply_namespace_mapping("INSERT INTO `src`.t VALUES (1);", &quote_map),
            "INSERT INTO `d\"s``t]x`.t VALUES (1);"
        );
        assert_eq!(
            apply_namespace_mapping("INSERT INTO [src].t VALUES (1);", &quote_map),
            "INSERT INTO [d\"s`t]]x].t VALUES (1);"
        );

        // P2-9: Bare table alias `src.col` is NOT rewritten, while object refs and 3-part `src.tbl.col` ARE rewritten
        let mut alias_map = BTreeMap::new();
        alias_map.insert("src".into(), "dst".into());
        let alias_sql = "SELECT src.id, src.orders.total, \"other\".\"src\".\"col\" FROM src.orders src JOIN src.items b ON src.id = b.order_id WHERE src.status = 'ok';";
        assert_eq!(
            apply_namespace_mapping(alias_sql, &alias_map),
            "SELECT src.id, dst.orders.total, \"other\".\"src\".\"col\" FROM dst.orders src JOIN dst.items b ON src.id = b.order_id WHERE src.status = 'ok';"
        );
    }

    #[test]
    fn restore_transaction_policy_enables_tx_for_pure_dml_and_append_on_implicit_ddl_dialects() {
        let dir = tempfile::tempdir().unwrap();
        let dml_file = dir.path().join("dml.sql");
        std::fs::write(
            &dml_file,
            "INSERT INTO t VALUES (1);\nINSERT INTO t VALUES (2);\n",
        )
        .unwrap();
        let ddl_and_dml_file = dir.path().join("ddl_dml.sql");
        std::fs::write(
            &ddl_and_dml_file,
            "CREATE TABLE t (id INT);\nINSERT INTO t VALUES (1);\n",
        )
        .unwrap();

        let reg = DialectRegistry::default();
        let ns = BTreeMap::new();

        // P-06: MySQL / Oracle / Dameng wrap pure DML and APPEND (skips CREATE TABLE) in a transaction
        for db in [
            DbType::MySql,
            DbType::MariaDb,
            DbType::Oracle,
            DbType::Dameng,
        ] {
            let dialect = reg.dialect_for(db, "");
            assert!(
                should_use_restore_transaction(
                    dialect.as_ref(),
                    &dml_file,
                    db,
                    &ns,
                    RestoreConflictMode::Safe,
                    &[],
                )
                .unwrap(),
                "{db:?} pure DML restore must use transaction"
            );
            assert!(
                should_use_restore_transaction(
                    dialect.as_ref(),
                    &ddl_and_dml_file,
                    db,
                    &ns,
                    RestoreConflictMode::Append,
                    &[],
                )
                .unwrap(),
                "{db:?} APPEND restore skipping CREATE TABLE must use transaction"
            );
            assert!(
                !should_use_restore_transaction(
                    dialect.as_ref(),
                    &ddl_and_dml_file,
                    db,
                    &ns,
                    RestoreConflictMode::Safe,
                    &[],
                )
                .unwrap(),
                "{db:?} SAFE restore executing CREATE TABLE must disable implicit-DDL transaction"
            );
        }

        // ClickHouse does not support transactions
        let ch = reg.dialect_for(DbType::ClickHouse, "");
        assert!(
            !should_use_restore_transaction(
                ch.as_ref(),
                &dml_file,
                DbType::ClickHouse,
                &ns,
                RestoreConflictMode::Safe,
                &[],
            )
            .unwrap()
        );
    }

    struct MockCommitSession {
        fail_commit: bool,
        fail_rollback: bool,
        cancel_during_commit: Option<tokio_util::sync::CancellationToken>,
        rolled_back: std::sync::atomic::AtomicBool,
        committed: std::sync::atomic::AtomicBool,
    }

    #[async_trait::async_trait]
    impl zql_engine::DbSession for MockCommitSession {
        async fn ping(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn server_info(&self) -> ZqlResult<zql_engine::DatabaseServerInfo> {
            Ok(zql_engine::DatabaseServerInfo {
                db_type: DbType::Sqlite,
                product_name: "Mock".into(),
                product_version: "1.0".into(),
                driver_name: "mock".into(),
                current_namespace: None,
                current_user: None,
            })
        }
        async fn execute_query(
            &self,
            _sql: &str,
            _params: &[zql_core::CellValue],
            _max_rows: usize,
            _timeout_secs: u64,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> ZqlResult<zql_engine::RawQueryResult> {
            Ok(zql_engine::RawQueryResult::default())
        }
        async fn execute_update(
            &self,
            _sql: &str,
            _params: &[zql_core::CellValue],
            _timeout_secs: u64,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> ZqlResult<i64> {
            Ok(0)
        }
        async fn begin_transaction(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn commit_transaction(&self) -> ZqlResult<()> {
            if let Some(tok) = &self.cancel_during_commit {
                tok.cancel();
            }
            if self.fail_commit {
                Err(ZqlError::internal("connection reset during COMMIT"))
            } else {
                self.committed
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
        }
        async fn rollback_transaction(&self) -> ZqlResult<()> {
            self.rolled_back
                .store(true, std::sync::atomic::Ordering::SeqCst);
            if self.fail_rollback {
                Err(ZqlError::internal(
                    "cannot rollback - no transaction is active",
                ))
            } else {
                Ok(())
            }
        }
        async fn current_namespace(&self) -> ZqlResult<Option<String>> {
            Ok(None)
        }
        async fn activate_namespace(&self, _namespace: &str) -> ZqlResult<()> {
            Ok(())
        }
        async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
            Ok(vec![])
        }
        async fn list_objects(
            &self,
            _namespace: Option<&str>,
        ) -> ZqlResult<Vec<zql_engine::RawObjectSummary>> {
            Ok(vec![])
        }
        async fn inspect_columns(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::ColumnInfo>> {
            Ok(vec![])
        }
        async fn inspect_indexes(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::IndexInfo>> {
            Ok(vec![])
        }
        async fn inspect_foreign_keys(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::ForeignKeyInfo>> {
            Ok(vec![])
        }
        async fn inspect_ddl(
            &self,
            _namespace: Option<&str>,
            _object_name: &str,
        ) -> ZqlResult<Option<String>> {
            Ok(None)
        }
    }

    fn make_test_restore_job(store: &Store) -> RestoreJobRecord {
        let now = Utc::now().to_rfc3339();
        let conn = store
            .create_connection(&zql_core::ConnectionRequest {
                name: format!("r19-conn-{}", uuid::Uuid::new_v4()),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
                driver_mode: zql_core::DriverMode::Native,
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        store
            .insert_restore_job(&RestoreJobRecord {
                id: 0,
                source_kind: "UPLOAD".into(),
                source_id: 1,
                source_name: "r19.sql".into(),
                source_file_path: "/tmp/r19.sql".into(),
                source_checksum: None,
                file_format: "SQL".into(),
                source_db_type: Some("sqlite".into()),
                target_connection_id: conn.id,
                target_db_type: "sqlite".into(),
                conflict_mode: "SAFE".into(),
                namespace_mapping: None,
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                progress_current: 5,
                progress_total: 5,
                message: None,
                cancel_requested: false,
                actor: "tester".into(),
                started_at: Some(now.clone()),
                finished_at: None,
                created_at: now,
            })
            .unwrap()
    }

    #[tokio::test]
    async fn r19_restore_commit_state_machine_handles_committing_cancel_and_unknown_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let home = zql_store::AppHome::new(dir.path().to_path_buf());
        let crypto = Arc::new(zql_store::CryptoService::new("restore-r19-test-key"));
        let store = Store::open_with_crypto(home, crypto).unwrap();

        // Case 1: Cancel already persisted in SQLite before COMMITTING -> rolls back and sets CANCELLED
        let mut job1 = make_test_restore_job(&store);
        let cancelling = store.request_restore_job_cancel(job1.id).unwrap();
        assert_eq!(cancelling.status, "CANCELLING");
        assert_eq!(cancelling.phase.as_deref(), Some("CANCELLING"));
        assert!(cancelling.cancel_requested);

        let sess1 = MockCommitSession {
            fail_commit: false,
            fail_rollback: false,
            cancel_during_commit: None,
            rolled_back: std::sync::atomic::AtomicBool::new(false),
            committed: std::sync::atomic::AtomicBool::new(false),
        };
        let mut msg1 = None;
        finalize_restore_transaction(
            &store,
            &sess1,
            &mut job1,
            &tokio_util::sync::CancellationToken::new(),
            None,
            &mut msg1,
        )
        .await
        .unwrap();
        assert_eq!(job1.status, "CANCELLED");
        assert!(sess1.rolled_back.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!sess1.committed.load(std::sync::atomic::Ordering::SeqCst));

        // Case 2: Late cancel fires DURING commit_transaction which succeeds -> stays SUCCESS (never CANCELLED)
        let mut job2 = make_test_restore_job(&store);
        let cancel2 = tokio_util::sync::CancellationToken::new();
        let sess2 = MockCommitSession {
            fail_commit: false,
            fail_rollback: false,
            cancel_during_commit: Some(cancel2.clone()),
            rolled_back: std::sync::atomic::AtomicBool::new(false),
            committed: std::sync::atomic::AtomicBool::new(false),
        };
        let mut msg2 = None;
        finalize_restore_transaction(&store, &sess2, &mut job2, &cancel2, None, &mut msg2)
            .await
            .unwrap();
        assert_eq!(job2.status, "SUCCESS");
        assert!(sess2.committed.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!sess2.rolled_back.load(std::sync::atomic::Ordering::SeqCst));

        // Case 3: COMMIT fails/resets even if cancel fired mid-commit -> UNKNOWN terminal state with warning
        let mut job3 = make_test_restore_job(&store);
        let cancel3 = tokio_util::sync::CancellationToken::new();
        let sess3 = MockCommitSession {
            fail_commit: true,
            fail_rollback: false,
            cancel_during_commit: Some(cancel3.clone()),
            rolled_back: std::sync::atomic::AtomicBool::new(false),
            committed: std::sync::atomic::AtomicBool::new(false),
        };
        let mut msg3 = None;
        finalize_restore_transaction(&store, &sess3, &mut job3, &cancel3, None, &mut msg3)
            .await
            .unwrap();
        assert_eq!(job3.status, "UNKNOWN");
        assert_eq!(job3.phase.as_deref(), Some("UNKNOWN"));
        let warn_msg = msg3.expect("must emit no-blind-retry warning");
        assert!(
            warn_msg.contains("COMMIT") || warn_msg.contains("UNKNOWN"),
            "warning must explain COMMIT ambiguity: {warn_msg}"
        );
        job3.message = Some(warn_msg);
        job3.finished_at = Some(Utc::now().to_rfc3339());
        store.finish_restore_job(&job3).unwrap();
        let persisted = store.get_restore_job(job3.id).unwrap();
        assert_eq!(persisted.status, "UNKNOWN");
        assert_eq!(persisted.phase.as_deref(), Some("UNKNOWN"));

        // Case 4 (#02): Rollback error is NEVER silently swallowed -> lands in UNKNOWN with explicit warning
        let mut job4 = make_test_restore_job(&store);
        let sess4 = MockCommitSession {
            fail_commit: false,
            fail_rollback: true,
            cancel_during_commit: None,
            rolled_back: std::sync::atomic::AtomicBool::new(false),
            committed: std::sync::atomic::AtomicBool::new(false),
        };
        let mut msg4 = Some("duplicate key violation".to_string());
        finalize_restore_transaction(
            &store,
            &sess4,
            &mut job4,
            &tokio_util::sync::CancellationToken::new(),
            None,
            &mut msg4,
        )
        .await
        .unwrap();
        assert_eq!(job4.status, "UNKNOWN");
        assert_eq!(job4.phase.as_deref(), Some("UNKNOWN"));
        let rb_msg = msg4.expect("must report rollback failure");
        assert!(rb_msg.contains("duplicate key violation"), "{rb_msg}");
        assert!(
            rb_msg.contains("cannot rollback"),
            "must include driver rollback error: {rb_msg}"
        );
    }
}
