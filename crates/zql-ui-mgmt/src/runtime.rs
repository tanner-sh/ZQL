use crate::i18n::settings::SettingsMsg;
use chrono::Utc;
use gpui_kit::{AsyncWindowContext, Entity, WeakEntity, Window};
use zql_core::{ConnectionPermission, ConnectionProfile, Environment, ZqlError, ZqlResult};
use zql_store::{
    AppAccessTokenRecord, ConnectionAccessGrantRecord, ConnectionAccessPolicyRecord,
    NewAuditEvent, RestoreJobRecord, ScheduledQueryRecord, ScheduledQueryRunRecord,
    SchemaSnapshotTargetRecord, Store, hash_password_argon2,
};
use zql_ui_shell::{AppState, ConfirmationPrompt, ConfirmationResult};
use rusqlite::{OptionalExtension, params};
use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::{Handle, Runtime};

static FALLBACK_RT: OnceLock<Runtime> = OnceLock::new();

pub fn tokio_handle() -> Handle {
    if let Ok(handle) = Handle::try_current() {
        return handle;
    }
    FALLBACK_RT
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("zql-ui-mgmt-tokio")
                .build()
                .expect("failed to start zql-ui-mgmt tokio runtime")
        })
        .handle()
        .clone()
}

pub async fn run_on_tokio<F, T>(fut: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    tokio_handle()
        .spawn(fut)
        .await
        .expect("management background task panicked")
}

pub async fn request_confirmation(
    app_state: Entity<AppState>,
    prompt: ConfirmationPrompt,
    cx: &mut AsyncWindowContext,
) -> Option<ConfirmationResult> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app_state.update(cx, |state, cx| {
        state.open_confirmation(prompt, tx, cx);
    });
    rx.await.ok().flatten()
}

pub async fn ensure_production_confirmation(
    app_state: Entity<AppState>,
    profile: Option<ConnectionProfile>,
    action_label: impl Into<String>,
    detail: Option<String>,
    cx: &mut AsyncWindowContext,
) -> ZqlResult<Option<String>> {
    let Some(conn) = profile else {
        return Ok(None);
    };
    if conn.environment != Environment::Prod {
        return Ok(None);
    }
    let prompt = ConfirmationPrompt::Production {
        connection_name: conn.name.clone(),
        action_label: action_label.into(),
        detail,
    };
    let locale = app_state.read_with(cx, |s, _| s.locale());
    match request_confirmation(app_state, prompt, cx).await {
        Some(res) => Ok(Some(res.typed_text)),
        None => Err(ZqlError::bad_request(
            SettingsMsg::RuntimeProdCancelled.get(locale),
        )),
    }
}

pub fn update_weak<T: 'static>(
    weak: &WeakEntity<T>,
    cx: &mut AsyncWindowContext,
    f: impl FnOnce(&mut T, &mut Window, &mut gpui_kit::Context<T>),
) {
    let _ = weak.update_in(cx, f);
}

// ---------------------------------------------------------------------------
// Store Query Helpers for Management Panels (read/write via Store::with_conn)
// ---------------------------------------------------------------------------

pub fn list_restore_jobs(store: &Store, limit: usize) -> ZqlResult<Vec<RestoreJobRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, source_kind, source_id, source_name, source_file_path, source_checksum,
                        file_format, source_db_type, target_connection_id, target_db_type,
                        conflict_mode, namespace_mapping, status, phase, progress_current,
                        progress_total, message, cancel_requested, actor, started_at, finished_at, created_at
                 FROM restore_job ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(RestoreJobRecord {
                    id: r.get(0)?,
                    source_kind: r.get(1)?,
                    source_id: r.get(2)?,
                    source_name: r.get(3)?,
                    source_file_path: r.get(4)?,
                    source_checksum: r.get(5)?,
                    file_format: r.get(6)?,
                    source_db_type: r.get(7)?,
                    target_connection_id: r.get(8)?,
                    target_db_type: r.get(9)?,
                    conflict_mode: r.get(10)?,
                    namespace_mapping: r.get(11)?,
                    status: r.get(12)?,
                    phase: r.get(13)?,
                    progress_current: r.get(14)?,
                    progress_total: r.get(15)?,
                    message: r.get(16)?,
                    cancel_requested: r.get::<_, i64>(17)? != 0,
                    actor: r.get(18)?,
                    started_at: r.get(19)?,
                    finished_at: r.get(20)?,
                    created_at: r.get(21)?,
                })
            })
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| ZqlError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

