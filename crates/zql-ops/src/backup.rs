use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::native_tools::{NativeToolKind, NativeToolLocator};
use crate::storage::BackupStorageRegistry;
use chrono::Utc;
use zql_core::cron_eval::{parse_timezone, CronSchedule};
use zql_core::{BackupTask, CellValue, ErrorCode, ZqlError, ZqlResult};
use zql_dialects::DialectRegistry;
use zql_engine::{uses_postgres_wire_protocol, EngineHub};
use zql_store::{BackupHistoryRecord, BackupTaskRequest, NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupVerificationResponse {
    pub history_id: i64,
    pub valid: bool,
    pub expected_size: Option<i64>,
    pub actual_size: u64,
    pub expected_checksum: Option<String>,
    pub actual_checksum: String,
    pub tail_hint: Option<String>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CronPreviewResponse {
    pub cron: String,
    pub zone_id: String,
    pub next_runs: Vec<String>,
}

/// 远端文件只在读取期间保留暂存副本，本地文件始终归备份历史所有。
pub struct BackupFile {
    pub path: PathBuf,
    temporary: bool,
}

impl Drop for BackupFile {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct BackupRun {
    task: BackupTask,
    profile: zql_core::ConnectionProfile,
    op_id: String,
    guard: crate::OperationGuard,
    history: BackupHistoryRecord,
}

pub struct BackupService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
    native_tools: Arc<NativeToolLocator>,
}

impl BackupService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        dialects: Arc<DialectRegistry>,
        coordinator: Arc<BackgroundTaskCoordinator>,
        native_tools: Arc<NativeToolLocator>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects,
            coordinator,
            native_tools,
        }
    }

    pub fn preview_cron(&self, cron: &str, zone: Option<&str>, count: usize) -> ZqlResult<CronPreviewResponse> {
        let sched = CronSchedule::parse(cron)?;
        let tz = parse_timezone(zone)?;
        let runs = sched.preview_runs(Utc::now(), tz, count.clamp(1, 20));
        Ok(CronPreviewResponse {
            cron: cron.trim().to_string(),
            zone_id: tz.name().to_string(),
            next_runs: runs,
        })
    }

    pub fn create_task(&self, req: &BackupTaskRequest, actor: &str) -> ZqlResult<BackupTask> {
        self.save_task(None, req, actor)
    }

    pub fn save_task(&self, existing: Option<i64>, req: &BackupTaskRequest, actor: &str) -> ZqlResult<BackupTask> {
        if req.name.trim().is_empty() {
            return Err(ZqlError::bad_request("备份任务名称不能为空。"));
        }
        if matches!(req.scope.to_ascii_uppercase().as_str(), "TABLE" | "TABLES")
            && req.table_names.is_empty() && req.table_name.as_deref().is_none_or(|n| n.trim().is_empty())
        {
            return Err(ZqlError::bad_request("按表备份必须选择数据表。"));
        }
        if let Some(c) = req.cron.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            CronSchedule::parse(c)?;
            parse_timezone(req.schedule_zone.as_deref())?;
        }
        let task = self.store.save_backup_task(existing, req)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: if existing.is_some() { "BACKUP_TASK_UPDATE" } else { "BACKUP_TASK_CREATE" }.into(),
            connection_id: Some(task.connection_id),
            target: Some(format!("connection:{} backup:{}", task.connection_id, task.name)),
            detail: Some(format!("method={}, scope={}", task.backup_method, task.scope)),
            ..Default::default()
        });
        Ok(task)
    }

    pub fn list_tasks(&self, connection_id: Option<i64>) -> ZqlResult<Vec<BackupTask>> {
        self.store.list_backup_tasks(connection_id)
    }

    pub fn delete_task(&self, id: i64, actor: &str) -> ZqlResult<()> {
        let task = self.store.get_backup_task(id)?;
        self.store.delete_backup_task(id)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_TASK_DELETE".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!("connection:{} backup:{}", task.connection_id, task.name)),
            detail: None,
            ..Default::default()
        });
        Ok(())
    }

    pub fn list_history(&self, task_id: Option<i64>, limit: usize) -> ZqlResult<Vec<BackupHistoryRecord>> {
        self.store.list_backup_history(task_id, limit)
    }

    /// Execute a backup task (logical SQL or native CLI tool), compute SHA-256, upload to remote storage if configured,
    /// and prune old local backups according to `retention_count`.
    pub async fn run_task(&self, task_id: i64, actor: &str) -> ZqlResult<BackupHistoryRecord> {
        self.execute_run(self.prepare_run(task_id).await?, actor).await
    }

    pub async fn submit(self: &Arc<Self>, task_id: i64, actor: String) -> ZqlResult<BackupHistoryRecord> {
        let run = self.prepare_run(task_id).await?;
        let service = self.clone();
        let history = run.history.clone();
        tokio::spawn(async move {
            if let Err(error) = service.execute_run(run, &actor).await {
                tracing::error!(task_id, "写入备份结果失败：{}", error.message);
            }
        });
        Ok(history)
    }

    pub async fn cancel_run(&self, rec: &BackupHistoryRecord) -> bool {
        self.coordinator.cancel(&format!("backup:{}:{}", rec.task_id, rec.started_at)).await
    }

    async fn prepare_run(&self, task_id: i64) -> ZqlResult<BackupRun> {
        let task = self.store.get_backup_task(task_id)?;
        let profile = self.store.get_connection(task.connection_id)?;
        let started_at = Utc::now().to_rfc3339();
        let op_id = format!("backup:{task_id}:{started_at}");
        let op_guard = self
            .coordinator
            .register_guarded(&op_id, OperationKind::Backup, Some(task.connection_id), &task.name, 100)
            .await?;

        let pending = BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: task.connection_id,
            status: "RUNNING".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: task.storage_profile_id,
            staging_file_path: None,
            upload_status: None,
            file_size: None,
            checksum_sha256: None,
            cancel_requested: false,
            started_at,
            finished_at: None,
        };

        let history = self.store.insert_backup_history(&pending)?;
        Ok(BackupRun {task, profile, op_id, guard:op_guard, history})
    }

    async fn execute_run(&self, run: BackupRun, actor: &str) -> ZqlResult<BackupHistoryRecord> {
        let BackupRun {task, profile, op_id, guard:op_guard, mut history} = run;
        let cancel = op_guard.cancel_token();
        let backup_dir = self.store.home().backups_dir();
        let file_name = format!(
            "backup_{}_{}_{}.sql",
            task.id,
            sanitize_filename(&task.name),
            Utc::now().format("%Y%m%d_%H%M%S_%9f")
        );
        let local_path = backup_dir.join(&file_name);

        history.file_path = Some(local_path.display().to_string());
        let run_res: ZqlResult<(u64, String)> = async {
            std::fs::create_dir_all(&backup_dir)
                .map_err(|e| ZqlError::internal(format!("创建备份目录失败：{e}")))?;
            if task.backup_method.eq_ignore_ascii_case("SQL")
                || task.backup_method.eq_ignore_ascii_case("LOGICAL")
                || task.backup_method.is_empty()
            {
                self.write_logical_sql_backup(&task, &profile, &local_path, &op_id, cancel.clone())
                    .await
            } else {
                self.run_native_backup(&task, &profile, &local_path, cancel.clone())
                    .await
            }
        }
        .await;

        match run_res {
            Ok((size, sha256)) => {
                history.file_size = Some(size as i64);
                history.checksum_sha256 = Some(sha256);
                history.status = "SUCCESS".into();
                history.message = Some("备份完成".into());

                // Optional remote storage upload (local-first atomic rename; retain staging on failure)
                if let Some(sp_id) = task.storage_profile_id {
                    self.coordinator.update_progress(&op_id, Some("UPLOADING"), 90, Some(100)).await;
                    let upload = async {
                        let sp = self.store.get_storage_profile(sp_id)?;
                        let secrets = self.store.get_storage_profile_secrets(sp_id)?;
                        let storage = BackupStorageRegistry::for_profile(sp, secrets)?;
                        storage.upload_atomic(&local_path, &file_name).await
                    }.await;
                    match upload {
                        Ok(remote_path) => {
                            history.remote_path = Some(remote_path);
                            history.upload_status = Some("UPLOADED".into());
                            let _ = std::fs::remove_file(&local_path);
                            history.file_path = None;
                        }
                        Err(up_err) => {
                            history.upload_status = Some("FAILED".into());
                            history.staging_file_path = Some(local_path.display().to_string());
                            history.message = Some(format!(
                                "本地备份成功，但远端上传失败（已保留暂存文件供重试）：{}",
                                up_err.message
                            ));
                            let _ = self.store.append_audit_log(&NewAuditEvent {
                                actor: actor.into(),
                                action: "BACKUP_UPLOAD_FAILED".into(),
                                connection_id: Some(task.connection_id),
                                target: Some(format!("connection:{} backup:{}", task.connection_id, task.name)),
                                detail: Some(up_err.message),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
            Err(err) => {
                let _ = std::fs::remove_file(&local_path);
                history.status = if cancel.is_cancelled() { "CANCELLED".into() } else { "FAILED".into() };
                history.message = Some(err.message);
                history.file_path = None;
            }
        }

        history.cancel_requested = cancel.is_cancelled();
        history.finished_at = Some(Utc::now().to_rfc3339());
        let saved = self.store.insert_backup_history(&history)?;
        op_guard.finish();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_TASK_RUN".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!("connection:{} backup:{}", task.connection_id, task.name)),
            detail: Some(format!("status={}, size={:?}", saved.status, saved.file_size)),
            ..Default::default()
        });

        // Retention pruning on local backups
        if let Some(keep) = task.retention_count.filter(|&k| k > 0) {
            self.prune_retention(task.id, keep as usize);
        }

        Ok(saved)
    }

    async fn write_logical_sql_backup(
        &self,
        task: &BackupTask,
        profile: &zql_core::ConnectionProfile,
        dest: &Path,
        op_id: &str,
        cancel: CancellationToken,
    ) -> ZqlResult<(u64, String)> {
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let schema = task.schema_name.as_deref();
        let tables: Vec<String> = if !task.table_names.is_empty() {
            task.table_names.clone()
        } else if let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty()) {
            vec![t.to_string()]
        } else {
            self.engine
                .metadata
                .list_all_objects(profile.id, schema)
                .await?
                .into_iter()
                .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
                .map(|o| o.name)
                .collect()
        };

        let mut file = std::fs::File::create(dest)
            .map_err(|e| ZqlError::internal(format!("创建备份文件失败：{e}")))?;
        let mut hasher = Sha256::new();
        let mut total_bytes = 0u64;

        let mut write_chunk = |s: &str| -> ZqlResult<()> {
            let bytes = s.as_bytes();
            file.write_all(bytes)
                .map_err(|e| ZqlError::internal(format!("写入备份文件失败：{e}")))?;
            hasher.update(bytes);
            total_bytes += bytes.len() as u64;
            Ok(())
        };

        write_chunk(&format!(
            "-- ZQL Logical Backup\n-- Connection: {} ({:?})\n-- Generated: {}\n\n",
            profile.name.replace(['\r','\n'], " "),
            profile.db_type,
            Utc::now().to_rfc3339()
        ))?;

        let sep = dialect.script_statement_separator();
        let batch_size = if dialect.supports_multi_row_values() { 100 } else { 1 };
        let pooled = self.engine.pools.borrow(profile.id).await?;

        for (idx, table) in tables.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, "备份任务已取消。"));
            }
            self.coordinator
                .update_progress(op_id, Some(&format!("BACKUP {table}")), idx as u64, Some(tables.len().max(1) as u64))
                .await;

            // DDL
            let ddl = self.engine.metadata.object_ddl(profile.id, schema, table).await?;
            if uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url) {
                for seq_sql in pg_sequence_create_statements(&ddl) {
                    write_chunk(&format!("{seq_sql}{sep}\n"))?;
                }
            }
            write_chunk(&format!("-- Table: {}\n{}\n", table.replace(['\r','\n'], " "), ddl.trim_end_matches(';')))?;
            write_chunk(&format!("{sep}\n\n"))?;

            // Data
            let qualified = dialect.qualified_name(schema, table);
            let select_sql = format!("SELECT * FROM {qualified}");
            let raw = pooled
                .session()
                .execute_query(&select_sql, &[], 0, 3600, cancel.clone())
                .await?;
            if !raw.columns.is_empty() && !raw.rows.is_empty() {
                let col_list = raw
                    .columns
                    .iter()
                    .map(|c| dialect.quote_identifier(&c.label))
                    .collect::<Vec<_>>()
                    .join(", ");
                for chunk in raw.rows.chunks(batch_size) {
                    let tuples: Vec<String> = chunk
                        .iter()
                        .map(|r| {
                            let vals = (0..raw.columns.len())
                                .map(|i| dialect.script_literal(r.get(i).unwrap_or(&CellValue::Null)))
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("({vals})")
                        })
                        .collect();
                    write_chunk(&format!(
                        "INSERT INTO {qualified} ({col_list}) VALUES {}{sep}\n",
                        tuples.join(", ")
                    ))?;
                }
                write_chunk("\n")?;
            }
        }

        write_chunk("-- End of ZQL Logical Backup\n")?;
        file.flush().ok();
        Ok((total_bytes, format!("{:x}", hasher.finalize())))
    }

    async fn run_native_backup(
        &self,
        task: &BackupTask,
        profile: &zql_core::ConnectionProfile,
        dest: &Path,
        cancel: CancellationToken,
    ) -> ZqlResult<(u64, String)> {
        let kind = match task.backup_method.to_ascii_uppercase().as_str() {
            "MYSQLDUMP" => NativeToolKind::Mysqldump,
            "PG_DUMP" => NativeToolKind::PgDump,
            "ORACLE_EXP" => NativeToolKind::OracleExp,
            other => return Err(ZqlError::bad_request(format!("不支持的原生备份方式：{other}"))),
        };
        let bin = self
            .native_tools
            .resolve_or_err(kind, task.tool_path.as_deref())
            .await?;
        let ep = zql_engine::parse_endpoint(profile.db_type, &profile.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format!(
                "无法解析原生备份连接地址：{}",
                profile.jdbc_url
            ))
        })?;
        let secrets = self.store.get_connection_secrets(profile.id)?;
        let password = secrets.password.unwrap_or_default();

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.kill_on_drop(true);
        cmd.stderr(std::process::Stdio::piped());

        match kind {
            NativeToolKind::Mysqldump => {
                cmd.arg("-h")
                    .arg(&ep.host)
                    .arg("-P")
                    .arg(ep.port.to_string())
                    .arg("-u")
                    .arg(&profile.username)
                    .arg("--single-transaction")
                    .arg("--routines")
                    .arg("--triggers");
                if !password.is_empty() {
                    cmd.env("MYSQL_PWD", &password);
                }
                if let Some(extra) = task.extra_args.as_deref() {
                    for arg in extra.split_whitespace() {
                        cmd.arg(arg);
                    }
                }
                let db_name = task
                    .schema_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ep.database);
                if !db_name.is_empty() {
                    cmd.arg(db_name);
                }
                for tbl in &task.table_names {
                    cmd.arg(tbl);
                }
                if task.table_names.is_empty()
                    && let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty())
                {
                    cmd.arg(t);
                }
                let out_file = std::fs::File::create(dest)
                    .map_err(|e| ZqlError::internal(format!("创建原生备份文件失败：{e}")))?;
                cmd.stdout(std::process::Stdio::from(out_file));
            }
            NativeToolKind::PgDump => {
                cmd.arg("-h")
                    .arg(&ep.host)
                    .arg("-p")
                    .arg(ep.port.to_string())
                    .arg("-U")
                    .arg(&profile.username)
                    .arg("-d")
                    .arg(&ep.database)
                    .arg("-f")
                    .arg(dest);
                if !password.is_empty() {
                    cmd.env("PGPASSWORD", &password);
                }
                if let Some(schema) = task.schema_name.as_deref().filter(|s| !s.is_empty()) {
                    cmd.arg("--schema").arg(schema);
                }
                for tbl in &task.table_names {
                    cmd.arg("-t").arg(tbl);
                }
                if task.table_names.is_empty()
                    && let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty())
                {
                    cmd.arg("-t").arg(t);
                }
                if let Some(extra) = task.extra_args.as_deref() {
                    for arg in extra.split_whitespace() {
                        cmd.arg(arg);
                    }
                }
                cmd.stdout(std::process::Stdio::null());
            }
            NativeToolKind::OracleExp => {
                let connect_target = task
                    .native_connect_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("//{}:{}/{}", ep.host, ep.port, ep.database));
                // Avoid exposing password on process argv when possible; pass userid via stdin if needed
                cmd.arg(format!("file={}", dest.display()));
                cmd.arg(format!("userid={}/@{connect_target}", profile.username));
                if let Some(schema) = task.schema_name.as_deref().filter(|s| !s.is_empty()) {
                    cmd.arg(format!("owner={schema}"));
                }
                if !task.table_names.is_empty() {
                    cmd.arg(format!("tables=({})", task.table_names.join(",")));
                }
                if let Some(extra) = task.extra_args.as_deref() {
                    for arg in extra.split_whitespace() {
                        cmd.arg(arg);
                    }
                }
                cmd.stdout(std::process::Stdio::null());
            }
            _ => {
                return Err(ZqlError::bad_request(format!(
                    "不支持的原生备份工具类型：{}",
                    kind.display_name()
                )));
            }
        }

        let mut child = cmd.spawn().map_err(|e| {
            ZqlError::internal(format!("启动原生工具 {} 失败：{e}", kind.display_name()))
        })?;
        let stderr_handle = child.stderr.take();

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(ZqlError::new(409, zql_core::ErrorCode::SqlCancelled, "原生备份任务已被取消。"));
            }
            res = tokio::time::timeout(std::time::Duration::from_secs(3600), child.wait()) => {
                match res {
                    Ok(Ok(st)) => st,
                    Ok(Err(e)) => return Err(ZqlError::internal(format!("等待原生工具进程失败：{e}"))),
                    Err(_) => {
                        let _ = child.kill().await;
                        return Err(ZqlError::new(408, zql_core::ErrorCode::SqlTimeout, "原生备份执行超时（超过 1 小时）。"));
                    }
                }
            }
        };

        if !status.success() {
            let mut err_text = String::new();
            if let Some(mut se) = stderr_handle {
                use tokio::io::AsyncReadExt;
                let _ = se.read_to_string(&mut err_text).await;
            }
            let detail = err_text.trim();
            return Err(ZqlError::internal(format!(
                "原生备份工具 {} 退出失败（exit={:?}）：{}",
                kind.display_name(),
                status.code(),
                if detail.is_empty() { "无错误输出" } else { detail }
            )));
        }

        // Stream SHA-256 & byte size of the generated backup file
        let (size, sha256, _) = stream_file_sha256_and_tail(dest).await?;
        Ok((size, sha256))
    }

    /// File-level backup integrity verification (streams full file in 64 KiB chunks, compares byte size & SHA-256, checks SQL tail hint).
    pub async fn materialize(&self, history: &BackupHistoryRecord) -> ZqlResult<BackupFile> {
        let root = self.store.home().backups_dir();
        if let Some(lp) = history.file_path.as_deref().or(history.staging_file_path.as_deref()) {
            let path = std::fs::canonicalize(lp).map_err(|_| ZqlError::not_found(
                ErrorCode::ArtifactFileMissing, "备份文件已清理或不可访问。"))?;
            if !path.is_file() || path.parent() != root.canonicalize().ok().as_deref() {
                return Err(ZqlError::forbidden(ErrorCode::AccessDenied, "备份文件超出允许范围。"));
            }
            return Ok(BackupFile {path, temporary:false});
        }
        let (Some(sp_id), Some(rp)) = (history.storage_profile_id, history.remote_path.as_deref()) else {
            return Err(ZqlError::bad_request("备份历史没有可用文件。"));
        };
        let storage = BackupStorageRegistry::for_profile(
            self.store.get_storage_profile(sp_id)?, self.store.get_storage_profile_secrets(sp_id)?,
        )?;
        std::fs::create_dir_all(&root).map_err(|_| ZqlError::internal("创建备份暂存目录失败。"))?;
        let file = BackupFile {path: root.join(format!(".download-{}.sql", uuid::Uuid::new_v4())), temporary:true};
        storage.download(rp, &file.path).await?;
        Ok(file)
    }

    pub async fn retry_upload(&self, history: &BackupHistoryRecord, actor: &str) -> ZqlResult<BackupHistoryRecord> {
        let profile = history.storage_profile_id.filter(|_|history.upload_status.as_deref()==Some("FAILED"))
            .ok_or_else(||ZqlError::bad_request("只能重试上传失败的备份。"))?;
        let file = self.materialize(history).await?;
        if !self.verify_history(history, actor).await?.valid {
            return Err(ZqlError::bad_request("暂存文件完整性校验失败。"));
        }
        let storage = BackupStorageRegistry::for_profile(
            self.store.get_storage_profile(profile)?, self.store.get_storage_profile_secrets(profile)?,
        )?;
        let name = file.path.file_name().and_then(|s|s.to_str()).ok_or_else(||ZqlError::bad_request("备份文件名无效。"))?;
        let remote = storage.upload_atomic(&file.path,name).await?;
        let result = self.store.backup_uploaded(history.id,&remote)?;
        let _ = std::fs::remove_file(&file.path);
        Ok(result)
    }

    /// Explicitly NOT a restore drill — verifies file existence, readability, and tamper/truncation integrity.
    pub async fn verify_history(
        &self,
        history: &BackupHistoryRecord,
        actor: &str,
    ) -> ZqlResult<BackupVerificationResponse> {
        let file = self.materialize(history).await?;
        let (actual_size, actual_checksum, tail_bytes) = stream_file_sha256_and_tail(&file.path).await?;
        let size_ok = history
            .file_size
            .map(|exp| exp as u64 == actual_size)
            .unwrap_or(true);
        let hash_ok = history
            .checksum_sha256
            .as_deref()
            .map(|exp| exp.eq_ignore_ascii_case(&actual_checksum))
            .unwrap_or(true);

        let tail_str = String::from_utf8_lossy(&tail_bytes);
        let tail_hint = if tail_str.contains("-- End of ZQL Logical Backup") {
            Some("尾部包含完整逻辑备份结束标记".into())
        } else {
            Some("未检测到标准逻辑备份尾部标记（仅作提示，不作判据）".into())
        };

        let valid = size_ok && hash_ok;
        let message = if valid {
            "文件级校验通过：文件可读、大小与 SHA-256 校验和完全一致（注意：此校验并非恢复演练）。".into()
        } else {
            "文件级校验失败：备份文件大小或 SHA-256 校验和与记录不一致，文件可能已损坏或被截断！".into()
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_VERIFY".into(),
            connection_id: Some(history.connection_id),
            target: Some(format!("connection:{} backup_history:{}", history.connection_id, history.id)),
            detail: Some(format!("valid={valid}, size={actual_size}")),
            ..Default::default()
        });

        Ok(BackupVerificationResponse {
            history_id: history.id,
            valid,
            expected_size: history.file_size,
            actual_size,
            expected_checksum: history.checksum_sha256.clone(),
            actual_checksum,
            tail_hint,
            message,
        })
    }

    fn prune_retention(&self, task_id: i64, keep: usize) {
        if let Ok(history) = self.store.list_backup_history(Some(task_id), 200) {
            for old in history.into_iter().skip(keep) {
                if let Some(p) = old.file_path {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(40)
        .collect();
    if cleaned.is_empty() { "task".into() } else { cleaned }
}

/// Stream a potentially multi-GB backup file in 64 KiB chunks to compute byte length, SHA-256,
/// and the last 512 bytes for SQL tail-marker inspection without loading the full file into RAM.
async fn stream_file_sha256_and_tail(path: &Path) -> ZqlResult<(u64, String, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| ZqlError::bad_request(format!("备份文件不存在或无法读取：{e}")))?;
    let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut total_size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let mut tail: Vec<u8> = Vec::with_capacity(512);
    loop {
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| ZqlError::bad_request(format!("读取备份文件失败：{e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total_size += n as u64;
        if n >= 512 {
            tail.clear();
            tail.extend_from_slice(&buf[n - 512..n]);
        } else {
            let excess = (tail.len() + n).saturating_sub(512);
            if excess > 0 {
                tail.drain(..excess);
            }
            tail.extend_from_slice(&buf[..n]);
        }
    }
    Ok((total_size, format!("{:x}", hasher.finalize()), tail))
}

/// Extract PostgreSQL `nextval('...seq'::regclass)` sequence references from table DDL
/// and synthesize idempotent `CREATE SEQUENCE IF NOT EXISTS` statements so restores into
/// clean databases never fail with `42P01`.
pub(crate) fn pg_sequence_create_statements(ddl: &str) -> Vec<String> {
    let mut seqs: Vec<String> = Vec::new();
    let lower = ddl.to_ascii_lowercase();
    let mut search_from = 0usize;

    while let Some(rel_pos) = lower[search_from..].find("nextval(") {
        let start = search_from + rel_pos + "nextval(".len();
        let after = ddl[start..].trim_start();
        if let Some(after_quote) = after.strip_prefix('\'') {
            let mut seq_raw = String::new();
            let mut chars = after_quote.chars().peekable();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        seq_raw.push('\'');
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    seq_raw.push(c);
                }
            }
            if closed {
                let seq_trimmed = seq_raw.trim();
                if !seq_trimmed.is_empty() {
                    let formatted = format_pg_sequence_identifier(seq_trimmed);
                    let stmt = format!("CREATE SEQUENCE IF NOT EXISTS {formatted}");
                    if !seqs.contains(&stmt) {
                        seqs.push(stmt);
                    }
                }
            }
        }
        search_from = start;
    }
    seqs
}

fn format_pg_sequence_identifier(raw: &str) -> String {
    // Split optional schema.seq while respecting quoted identifiers like `"my.schema"."my_seq"`
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                chars.next();
                cur.push('"');
            } else {
                in_quotes = !in_quotes;
            }
        } else if c == '.' && !in_quotes {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
        .into_iter()
        .map(|p| format!("\"{}\"", p.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pg_nextval_sequences_for_clean_restore() {
        let ddl = r#"CREATE TABLE "public"."orders" (
    "id" integer NOT NULL DEFAULT nextval('orders_id_seq'::regclass),
    "code" bigint NOT NULL DEFAULT nextval('"analytics"."order_code_seq"'::regclass),
    "dup" integer DEFAULT nextval('orders_id_seq'::regclass)
);"#;
        let stmts = pg_sequence_create_statements(ddl);
        assert_eq!(
            stmts,
            vec![
                "CREATE SEQUENCE IF NOT EXISTS \"orders_id_seq\"",
                "CREATE SEQUENCE IF NOT EXISTS \"analytics\".\"order_code_seq\"",
            ]
        );
    }
}
