use crate::diff::{compare_object_details, SchemaDiffResponse};
use zql_core::{AuditLogEntry, ErrorCode, ZqlError, ZqlResult, ObjectDetail};
use zql_engine::EngineHub;
use zql_store::{
    AuditLogQuery, NewAuditEvent, SchemaSnapshotCaptureResult, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDriftResponse {
    pub baseline_id: i64,
    pub captured_at: String,
    pub diff: SchemaDiffResponse,
    pub warnings: Vec<String>,
    pub audit_events: Vec<AuditLogEntry>,
    pub audit_notice: String,
}

/// Captures deduplicated schema snapshots (stripping `structure_version` before hashing)
/// and computes drift against live schema without generating destructive rollback DDL.
pub struct SchemaSnapshotService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
}

impl SchemaSnapshotService {
    pub fn new(store: Arc<Store>, engine: Arc<EngineHub>) -> Self {
        Self { store, engine }
    }

    pub async fn capture(
        &self,
        connection_id: i64,
        schema_name: &str,
        label: Option<&str>,
        actor: &str,
    ) -> ZqlResult<(SchemaSnapshotCaptureResult, Vec<String>)> {
        let (details, warnings) = self.read_sorted_details(connection_id, schema_name).await?;
        let content = serde_json::to_string(&details)
            .map_err(|e| ZqlError::internal(format!("序列化结构快照失败：{e}")))?;
        let checksum = format!("{:x}", Sha256::digest(content.as_bytes()));

        let res = self.store.capture_schema_snapshot(
            connection_id,
            schema_name,
            label,
            details.len() as i64,
            &checksum,
            &content,
            actor,
        )?;

        let action = if res.deduplicated {
            "SCHEMA_SNAPSHOT_UNCHANGED"
        } else {
            "SCHEMA_SNAPSHOT_CAPTURE"
        };
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: action.into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} schema:{schema_name}")),
            detail: Some(format!("tables={}, deduplicated={}", details.len(), res.deduplicated)),
            ..Default::default()
        });

        Ok((res, warnings))
    }

    pub fn timeline(
        &self,
        connection_id: i64,
        schema_name: Option<&str>,
        limit: usize,
    ) -> ZqlResult<Vec<SchemaSnapshotRecord>> {
        self.store
            .list_schema_snapshots(connection_id, schema_name, limit)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_target(
        &self,
        connection_id: i64,
        schema_name: &str,
        cron: &str,
        schedule_zone: &str,
        enabled: bool,
        keep_snapshots: i32,
        actor: &str,
    ) -> ZqlResult<SchemaSnapshotTargetRecord> {
        zql_core::cron_eval::CronSchedule::parse(cron)?;
        let tz = zql_core::cron_eval::parse_timezone(Some(schedule_zone))?;
        let rec = self.store.upsert_schema_snapshot_target(
            connection_id,
            schema_name,
            cron,
            tz.name(),
            enabled,
            keep_snapshots.clamp(1, 200),
        )?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEMA_SNAPSHOT_TARGET_SAVE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} schema:{schema_name}")),
            detail: Some(format!("cron={cron}, keep={keep_snapshots}")),
            ..Default::default()
        });
        Ok(rec)
    }

    /// Compare a stored baseline snapshot against the current live schema using the exact same
    /// comparison logic as `SchemaDiffService`, intentionally emitting NO rollback DDL.
    pub async fn drift(
        &self,
        connection_id: i64,
        baseline_id: i64,
        actor: &str,
    ) -> ZqlResult<SchemaDriftResponse> {
        self.drift_to(connection_id, baseline_id, None, actor).await
    }

    pub async fn drift_to(
        &self, connection_id: i64, baseline_id: i64, target_id: Option<i64>, actor: &str,
    ) -> ZqlResult<SchemaDriftResponse> {
        let baseline = self.store.get_schema_snapshot(baseline_id)?;
        if baseline.connection_id != connection_id {
            return Err(ZqlError::bad_request("基线快照不属于当前连接。"));
        }
        let target = target_id.map(|id| self.store.get_schema_snapshot(id)).transpose()?;
        let baseline_tables: Vec<ObjectDetail> = serde_json::from_str(&baseline.content)
            .map_err(|e| ZqlError::internal(format!("解析快照内容失败：{e}")))?;
        let (live_tables, warnings) = if let Some(other) = &target {
            if other.connection_id != connection_id || other.schema_name != baseline.schema_name {
                return Err(ZqlError::bad_request("两个快照应来自同一连接及命名空间。"));
            }
            let tables = serde_json::from_str(&other.content)
                .map_err(|_| ZqlError::internal("解析目标快照失败。"))?;
            (tables, Vec::new())
        } else {
            self.read_sorted_details(connection_id, &baseline.schema_name).await?
        };
        // Source = live_tables, Target = baseline_tables, dialect = None (intentionally NO rollback DDL!)
        let diff = compare_object_details(&live_tables, &baseline_tables, None, None)?;

        let audit_events = self
            .store
            .query_audit_logs(&AuditLogQuery {
                connection_id: Some(connection_id),
                from_ms: chrono::DateTime::parse_from_rfc3339(&baseline.captured_at).ok().map(|t|t.timestamp_millis()),
                to_ms: target.as_ref().and_then(|s|chrono::DateTime::parse_from_rfc3339(&s.captured_at).ok()).map(|t|t.timestamp_millis()),
                limit: Some(50),
                ..Default::default()
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|a| {
                matches!(
                    a.action.as_str(),
                    "TABLE_CREATE" | "TABLE_DESIGN_EXECUTE" | "TABLE_RENAME" | "TABLE_DROP" | "TABLE_PROPERTIES_UPDATE"
                )
            })
            .collect::<Vec<_>>();

        let audit_notice = if audit_events.is_empty() {
            "审计记录中未找到经由本工具发起的结构变更 —— 这表示变更不是从 ZQL 发起的，不代表没人改过库。".into()
        } else {
            format!("以下 {} 条记录为经由本工具发起的结构变更线索（外部客户端变更不在此列）。", audit_events.len())
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEMA_DRIFT".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} snapshot:{baseline_id}")),
            detail: Some(format!(
                "added={}, modified={}, removed={}",
                diff.added_tables, diff.modified_tables, diff.removed_tables
            )),
            ..Default::default()
        });

        Ok(SchemaDriftResponse {
            baseline_id,
            captured_at: baseline.captured_at,
            diff,
            warnings,
            audit_events,
            audit_notice,
        })
    }

    async fn read_sorted_details(
        &self,
        connection_id: i64,
        schema_name: &str,
    ) -> ZqlResult<(Vec<ObjectDetail>, Vec<String>)> {
        let ns = if schema_name.is_empty() { None } else { Some(schema_name) };
        let objs = self.engine.metadata.list_all_objects(connection_id, ns).await?;
        let base: Vec<_> = objs
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .collect();
        if base.len() > 500 {
            return Err(ZqlError::bad_request("单次快照采集最多支持 500 张表。")
                .with_details(serde_json::json!({ "code": ErrorCode::SchemaSnapshotTooManyTables })));
        }

        let mut details = Vec::with_capacity(base.len());
        let mut warnings = Vec::new();
        for o in base {
            match self
                .engine
                .metadata
                .object_detail(connection_id, o.schema_name.as_deref().or(ns), &o.name)
                .await
            {
                Ok(mut d) => {
                    // MUST strip structure_version before hashing so identical schemas deduplicate!
                    d.structure_version.clear();
                    details.push(d);
                }
                Err(e) => {
                    warnings.push(format!("未能读取表「{}」的结构（快照不完整）：{}", o.name, e.message));
                }
            }
        }
        details.sort_by_key(|a| a.name.to_lowercase());
        Ok((details, warnings))
    }
}
