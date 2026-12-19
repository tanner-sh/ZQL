use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use chrono::Utc;
use mdd_core::cron_eval::{parse_timezone, CronSchedule};
use mdd_core::{
    ErrorCode, ExecutionGuard, ExportFormat, MddError, MddResult,
};
use mdd_dialects::SqlClassifier;
use mdd_engine::{EngineHub, QueryExportRequest};
use mdd_store::{NewAuditEvent, ScheduledQueryRecord, ScheduledQueryRunRecord, Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

pub const DEFAULT_KEEP_EXPORT_FILES: usize = 30;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryCreateRequest {
    pub connection_id: i64,
    pub name: String,
    pub sql_text: String,
    pub export_format: ExportFormat,
    pub cron: String,
    pub schedule_zone: Option<String>,
    pub enabled: bool,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

pub struct ScheduledQueryService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    coordinator: Arc<BackgroundTaskCoordinator>,
    keep_files: usize,
}

impl ScheduledQueryService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        coordinator: Arc<BackgroundTaskCoordinator>,
    ) -> Self {
        Self {
            store,
            engine,
            coordinator,
            keep_files: DEFAULT_KEEP_EXPORT_FILES,
        }
    }

    pub fn with_keep_files(mut self, keep: usize) -> Self {
        self.keep_files = keep.max(1);
        self
    }

    /// Create a scheduled export task: validates single read-only SELECT, cron/tz, and prod confirmation at creation time!
    pub fn create(&self, req: &ScheduledQueryCreateRequest) -> MddResult<ScheduledQueryRecord> {
        let profile = self.store.get_connection(req.connection_id)?;
        if !SqlClassifier::is_readonly_query(&req.sql_text, profile.db_type) {
            return Err(MddError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                "定时导出仅允许保存单条只读查询语句。",
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;
        CronSchedule::parse(&req.cron)?;
        let tz = parse_timezone(req.schedule_zone.as_deref())?;
        let prod_confirmed = profile.environment == mdd_core::Environment::Prod;

        let saved = self.store.create_scheduled_query(
            req.connection_id,
            &req.name,
            &req.sql_text,
            req.export_format.extension(),
            &req.cron,
            tz.name(),
            req.enabled,
            prod_confirmed,
        )?;
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEDULED_QUERY_CREATE".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} scheduled_query:{}", profile.id, req.name)),
            detail: Some(format!("cron={}, format={:?}", req.cron, req.export_format)),
            ..Default::default()
        });
        Ok(saved)
    }

    /// Run a scheduled export task immediately, writing file under `<home>/exports/task_<id>/` and pruning old files.
    pub async fn run_now(
        &self,
        task: &ScheduledQueryRecord,
        actor: &str,
    ) -> MddResult<ScheduledQueryRunRecord> {
        let profile = self.store.get_connection(task.connection_id)?;
        let format = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);

        let op_id = format!("sched_query:{}:{}", task.id, Utc::now().timestamp_millis());
        let _op_guard = self
            .coordinator
            .register_guarded(
                &op_id,
                OperationKind::ScheduledQuery,
                Some(task.connection_id),
                &task.name,
                1,
            )
            .await?;

        let started_at = Utc::now().to_rfc3339();
        let prod_confirm = if task.production_confirmed {
            Some(profile.name.clone())
        } else {
            None
        };

        let export_res = self
            .engine
            .data_edit
            .export_query(&QueryExportRequest {
                connection_id: task.connection_id,
                schema_name: None,
                sql: task.sql_text.clone(),
                format,
                target_table: Some("export_result".into()),
                csv_bom: true,
                max_rows: Some(100_000),
                production_confirmation: prod_confirm,
                actor: Some(actor.into()),
            })
            .await;

        let task_dir = self.task_export_dir(task.id);
        let run = match export_res {
            Ok(art) => {
                std::fs::create_dir_all(&task_dir)
                    .map_err(|e| MddError::internal(format!("创建导出产物目录失败：{e}")))?;
                let file_name = format!(
                    "export_{}_{}.{}",
                    task.id,
                    Utc::now().format("%Y%m%d_%H%M%S_%3f"),
                    format.extension()
                );
                let file_path = task_dir.join(&file_name);
                std::fs::write(&file_path, &art.bytes)
                    .map_err(|e| MddError::internal(format!("写入导出文件失败：{e}")))?;

                self.prune_old_files(&task_dir);

                ScheduledQueryRunRecord {
                    id: 0,
                    task_id: task.id,
                    connection_id: task.connection_id,
                    task_name: task.name.clone(),
                    status: "SUCCESS".into(),
                    message: Some(format!("已导出 {} 行", art.row_count)),
                    started_at,
                    finished_at: Some(Utc::now().to_rfc3339()),
                    file_name: Some(file_name),
                    file_path: Some(file_path.display().to_string()),
                    file_size: Some(art.bytes.len() as i64),
                }
            }
            Err(err) => ScheduledQueryRunRecord {
                id: 0,
                task_id: task.id,
                connection_id: task.connection_id,
                task_name: task.name.clone(),
                status: "FAILED".into(),
                message: Some(err.message),
                started_at,
                finished_at: Some(Utc::now().to_rfc3339()),
                file_name: None,
                file_path: None,
                file_size: None,
            },
        };

        let saved = self.store.insert_scheduled_query_run(&run)?;
        _op_guard.finish();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEDULED_QUERY_RUN".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!("connection:{} scheduled_query:{}", task.connection_id, task.name)),
            detail: saved.message.clone(),
            ..Default::default()
        });

        Ok(saved)
    }

    pub fn task_export_dir(&self, task_id: i64) -> PathBuf {
        self.store.home().exports_dir().join(format!("task_{task_id}"))
    }

    fn prune_old_files(&self, dir: &PathBuf) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                Some((mtime, e.path()))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        for (_, old_path) in files.into_iter().skip(self.keep_files) {
            let _ = std::fs::remove_file(old_path);
        }
    }
}
