use crate::i18n::sql::{
    format_active_sessions_unsupported, format_blocking_analysis_unsupported,
    format_invalid_session_id, format_kill_session_failed, format_kill_session_no_effect,
    format_kill_session_unsupported, format_read_active_sessions_failed,
    format_read_blocking_sessions_failed,
};
use crate::pool::PoolRegistry;
use zql_core::blocking_chain::{BlockingAnalysis, analyze_blocking};
use zql_core::{
    CellValue, DatabaseSession, DatabaseSessionPage, DbType, ErrorCode, ExecutionGuard,
    SessionBlock, StatementKind, ZqlError, ZqlResult,
};

const MAX_SESSION_SQL_CHARS: usize = 4000;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SessionOverview {
    pub page: DatabaseSessionPage,
    pub blocking: BlockingAnalysis,
}

pub struct DatabaseSessionService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
}

impl DatabaseSessionService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
        }
    }

    /// List active sessions and direct lock-blocking edges (with graceful degradation if blocking query lacks privileges).
    pub async fn inspect_sessions(&self, connection_id: i64) -> ZqlResult<SessionOverview> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);

        let Some(active_sql) = dialect.active_sessions_sql() else {
            let page = DatabaseSessionPage {
                supported: false,
                can_kill: false,
                sessions: vec![],
                message: Some(format_active_sessions_unsupported(profile.db_type)),
                blocking_supported: false,
                blocks: vec![],
                blocking_message: None,
            };
            return Ok(SessionOverview {
                page,
                blocking: BlockingAnalysis::default(),
            });
        };

        let pooled = self.pools.borrow(connection_id).await?;
        let blocking_supported = dialect.blocking_sessions_sql().is_some();
        let raw = match pooled
            .session()
            .execute_query(active_sql, &[], 500, 15, CancellationToken::new())
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let page = DatabaseSessionPage {
                    supported: true,
                    can_kill: false,
                    sessions: vec![],
                    message: Some(format_read_active_sessions_failed(&e.message)),
                    blocking_supported,
                    blocks: vec![],
                    blocking_message: None,
                };
                return Ok(SessionOverview {
                    page,
                    blocking: BlockingAnalysis::default(),
                });
            }
        };

        let sessions: Vec<DatabaseSession> = raw
            .rows
            .into_iter()
            .map(|r| DatabaseSession {
                session_id: cell_opt(r.first()),
                user: cell_opt(r.get(1)),
                host: cell_opt(r.get(2)),
                database: cell_opt(r.get(3)),
                state: cell_opt(r.get(4)),
                command: cell_opt(r.get(5)),
                duration_seconds: r.get(6).and_then(cell_i64),
                sql: cell_opt(r.get(7)).map(truncate_session_sql),
            })
            .collect();

        let (blocks, blocking_message) = if let Some(bsql) = dialect.blocking_sessions_sql() {
            match pooled
                .session()
                .execute_query(bsql, &[], 500, 10, CancellationToken::new())
                .await
            {
                Ok(braw) => {
                    let edges = braw
                        .rows
                        .into_iter()
                        .filter_map(|r| {
                            let blocked_session_id = cell_opt(r.first())?;
                            let blocking_session_id = cell_opt(r.get(1))?;
                            if blocked_session_id == blocking_session_id {
                                return None;
                            }
                            Some(SessionBlock {
                                blocked_session_id,
                                blocking_session_id,
                                wait_object: cell_opt(r.get(2)),
                                wait_seconds: r.get(3).and_then(cell_i64),
                                blocked_sql: cell_opt(r.get(4)).map(truncate_session_sql),
                            })
                        })
                        .collect();
                    (edges, None)
                }
                Err(e) => (
                    vec![],
                    Some(format_read_blocking_sessions_failed(&e.message)),
                ),
            }
        } else {
            (
                vec![],
                Some(format_blocking_analysis_unsupported(profile.db_type)),
            )
        };

        let blocking = analyze_blocking(&sessions, &blocks);
        let page = DatabaseSessionPage {
            supported: true,
            can_kill: dialect.supports_kill_session() && !profile.readonly,
            sessions,
            message: None,
            blocking_supported,
            blocks,
            blocking_message,
        };
        Ok(SessionOverview { page, blocking })
    }

    pub async fn kill_session(
        &self,
        connection_id: i64,
        session_id: &str,
        production_confirmation: Option<&str>,
        actor: &str,
    ) -> ZqlResult<()> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Unknown,
            production_confirmation,
            &[],
            true,
        )?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        if !dialect.supports_kill_session() {
            return Err(ZqlError::new(
                400,
                ErrorCode::SessionKillUnsupported,
                format_kill_session_unsupported(profile.db_type),
            ));
        }
        let kill_sql = dialect
            .kill_session_sql(session_id)
            .ok_or_else(|| ZqlError::bad_request(format_invalid_session_id(session_id)))?;

        let pooled = self.pools.borrow(connection_id).await?;
        let is_pg_terminate = profile.db_type == DbType::PostgreSql
            || kill_sql
                .trim_start()
                .to_ascii_uppercase()
                .starts_with("SELECT ");
        if is_pg_terminate {
            let res = pooled
                .session()
                .execute_query(&kill_sql, &[], 1, 15, CancellationToken::new())
                .await
                .map_err(|e| {
                    ZqlError::new(
                        500,
                        ErrorCode::SessionKillFailed,
                        format_kill_session_failed(session_id, &e.message),
                    )
                })?;
            let terminated = res
                .rows
                .first()
                .and_then(|r| r.first())
                .is_some_and(cell_is_truthy);
            if !terminated {
                return Err(ZqlError::new(
                    500,
                    ErrorCode::SessionKillFailed,
                    format_kill_session_no_effect(session_id),
                ));
            }
        } else {
            pooled
                .session()
                .execute_update(&kill_sql, &[], 15, CancellationToken::new())
                .await
                .map_err(|e| {
                    ZqlError::new(
                        500,
                        ErrorCode::SessionKillFailed,
                        format_kill_session_failed(session_id, &e.message),
                    )
                })?;
        }

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SESSION_KILL".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} session:{session_id}")),
            detail: Some(kill_sql),
            ..Default::default()
        });
        Ok(())
    }
}

