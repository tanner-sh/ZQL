use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use zql_core::cron_eval::{CronSchedule, parse_timezone};
use zql_core::{ErrorCode, ExecutionGuard, ExportFormat, ZqlError, ZqlResult};
use zql_dialects::SqlClassifier;
use zql_engine::{EngineHub, QueryExportRequest};
use zql_store::{NewAuditEvent, ScheduledQueryRecord, ScheduledQueryRunRecord, Store};

pub const DEFAULT_KEEP_EXPORT_FILES: usize = 30;

fn default_format() -> ExportFormat {
    ExportFormat::Csv
}

fn deserialize_format<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ExportFormat, D::Error> {
    let value = Option::<String>::deserialize(d)?.unwrap_or_else(|| "csv".into());
    ExportFormat::from_str(&value).map_err(serde::de::Error::custom)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryCreateRequest {
    pub connection_id: i64,
    pub name: String,
    #[serde(alias = "sql")]
    pub sql_text: String,
    #[serde(default = "default_format", deserialize_with = "deserialize_format")]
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
    pub fn create(&self, req: &ScheduledQueryCreateRequest) -> ZqlResult<ScheduledQueryRecord> {
        self.save(None, req)
    }

    pub fn save(
        &self,
        id: Option<i64>,
        req: &ScheduledQueryCreateRequest,
    ) -> ZqlResult<ScheduledQueryRecord> {
        if req.name.trim().is_empty() {
            return Err(ZqlError::bad_request("任务名称不能为空。"));
        }
        let profile = self.store.get_connection(req.connection_id)?;
        if !SqlClassifier::is_readonly_query(&req.sql_text, profile.db_type) {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                "定时导出仅允许保存单条只读查询语句。",
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;
        CronSchedule::parse(&req.cron)?;
        let tz = parse_timezone(req.schedule_zone.as_deref())?;
        let prod_confirmed = profile.environment == zql_core::Environment::Prod;

        let saved = if let Some(id) = id {
            let mut task = self.store.get_scheduled_query(id)?;
            if task.connection_id != req.connection_id {
                return Err(ZqlError::bad_request("不能改变定时任务所属的连接。"));
            }
            task.name = req.name.clone();
            task.sql_text = req.sql_text.clone();
            task.export_format = req.export_format.extension().into();
            task.cron = req.cron.clone();
            task.schedule_zone = tz.name().into();
            task.enabled = req.enabled;
            task.production_confirmed = prod_confirmed;
            self.store.update_scheduled_query(&task)?
        } else {
            self.store.create_scheduled_query(
                req.connection_id,
                &req.name,
                &req.sql_text,
                req.export_format.extension(),
                &req.cron,
                tz.name(),
                req.enabled,
                prod_confirmed,
            )?
        };
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: if id.is_some() {
                "SCHEDULED_QUERY_UPDATE"
            } else {
                "SCHEDULED_QUERY_CREATE"
            }
            .into(),
            connection_id: Some(profile.id),
            target: Some(format!(
                "connection:{} scheduled_query:{}",
                profile.id, req.name
            )),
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
    ) -> ZqlResult<ScheduledQueryRunRecord> {
        let profile = self.store.get_connection(task.connection_id)?;
        let format = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);

        let op_id = format!("sched_query:{}", task.id);
        let op_guard = self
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
            .export_query_cancellable(
                &QueryExportRequest {
                    connection_id: task.connection_id,
                    schema_name: None,
                    sql: task.sql_text.clone(),
                    format,
                    target_table: Some("export_result".into()),
                    csv_bom: true,
                    max_rows: Some(100_000),
                    production_confirmation: prod_confirm,
                    actor: Some(actor.into()),
                },
                op_guard.cancel_token(),
            )
            .await;

        let task_dir = self.task_export_dir(task.id);
        let run = export_res
            .and_then(|art| {
                if op_guard.is_cancelled() {
                    return Err(ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        "定时导出已取消。",
                    ));
                }
                if art.truncated {
                    return Err(ZqlError::bad_request(format!(
                        "查询结果超过 {} 行上限，未生成导出文件。请缩小查询范围。",
                        art.row_limit.unwrap_or(art.row_count)
                    )));
                }
                std::fs::create_dir_all(&task_dir)
                    .map_err(|e| ZqlError::internal(format!("创建导出产物目录失败：{e}")))?;
                let file_name = format!(
                    "export_{}_{}.{}",
                    task.id,
                    Utc::now().format("%Y%m%d_%H%M%S_%3f"),
                    format.extension()
                );
                let file_path = task_dir.join(&file_name);
                let part_path = task_dir.join(format!(".{file_name}.part"));
                if let Err(e) = (|| -> std::io::Result<()> {
                    use std::io::Write;
                    let mut f = std::fs::File::create(&part_path)?;
                    f.write_all(&art.bytes)?;
                    f.flush()?;
                    drop(f);
                    std::fs::rename(&part_path, &file_path)?;
                    Ok(())
                })() {
                    let _ = std::fs::remove_file(&part_path);
                    return Err(ZqlError::internal(format!("写入导出文件失败：{e}")));
                }

                self.prune_old_files(&task_dir);

                Ok(ScheduledQueryRunRecord {
                    id: 0,
                    task_id: task.id,
                    connection_id: task.connection_id,
                    task_name: task.name.clone(),
                    status: "SUCCESS".into(),
                    message: Some(format!("已导出 {} 行", art.row_count)),
                    started_at: started_at.clone(),
                    finished_at: Some(Utc::now().to_rfc3339()),
                    file_name: Some(file_name),
                    file_path: Some(file_path.display().to_string()),
                    file_size: Some(art.bytes.len() as i64),
                })
            })
            .unwrap_or_else(|err| ScheduledQueryRunRecord {
                id: 0,
                task_id: task.id,
                connection_id: task.connection_id,
                task_name: task.name.clone(),
                status: if op_guard.is_cancelled() {
                    "CANCELLED"
                } else {
                    "FAILED"
                }
                .into(),
                message: Some(err.message),
                started_at,
                finished_at: Some(Utc::now().to_rfc3339()),
                file_name: None,
                file_path: None,
                file_size: None,
            });

        let saved = self.store.insert_scheduled_query_run(&run)?;
        op_guard.finish();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEDULED_QUERY_RUN".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!(
                "connection:{} scheduled_query:{}",
                task.connection_id, task.name
            )),
            detail: saved.message.clone(),
            ..Default::default()
        });

        Ok(saved)
    }

    pub fn task_export_dir(&self, task_id: i64) -> PathBuf {
        self.store
            .home()
            .exports_dir()
            .join(format!("task_{task_id}"))
    }

    /// Delete a scheduled query task safely: rejects deletion while a run is active, removes the DB
    /// record, cleans up `<home>/exports/task_<id>/`, and records a `SCHEDULED_QUERY_DELETE` audit event.
    pub fn delete(&self, task_id: i64, actor: &str) -> ZqlResult<()> {
        if self.coordinator.is_active(&format!("sched_query:{task_id}")) {
            return Err(ZqlError::conflict(
                ErrorCode::ExportAlreadyRunning,
                "定时导出任务正在运行中，请先取消后再删除。",
            ));
        }
        let task = self.store.get_scheduled_query(task_id)?;
        let active_db_run = self
            .store
            .list_scheduled_query_runs(task_id, 20)?
            .into_iter()
            .any(|r| {
                matches!(
                    r.status.to_ascii_uppercase().as_str(),
                    "RUNNING" | "QUEUED"
                )
            });
        if active_db_run {
            return Err(ZqlError::conflict(
                ErrorCode::ExportAlreadyRunning,
                "定时导出任务存在运行中的执行记录，无法删除。",
            ));
        }
        self.store.delete_scheduled_query(task_id)?;
        let dir = self.task_export_dir(task_id);
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEDULED_QUERY_DELETE".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!(
                "connection:{} scheduled_query:{}",
                task.connection_id, task.name
            )),
            detail: Some(format!("taskId={task_id}")),
            ..Default::default()
        });
        Ok(())
    }

    fn prune_old_files(&self, dir: &PathBuf) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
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
