use crate::pool::PoolRegistry;
use mdd_core::blocking_chain::{analyze_blocking, BlockingAnalysis};
use mdd_core::{
    CellValue, DatabaseSession, DatabaseSessionPage, ErrorCode, ExecutionGuard, MddError,
    MddResult, SessionBlock, StatementKind,
};
use mdd_dialects::DialectRegistry;
use mdd_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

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
    pub async fn inspect_sessions(&self, connection_id: i64) -> MddResult<SessionOverview> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);

        let Some(active_sql) = dialect.active_sessions_sql() else {
            let page = DatabaseSessionPage {
                supported: false,
                can_kill: false,
                sessions: vec![],
                message: Some(format!("{} 暂不支持查看活动会话。", profile.db_type.label())),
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
        let raw = pooled
            .session()
            .execute_query(active_sql, &[], 500, 15, CancellationToken::new())
            .await?;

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
                sql: cell_opt(r.get(7)),
            })
            .collect();

        let blocking_supported = dialect.blocking_sessions_sql().is_some();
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
                            Some(SessionBlock {
                                blocked_session_id: cell_opt(r.first())?,
                                blocking_session_id: cell_opt(r.get(1))?,
                                wait_object: cell_opt(r.get(2)),
                                wait_seconds: r.get(3).and_then(cell_i64),
                                blocked_sql: cell_opt(r.get(4)),
                            })
                        })
                        .collect();
                    (edges, None)
                }
                Err(e) => (
                    vec![],
                    Some(format!("未能读取锁阻塞关系（可能缺少视图权限）：{}", e.message)),
                ),
            }
        } else {
            (vec![], Some(format!("{} 暂不支持锁阻塞关系分析。", profile.db_type.label())))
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
    ) -> MddResult<()> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Unknown,
            production_confirmation,
            &[],
            true,
        )?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        if !dialect.supports_kill_session() {
            return Err(MddError::new(
                400,
                ErrorCode::SessionKillUnsupported,
                format!("{} 不支持终止会话。", profile.db_type.label()),
            ));
        }
        let kill_sql = dialect.kill_session_sql(session_id).ok_or_else(|| {
            MddError::bad_request(format!("无效的会话标识：{session_id}"))
        })?;

        let pooled = self.pools.borrow(connection_id).await?;
        pooled
            .session()
            .execute_update(&kill_sql, &[], 15, CancellationToken::new())
            .await
            .map_err(|e| {
                MddError::new(
                    500,
                    ErrorCode::SessionKillFailed,
                    format!("终止会话 {session_id} 失败：{}", e.message),
                )
            })?;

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
