use crate::diff::compare_snapshot_drift;
use crate::i18n::diff_transfer as i18n;
use crate::i18n::diff_transfer::DiffTransferMsg;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
pub use zql_core::dto::ops::SchemaDriftResponse;
use zql_core::{ErrorCode, ObjectDetail, ZqlError, ZqlResult};
use zql_engine::EngineHub;
use zql_store::{
    AuditLogQuery, NewAuditEvent, SchemaSnapshotCaptureResult, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, Store,
};

type SnapshotCaptureLockMap = HashMap<(i64, String), Arc<tokio::sync::Mutex<()>>>;

/// Captures deduplicated schema snapshots (stripping `structure_version` before hashing)
/// and computes drift against live schema without generating destructive rollback DDL.
pub struct SchemaSnapshotService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    /// Segmented per-`(connection_id, normalized_schema)` async locks serializing
    /// capture-and-persist windows to prevent concurrent DDL snapshot reordering (P-07).
    capture_locks: Mutex<SnapshotCaptureLockMap>,
}

impl SchemaSnapshotService {
    pub fn new(store: Arc<Store>, engine: Arc<EngineHub>) -> Self {
        Self {
            store,
            engine,
            capture_locks: Mutex::new(HashMap::new()),
        }
    }

    fn capture_lock_for(
        &self,
        connection_id: i64,
        schema_name: &str,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let key = (connection_id, schema_name.trim().to_ascii_lowercase());
        let mut locks = self
            .capture_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if locks.len() > 256 {
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        locks
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub async fn capture(
        &self,
        connection_id: i64,
        schema_name: &str,
        label: Option<&str>,
        actor: &str,
    ) -> ZqlResult<(SchemaSnapshotCaptureResult, Vec<String>)> {
        let scope_lock = self.capture_lock_for(connection_id, schema_name);
        let _scope_guard = scope_lock.lock().await;

        let (details, warnings) = self.read_sorted_details(connection_id, schema_name).await?;
        let content = serde_json::to_string(&details)
            .map_err(|e| ZqlError::internal(i18n::format_snapshot_serialize_failed(e)))?;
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

        // Enforce retention pruning whenever a snapshot schedule target exists for this (connection, schema)
        let mut pruned = 0usize;
        if let Ok(targets) = self.store.snapshot_targets(connection_id)
            && let Some(target) = targets
                .into_iter()
                .find(|t| t.schema_name.eq_ignore_ascii_case(schema_name))
            && target.keep_snapshots > 0
        {
            pruned = self
                .store
                .prune_schema_snapshots(connection_id, schema_name, target.keep_snapshots as usize)
                .unwrap_or(0);
        }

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
            detail: Some(format!(
                "tables={}, deduplicated={}, pruned={pruned}",
                details.len(),
                res.deduplicated
            )),
            ..Default::default()
        });

        Ok((res, warnings))
    }

    /// Execute a scheduled snapshot target: capture, prune to `target.keep_snapshots`, and record run status.
    pub async fn run_target(
        &self,
        target: &SchemaSnapshotTargetRecord,
        actor: &str,
    ) -> ZqlResult<(SchemaSnapshotCaptureResult, Vec<String>, usize)> {
        match self
            .capture(
                target.connection_id,
                &target.schema_name,
                Some(DiffTransferMsg::SnapshotScheduledLabel.text()),
                actor,
            )
            .await
        {
            Ok((res, warnings)) => {
                let pruned = self.store.prune_schema_snapshots(
                    target.connection_id,
                    &target.schema_name,
                    target.keep_snapshots.max(1) as usize,
                )?;
                let msg = if res.deduplicated {
                    i18n::format_snapshot_unchanged_msg(target.keep_snapshots, pruned)
                } else {
                    i18n::format_snapshot_captured_msg(
                        res.snapshot.id,
                        res.snapshot.table_count,
                        pruned,
                    )
                };
                let _ =
                    self.store
                        .record_schema_snapshot_target_run(target.id, "SUCCESS", Some(&msg));
                Ok((res, warnings, pruned))
            }
            Err(err) => {
                let _ = self.store.record_schema_snapshot_target_run(
                    target.id,
                    "FAILED",
                    Some(&err.message),
                );
                Err(err)
            }
        }
    }