fn cell_opt(cell: Option<&CellValue>) -> Option<String> {
    cell.filter(|v| !v.is_null()).map(|v| v.as_display_string())
}

fn cell_i64(cell: &CellValue) -> Option<i64> {
    match cell {
        CellValue::Int(n) => Some(*n),
        CellValue::Float(f) => Some(*f as i64),
        CellValue::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn cell_is_truthy(cell: &CellValue) -> bool {
    match cell {
        CellValue::Bool(b) => *b,
        CellValue::Int(n) => *n != 0,
        CellValue::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "t" | "1" | "yes"
        ),
        _ => false,
    }
}

pub(crate) fn truncate_session_sql(sql: String) -> String {
    if sql.chars().count() <= MAX_SESSION_SQL_CHARS {
        return sql;
    }
    let mut out: String = sql.chars().take(MAX_SESSION_SQL_CHARS).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_long_session_sql_safely_and_evaluates_truthy_cells() {
        let short = "SELECT 1".to_string();
        assert_eq!(truncate_session_sql(short.clone()), short);

        let long_cn = "中".repeat(4010);
        let truncated = truncate_session_sql(long_cn);
        assert_eq!(truncated.chars().count(), 4003);
        assert!(truncated.ends_with("..."));

        assert!(cell_is_truthy(&CellValue::Bool(true)));
        assert!(!cell_is_truthy(&CellValue::Bool(false)));
        assert!(cell_is_truthy(&CellValue::String("t".into())));
        assert!(!cell_is_truthy(&CellValue::String("f".into())));
        assert!(!cell_is_truthy(&CellValue::Null));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pg_kill_session_checks_boolean_result_and_inspect_filters_self_blocks() {
        use std::os::unix::fs::PermissionsExt;
        use zql_core::{ConnectionRequest, DriverMode, Environment};

        let dir = std::env::temp_dir().join(format!("zql-sess-test-{}", uuid::Uuid::new_v4()));
        let home = zql_store::AppHome::new(&dir);
        home.ensure_dirs().unwrap();
        let agents_dir = home.drivers_dir().join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let agent_bin = agents_dir.join("zql-agent-postgresql");

        let script = r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {})
    if m == "session.open":
        res = {"sessionId": "pg-sess-1"}
    elif m == "session.query":
        sql = p.get("sql", "")
        if "pg_terminate_backend(101)" in sql:
            res = {"columns": [], "rows": [[True]], "affectedRows": 0, "hasMore": False, "warnings": []}
        elif "pg_terminate_backend(999)" in sql:
            res = {"columns": [], "rows": [[False]], "affectedRows": 0, "hasMore": False, "warnings": []}
        elif "pg_blocking_pids" in sql:
            res = {
                "columns": [],
                "rows": [
                    ["101", "101", "self_lock", 1, "SELECT 1"],
                    ["202", "101", "orders", 5, "UPDATE orders SET x=1"]
                ],
                "affectedRows": 0, "hasMore": False, "warnings": []
            }
        else:
            res = {
                "columns": [],
                "rows": [
                    ["101", "postgres", "127.0.0.1", "demo", "active", "client backend", 10, "A" * 4050],
                    ["202", "postgres", "127.0.0.1", "demo", "active", "client backend", 5, "UPDATE orders SET x=1"]
                ],
                "affectedRows": 0, "hasMore": False, "warnings": []
            }
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}) + "\n")
    sys.stdout.flush()
"#;
        std::fs::write(&agent_bin, script).unwrap();
        let mut perms = std::fs::metadata(&agent_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agent_bin, perms).unwrap();

        let crypto = Arc::new(zql_store::CryptoService::new("sess-test-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let svc = DatabaseSessionService::new(store.clone(), pools, dialects);

        let pg = store
            .create_connection(&ConnectionRequest {
                name: "pg-mock".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/demo".into(),
                username: "postgres".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::ExternalAgent,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let ov = svc.inspect_sessions(pg.id).await.unwrap();
        assert_eq!(ov.page.sessions.len(), 2);
        // Long SQL truncated to 4000 chars + "..."
        assert_eq!(
            ov.page.sessions[0].sql.as_deref().unwrap().chars().count(),
            4003
        );
        // Self-blocking edge (101 -> 101) filtered out, keeping only 202 -> 101
        assert_eq!(ov.page.blocks.len(), 1);
        assert_eq!(ov.page.blocks[0].blocked_session_id, "202");
        assert_eq!(ov.page.blocks[0].blocking_session_id, "101");

        // pg_terminate_backend(101) -> true succeeds
        svc.kill_session(pg.id, "101", None, "tester")
            .await
            .unwrap();

        // pg_terminate_backend(999) -> false MUST return SessionKillFailed error!
        let err = svc
            .kill_session(pg.id, "999", None, "tester")
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SessionKillFailed);

        let _ = std::fs::remove_dir_all(dir);
    }
}