pub fn delete_backup_history(store: &Store, history_id: i64) -> ZqlResult<()> {
    store.with_conn(|conn| {
        conn.execute("DELETE FROM backup_history WHERE id = ?1", params![history_id])
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })
}

pub fn list_snapshot_targets(
    store: &Store,
    connection_id: i64,
) -> ZqlResult<Vec<SchemaSnapshotTargetRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                        last_run_at, last_status, last_message, created_at, updated_at
                 FROM schema_snapshot_target WHERE connection_id = ?1 ORDER BY schema_name ASC",
            )
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![connection_id], |r| {
                Ok(SchemaSnapshotTargetRecord {
                    id: r.get(0)?,
                    connection_id: r.get(1)?,
                    schema_name: r.get(2)?,
                    cron: r.get(3)?,
                    schedule_zone: r.get(4)?,
                    enabled: r.get::<_, i64>(5)? != 0,
                    keep_snapshots: r.get(6)?,
                    last_run_at: r.get(7)?,
                    last_status: r.get(8)?,
                    last_message: r.get(9)?,
                    created_at: r.get(10)?,
                    updated_at: r.get(11)?,
                })
            })
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| ZqlError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

pub fn delete_snapshot_target(store: &Store, target_id: i64) -> ZqlResult<()> {
    store.with_conn(|conn| {
        conn.execute(
            "DELETE FROM schema_snapshot_target WHERE id = ?1",
            params![target_id],
        )
        .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })
}

pub fn delete_schema_snapshot(store: &Store, snapshot_id: i64) -> ZqlResult<()> {
    let conn_id = store
        .get_schema_snapshot(snapshot_id)
        .ok()
        .map(|s| s.connection_id);
    store.delete_schema_snapshot(snapshot_id)?;
    let _ = store.append_audit_log(&NewAuditEvent {
        actor: "desktop".into(),
        action: "SCHEMA_SNAPSHOT_DELETE".into(),
        connection_id: conn_id,
        target: Some(format!("schema_snapshot:{snapshot_id}")),
        detail: Some(format!("deleted snapshot #{snapshot_id}")),
        ..Default::default()
    });
    Ok(())
}

pub fn list_scheduled_queries(
    store: &Store,
    connection_id: Option<i64>,
) -> ZqlResult<Vec<ScheduledQueryRecord>> {
    store.with_conn(|conn| {
        let mut out = Vec::new();
        if let Some(cid) = connection_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                            enabled, production_confirmed, last_run_at, last_status, last_message,
                            last_file, created_at, updated_at
                     FROM scheduled_query WHERE connection_id = ?1 ORDER BY id DESC",
                )
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            let rows = stmt
                .query_map(params![cid], map_scheduled_query)
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| ZqlError::internal(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                            enabled, production_confirmed, last_run_at, last_status, last_message,
                            last_file, created_at, updated_at
                     FROM scheduled_query ORDER BY id DESC",
                )
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            let rows = stmt
                .query_map([], map_scheduled_query)
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| ZqlError::internal(e.to_string()))?);
            }
        }
        Ok(out)
    })
}

fn map_scheduled_query(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledQueryRecord> {
    Ok(ScheduledQueryRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        name: r.get(2)?,
        sql_text: r.get(3)?,
        export_format: r.get(4)?,
        cron: r.get(5)?,
        schedule_zone: r.get(6)?,
        enabled: r.get::<_, i64>(7)? != 0,
        production_confirmed: r.get::<_, i64>(8)? != 0,
        last_run_at: r.get(9)?,
        last_status: r.get(10)?,
        last_message: r.get(11)?,
        last_file: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
    })
}

pub fn delete_scheduled_query(store: &Store, id: i64) -> ZqlResult<()> {
    store.with_conn(|conn| {
        conn.execute("DELETE FROM scheduled_query WHERE id = ?1", params![id])
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })
}