    pub fn prune(
        &self,
        connection_id: i64,
        schema_name: &str,
        keep_snapshots: usize,
    ) -> ZqlResult<usize> {
        self.store
            .prune_schema_snapshots(connection_id, schema_name, keep_snapshots)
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

    /// Delete a stored schema snapshot and append a `SCHEMA_SNAPSHOT_DELETE` audit event.
    pub fn delete(&self, snapshot_id: i64, actor: &str) -> ZqlResult<()> {
        let snap = self.store.get_schema_snapshot(snapshot_id)?;
        self.store.delete_schema_snapshot(snapshot_id)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SCHEMA_SNAPSHOT_DELETE".into(),
            connection_id: Some(snap.connection_id),
            target: Some(format!("schema_snapshot:{snapshot_id}")),
            detail: Some(format!("schema={}, snapshotId={snapshot_id}", snap.schema_name)),
            ..Default::default()
        });
        Ok(())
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
        let tz = crate::timezone::parse_timezone(Some(schedule_zone))?;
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
        &self,
        connection_id: i64,
        baseline_id: i64,
        target_id: Option<i64>,
        actor: &str,
    ) -> ZqlResult<SchemaDriftResponse> {
        let baseline = self.store.get_schema_snapshot(baseline_id)?;
        if baseline.connection_id != connection_id {
            return Err(ZqlError::bad_request(
                DiffTransferMsg::SnapshotBaselineWrongConnection.text(),
            ));
        }
        let target = target_id
            .map(|id| self.store.get_schema_snapshot(id))
            .transpose()?;
        let baseline_tables: Vec<ObjectDetail> = serde_json::from_str(&baseline.content)
            .map_err(|e| ZqlError::internal(i18n::format_snapshot_parse_failed(e)))?;
        let (live_tables, warnings) = if let Some(other) = &target {
            if other.connection_id != connection_id || other.schema_name != baseline.schema_name {
                return Err(ZqlError::bad_request(
                    DiffTransferMsg::SnapshotDifferentScope.text(),
                ));
            }
            let tables = serde_json::from_str(&other.content).map_err(|_| {
                ZqlError::internal(DiffTransferMsg::SnapshotParseTargetFailed.text())
            })?;
            (tables, Vec::new())
        } else {
            self.read_sorted_details(connection_id, &baseline.schema_name)
                .await?
        };
        // Chronological comparison: baseline -> current (live/target), intentionally emitting NO rollback DDL!
        let diff = compare_snapshot_drift(&baseline_tables, &live_tables);

        let audit_events = self
            .store
            .query_audit_logs(&AuditLogQuery {
                connection_id: Some(connection_id),
                from_ms: chrono::DateTime::parse_from_rfc3339(&baseline.captured_at)
                    .ok()
                    .map(|t| t.timestamp_millis()),
                to_ms: target
                    .as_ref()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s.captured_at).ok())
                    .map(|t| t.timestamp_millis()),
                limit: Some(50),
                ..Default::default()
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|a| is_drift_relevant_audit_action(&a.action))
            .collect::<Vec<_>>();

        let audit_notice = if audit_events.is_empty() {
            DiffTransferMsg::SnapshotAuditNoneFound.text().into()
        } else {
            i18n::format_snapshot_audit_found(audit_events.len())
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
        let ns = if schema_name.is_empty() {
            None
        } else {
            Some(schema_name)
        };
        let objs = self
            .engine
            .metadata
            .list_all_objects(connection_id, ns)
            .await?;
        let base: Vec<_> = objs
            .into_iter()
            .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
            .collect();
        if base.len() > 500 {
            return Err(
                ZqlError::bad_request(DiffTransferMsg::SnapshotTooManyTables.text()).with_details(
                    serde_json::json!({ "code": ErrorCode::SchemaSnapshotTooManyTables }),
                ),
            );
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
                    warnings.push(i18n::format_snapshot_read_table_failed(&o.name, &e.message));
                }
            }
        }
        details.sort_by_key(|a| a.name.to_lowercase());
        Ok((details, warnings))
    }
}

pub(crate) fn is_drift_relevant_audit_action(action: &str) -> bool {
    matches!(
        action,
        "TABLE_CREATE"
            | "TABLE_DESIGN_EXECUTE"
            | "TABLE_RENAME"
            | "TABLE_DROP"
            | "TABLE_PROPERTIES_UPDATE"
            | "SCHEMA_DIFF"
            | "SQL_FILE_START"
            | "SQL_FILE_SUCCESS"
            | "SQL_EXECUTE"
            | "SQL_EXECUTE_SCRIPT"
            | "RESTORE_START"
            | "RESTORE_SUCCESS"
            | "MIGRATION_START"
            | "MIGRATION_COMPLETE"
            | "MIGRATION_CREATE_SCHEMA"
            | "OBJECT_CREATE"
            | "OBJECT_REPLACE"
            | "OBJECT_DROP"
            | "OBJECT_DDL_EXECUTE"
            | "DDL_EXECUTE"
    ) || action.starts_with("SCHEMA_OBJECT_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_store::{AppHome, CryptoService};

    #[tokio::test]
    async fn capture_locks_serialize_same_connection_schema_and_separate_distinct_schemas() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AppHome::new(dir.path().to_path_buf());
        let crypto = Arc::new(CryptoService::new("snapshot-test-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("store"));
        let engine = Arc::new(EngineHub::new(
            store.clone(),
            Arc::new(zql_dialects::DialectRegistry::default()),
        ));
        let svc = SchemaSnapshotService::new(store, engine);

        let l1 = svc.capture_lock_for(7, "public");
        let l2 = svc.capture_lock_for(7, "PUBLIC");
        let l3 = svc.capture_lock_for(7, "analytics");
        let l4 = svc.capture_lock_for(8, "public");

        assert!(
            Arc::ptr_eq(&l1, &l2),
            "same connection+schema (case-insensitive) must share lock"
        );
        assert!(
            !Arc::ptr_eq(&l1, &l3),
            "different schemas must not block each other"
        );
        assert!(
            !Arc::ptr_eq(&l1, &l4),
            "different connections must not block each other"
        );

        let guard = l1.lock().await;
        assert!(
            l2.try_lock().is_err(),
            "second caller on same key must wait"
        );
        assert!(
            l3.try_lock().is_ok(),
            "distinct schema must acquire immediately"
        );
        drop(guard);
        assert!(l2.try_lock().is_ok(), "released lock becomes acquirable");
    }
}
