use super::*;

pub enum MigrationTask {
    Direct(DirectMigrationRequest),
    Export(ExportArtifactRequest),
    Import(ImportArtifactRequest),
}

impl MigrationEngine {
    /// 等待连接检查、任务落库和取消令牌注册完成，执行阶段继续在后台运行。
    pub async fn submit(self: &Arc<Self>, task: MigrationTask) -> ZqlResult<MigrationJobRecord> {
        let service = self.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let worker = crate::i18n::spawn_with_current_locale(async move {
            match task {
                MigrationTask::Direct(req) => {
                    service.start_direct_migration_run(req, Some(tx)).await
                }
                MigrationTask::Export(req) => service.export_to_artifact_run(req, Some(tx)).await,
                MigrationTask::Import(req) => service.import_from_artifact_run(req, Some(tx)).await,
            }
        });
        match rx.await {
            Ok(job) => Ok(job),
            Err(_) => worker
                .await
                .map_err(|_| ZqlError::internal(MigrationMsg::SubmitStartFailed.text()))?
                .map(|r| r.job),
        }
    }
}

/// 处理连接错误、文件错误等提前返回的路径，不覆盖正常完成的任务。
pub(super) struct RunningJob {
    store: Arc<Store>,
    id: i64,
    pub(super) cancel: Option<CancellationToken>,
}
impl RunningJob {
    pub(super) fn new(store: &Arc<Store>, id: i64) -> Self {
        Self {
            store: store.clone(),
            id,
            cancel: None,
        }
    }
}
impl Drop for RunningJob {
    fn drop(&mut self) {
        let status = if self
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            "CANCELLED"
        } else {
            "FAILED"
        };
        let _=self.store.with_conn(|conn|{
            conn.execute("UPDATE migration_job SET status=?1,phase='DONE',finished_at=?2 WHERE id=?3 AND status='RUNNING'",
                params![status,Utc::now().to_rfc3339(),self.id]).map_err(sqlite_err)?;
            Ok(())
        });
    }
}