pub fn list_scheduled_query_runs(
    store: &Store,
    task_id: Option<i64>,
    limit: usize,
) -> ZqlResult<Vec<ScheduledQueryRunRecord>> {
    store.with_conn(|conn| {
        let mut out = Vec::new();
        if let Some(tid) = task_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, task_id, connection_id, task_name, status, message, started_at,
                            finished_at, file_name, file_path, file_size
                     FROM scheduled_query_run WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
                )
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            let rows = stmt
                .query_map(params![tid, limit as i64], map_scheduled_run)
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| ZqlError::internal(e.to_string()))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, task_id, connection_id, task_name, status, message, started_at,
                            finished_at, file_name, file_path, file_size
                     FROM scheduled_query_run ORDER BY id DESC LIMIT ?1",
                )
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            let rows = stmt
                .query_map(params![limit as i64], map_scheduled_run)
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| ZqlError::internal(e.to_string()))?);
            }
        }
        Ok(out)
    })
}

fn map_scheduled_run(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledQueryRunRecord> {
    Ok(ScheduledQueryRunRecord {
        id: r.get(0)?,
        task_id: r.get(1)?,
        connection_id: r.get(2)?,
        task_name: r.get(3)?,
        status: r.get(4)?,
        message: r.get(5)?,
        started_at: r.get(6)?,
        finished_at: r.get(7)?,
        file_name: r.get(8)?,
        file_path: r.get(9)?,
        file_size: r.get(10)?,
    })
}

pub fn update_user_role_and_enabled(
    store: &Store,
    user_id: i64,
    role: &str,
    enabled: bool,
) -> ZqlResult<()> {
    let now = Utc::now().to_rfc3339();
    let role_up = role.trim().to_ascii_uppercase();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE app_user SET role = ?1, enabled = ?2, updated_at = ?3 WHERE id = ?4",
            params![role_up, i64::from(enabled), now, user_id],
        )
        .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })?;
    if !enabled {
        let _ = store.bump_user_auth_version(user_id);
    }
    Ok(())
}

pub fn reset_local_user_password(
    store: &Store,
    user_id: i64,
    new_password: &str,
) -> ZqlResult<()> {
    if new_password.len() < 8 {
        return Err(ZqlError::bad_request(
            SettingsMsg::RuntimePasswordMinLen.text(),
        ));
    }
    let hash = hash_password_argon2(new_password)?;
    let now = Utc::now().to_rfc3339();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE app_user SET password_hash = ?1, auth_version = auth_version + 1,
             failed_login_attempts = 0, locked_until = NULL, updated_at = ?2 WHERE id = ?3",
            params![hash, now, user_id],
        )
        .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })
}

pub fn delete_user_group(store: &Store, group_id: i64) -> ZqlResult<()> {
    store.with_conn(|conn| {
        conn.execute("DELETE FROM app_user_group WHERE id = ?1", params![group_id])
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        Ok(())
    })
}

pub fn get_connection_access_policy(
    store: &Store,
    connection_id: i64,
) -> ZqlResult<Option<ConnectionAccessPolicyRecord>> {
    store.with_conn(|conn| {
        conn.query_row(
            "SELECT connection_id, access_mode, owner_user_id, created_at, updated_at
             FROM connection_access_policy WHERE connection_id = ?1",
            params![connection_id],
            |r| {
                Ok(ConnectionAccessPolicyRecord {
                    connection_id: r.get(0)?,
                    access_mode: r.get(1)?,
                    owner_user_id: r.get(2)?,
                    created_at: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|e| ZqlError::internal(e.to_string()))
    })
}

pub fn list_connection_access_grants(
    store: &Store,
    connection_id: i64,
) -> ZqlResult<Vec<ConnectionAccessGrantRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT connection_id, grantee_type, grantee_id, permission, created_at
                 FROM connection_access_grant WHERE connection_id = ?1
                 ORDER BY grantee_type, grantee_id, permission",
            )
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![connection_id], |r| {
                let perm_str: String = r.get(3)?;
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    perm_str,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (cid, gtype, gid, perm_str, created_at) =
                row.map_err(|e| ZqlError::internal(e.to_string()))?;
            if let Ok(permission) = serde_json::from_str::<ConnectionPermission>(&format!(
                "\"{perm_str}\""
            )) {
                out.push(ConnectionAccessGrantRecord {
                    connection_id: cid,
                    grantee_type: gtype,
                    grantee_id: gid,
                    permission,
                    created_at,
                });
            }
        }
        Ok(out)
    })
}

pub fn list_all_access_tokens(store: &Store) -> ZqlResult<Vec<AppAccessTokenRecord>> {
    let users = store.list_users()?;
    let mut out = Vec::new();
    for u in users {
        out.extend(store.list_user_access_tokens(u.id)?);
    }
    Ok(out)
}
