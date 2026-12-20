use crate::coordinator::{BackgroundTaskCoordinator, OperationGuard, OperationKind};
use crate::backup::BackupFile;
use crate::sql_file::{StreamingSqlFileReader, compute_file_checksum_and_charset};
use chrono::{Duration, Utc};
use zql_core::{ErrorCode, ExecutionGuard, ZqlError, ZqlResult, StatementKind};
use zql_dialects::DialectRegistry;
use zql_engine::EngineHub;
use zql_store::{NewAuditEvent, RestoreJobRecord, RestoreUploadRecord, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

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

pub struct RestoreService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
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
            .map_err(|e| ZqlError::internal(format!("创建恢复上传目录失败：{e}")))?;
        let dest = dir.join(format!("{}_{}", Uuid::new_v4(), sanitize_name(original_name)));
        std::fs::write(&dest, bytes)
            .map_err(|e| ZqlError::internal(format!("保存恢复上传文件失败：{e}")))?;
        let checksum = format!("{:x}", Sha256::digest(bytes));
        let now = Utc::now();
        let rec = RestoreUploadRecord {
            id: 0,
            original_name: original_name.to_string(),
            file_path: dest.display().to_string(),
            file_size: bytes.len() as i64,
            checksum_sha256: checksum,
            file_format: "SQL".into(),
            source_db_type: source_db_type.map(Into::into),
            owner_user_id,
            created_at: now.to_rfc3339(),
            expires_at: (now + Duration::hours(24)).to_rfc3339(),
        };
        self.store.insert_restore_upload(&rec)
    }

    /// Streaming preflight check: counts statements without loading multi-GB files into RAM,
    /// and warns when target dialect commits DDL implicitly.
    pub fn preflight(
        &self,
        source_file_path: &Path,
        target_connection_id: i64,
        source_db_type: Option<&str>,
    ) -> ZqlResult<RestorePreflightResponse> {
        let profile = self.store.get_connection(target_connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let (mut reader, _) = StreamingSqlFileReader::open(source_file_path, profile.db_type, None)?;
        let mut statement_count = 0usize;
        while reader.next_statement()?.is_some() {
            statement_count += 1;
        }

        let mut warnings = Vec::new();
        let implicit_ddl = dialect.ddl_commits_implicitly();
        if !dialect.supports_transactions() {
            warnings.push(format!(
                "{} 暂不支持跨语句手动事务：恢复过程将逐条执行，若中途失败或取消，已执行的建表与写入无法回滚。",
                profile.db_type.label()
            ));
        } else if implicit_ddl {
            warnings.push(format!(
                "{} 的 DDL 语句会隐式提交事务：若恢复中途失败或取消，已执行的结构变更无法回滚。",
                profile.db_type.label()
            ));
        }
        if let Some(src) = source_db_type
            && !src.eq_ignore_ascii_case(profile.db_type.code())
        {
            warnings.push(format!(
                "源备份类型（{src}）与目标连接类型（{}）不同，建议跨库迁移使用「数据库转换」。",
                profile.db_type.code()
            ));
        }

        Ok(RestorePreflightResponse {
            valid: statement_count > 0,
            plan_token: Uuid::new_v4().to_string(),
            file_format: "SQL".into(),
            source_db_type: source_db_type.map(Into::into),
            target_db_type: profile.db_type.code().into(),
            statement_count,
            ddl_commits_implicitly: implicit_ddl,
            warnings,
        })
    }

    /// Stream-execute a SQL restore job with safety gates, namespace mapping, transaction wrapping
    /// (for transactional-DDL dialects), RAII coordinator guard, cancellation, and audit.
    pub async fn execute_restore(&self, req: &RestoreStartRequest) -> ZqlResult<RestoreJobRecord> {
        self.execute_confirmed_restore(req, false).await
    }

    pub async fn execute_confirmed_restore(
        &self, req: &RestoreStartRequest, unscoped_confirmed: bool,
    ) -> ZqlResult<RestoreJobRecord> {
        let (job,guard)=self.prepare(req,unscoped_confirmed).await?;
        self.run_prepared(job,guard,None).await
    }

    pub async fn submit(self:&Arc<Self>,req:&RestoreStartRequest,unscoped_confirmed:bool,file:Option<BackupFile>)->ZqlResult<RestoreJobRecord>{
        let (job,guard)=self.prepare(req,unscoped_confirmed).await?;
        let service=self.clone();
        let pending=job.clone();
        tokio::spawn(async move{
            let _=service.run_prepared(pending,guard,file).await;
        });
        Ok(job)
    }

    async fn prepare(&self,req:&RestoreStartRequest,unscoped_confirmed:bool)->ZqlResult<(RestoreJobRecord,OperationGuard)>{
        let profile = self.store.get_connection(req.target_connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let path = Path::new(&req.source_file_path);
        let file_size = std::fs::metadata(path)
            .map_err(|e| ZqlError::bad_request(format!("无法访问恢复文件：{e}")))?
            .len();
        let (checksum, _) = compute_file_checksum_and_charset(path)?;
        let ns_map = parse_namespace_mapping(req.namespace_mapping.as_deref());

        if !unscoped_confirmed {
            let (mut reader, _) = StreamingSqlFileReader::open(path, profile.db_type, None)?;
            while let Some(stmt) = reader.next_statement()? {
                let sql = apply_namespace_mapping(&stmt.sql, &ns_map);
                if zql_dialects::SqlClassifier::classify(&sql, profile.db_type).is_unscoped_mutation {
                    ExecutionGuard::check_unscoped_mutations(&[sql], false)?;
                }
            }
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "RESTORE_START".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} restore:{}", profile.id, req.source_name)),
            detail: Some(format!("bytes={file_size}, namespace_mappings={}", ns_map.len())),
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
            file_format: "SQL".into(),
            source_db_type: None,
            target_connection_id: profile.id,
            target_db_type: profile.db_type.code().into(),
            conflict_mode: req.conflict_mode.clone(),
            namespace_mapping: req.namespace_mapping.clone(),
            status:"RUNNING".into(),phase:Some("EXECUTING".into()),progress_current:0,progress_total:file_size as i64,
            message:None,cancel_requested:false,actor:actor.into(),started_at:Some(started_at.clone()),finished_at:None,created_at:started_at
        };
        let mut job=self.store.insert_restore_job(&job)?;
        let guard=self.coordinator.register_guarded(format!("restore:{}",job.id),OperationKind::Restore,
            Some(profile.id),format!("恢复 {}",req.source_name),file_size.max(1)).await;
        match guard{
            Ok(guard)=>Ok((job,guard)),
            Err(err)=>{
                job.status="FAILED".into();job.message=Some(err.message.clone());
                job.finished_at=Some(Utc::now().to_rfc3339());self.store.finish_restore_job(&job)?;
                Err(err)
            }
        }
    }

    async fn run_prepared(&self,mut job:RestoreJobRecord,guard:OperationGuard,file:Option<BackupFile>)->ZqlResult<RestoreJobRecord>{
        let result=self.run_sql(&mut job,&guard).await;
        drop(file);
        if let Err(err)=&result {
            job.status=if guard.is_cancelled(){"CANCELLED"}else{"FAILED"}.into();
            job.message=Some(err.message.clone());
        }
        job.cancel_requested=job.status=="CANCELLED";
        job.phase=Some("FINISHED".into());
        job.finished_at=Some(Utc::now().to_rfc3339());
        self.engine.metadata.invalidate_connection(job.target_connection_id).await;
        self.store.finish_restore_job(&job)?;
        guard.finish();
        let _=self.store.append_audit_log(&NewAuditEvent{
            actor:job.actor.clone(),action:format!("RESTORE_{}",job.status),
            connection_id:Some(job.target_connection_id),target:Some(format!("restore:{}",job.id)),
            detail:Some(format!("statements={}",job.progress_current)),..Default::default()
        });
        result?;
        if job.cancel_requested{return Err(ZqlError::new(409,ErrorCode::SqlCancelled,"恢复任务已取消。"));}
        Ok(job)
    }

    async fn run_sql(&self,req:&mut RestoreJobRecord,op_guard:&OperationGuard)->ZqlResult<()> {
        let cancel=op_guard.cancel_token();
        let profile=self.store.get_connection(req.target_connection_id)?;
        let dialect=self.dialects.dialect_for(profile.db_type,&profile.jdbc_url);
        let file_size=req.progress_total as u64;
        let path=Path::new(&req.source_file_path);
        let ns_map=parse_namespace_mapping(req.namespace_mapping.as_deref());
        let (session, _tunnel) = self.engine.pools.open_dedicated(profile.id).await?;

        // If mapping targets a single explicit destination schema, activate it when supported
        if ns_map.len() == 1
            && let Some(target_ns) = ns_map.values().next()
        {
            session.activate_namespace(target_ns).await?;
        }

        // Wrap in a transaction when the target dialect supports transactional DDL
        let use_tx = dialect.supports_transactions() && !dialect.ddl_commits_implicitly();
        if use_tx {
            session.begin_transaction().await?;
        }

        let (mut reader, _) = StreamingSqlFileReader::open(path, profile.db_type, None)?;
        let mut done = 0usize;
        let mut total_seen = 0usize;
        let mut failure_msg: Option<String> = None;

        while let Some(stmt) = reader.next_statement()? {
            total_seen += 1;
            if cancel.is_cancelled() {
                failure_msg = Some("恢复任务已被取消。".into());
                break;
            }
            let effective_sql = apply_namespace_mapping(&stmt.sql, &ns_map);
            if let Err(err) = session
                .execute_update(&effective_sql, &[], 300, cancel.clone())
                .await
            {
                if req.conflict_mode.eq_ignore_ascii_case("SKIP") {
                    done += 1;
                    continue;
                }
                failure_msg = Some(format!(
                    "第 {total_seen} 条语句（行 {}）失败：{}",
                    stmt.start_line, err.message
                ));
                break;
            }
            done += 1;
            if done == 1 || done.is_multiple_of(100) {
                self.store.update_restore_progress(req.id,stmt.processed_bytes,file_size as i64)?;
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
            if use_tx {
                let _ = session.rollback_transaction().await;
            }
            return Err(ZqlError::bad_request("恢复文件中不包含可执行 SQL 语句。"));
        }

        if use_tx {
            if cancel.is_cancelled() || failure_msg.is_some() {
                let _ = session.rollback_transaction().await;
            } else if let Err(err) = session.commit_transaction().await {
                failure_msg = Some(format!("提交恢复事务失败：{}", err.message));
            }
        }

        req.status=if cancel.is_cancelled(){"CANCELLED"}else if failure_msg.is_some(){"FAILED"}else{"SUCCESS"}.into();
        req.progress_current=done as i64;
        req.progress_total=total_seen as i64;
        req.message=failure_msg.or_else(|| Some(format!("已成功执行 {done} 条语句")));
        Ok(())
    }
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

/// Rewrite schema/namespace qualifiers in a SQL statement according to `ns_map` without altering
/// string literals or SQL comments, and safely handling multi-byte UTF-8 characters.
pub(crate) fn apply_namespace_mapping(sql: &str, ns_map: &BTreeMap<String, String>) -> String {
    if ns_map.is_empty() {
        return sql.to_string();
    }
    let mut out = sql.to_string();
    for (src, dst) in ns_map {
        if src == dst || src.is_empty() {
            continue;
        }
        out = rewrite_schema_prefix_outside_literals(&out, src, dst);
    }
    out
}

fn rewrite_schema_prefix_outside_literals(sql: &str, src: &str, dst: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let quoted_double = format!("\"{src}\".");
    let quoted_backtick = format!("`{src}`.");
    let quoted_bracket = format!("[{src}].");

    while i < len {
        let rest = &sql[i..];
        let ch = rest.chars().next().unwrap();

        // Single-quoted string literal ('...' with '' and \')
        if ch == '\'' {
            out.push('\'');
            i += 1;
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\\' && i < len {
                    let next = sql[i..].chars().next().unwrap();
                    out.push(next);
                    i += next.len_utf8();
                } else if c == '\'' {
                    if i < len && bytes[i] == b'\'' {
                        out.push('\'');
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }

        // Line comment (-- ...\n)
        if ch == '-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len {
                let c = sql[i..].chars().next().unwrap();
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
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
            continue;
        }

        // Quoted schema qualifiers outside literals/comments
        if rest.starts_with(&quoted_double) {
            out.push('"');
            out.push_str(dst);
            out.push_str("\".");
            i += quoted_double.len();
            continue;
        }
        if rest.starts_with(&quoted_backtick) {
            out.push('`');
            out.push_str(dst);
            out.push_str("`.");
            i += quoted_backtick.len();
            continue;
        }
        if rest.starts_with(&quoted_bracket) {
            out.push('[');
            out.push_str(dst);
            out.push_str("].");
            i += quoted_bracket.len();
            continue;
        }

        // Unquoted schema qualifier `<src>.` with UTF-8 char-boundary safety
        let end = i + src.len();
        if end < len
            && sql.is_char_boundary(end)
            && sql[i..end].eq_ignore_ascii_case(src)
            && bytes[end] == b'.'
        {
            let prev_is_ident = sql[..i]
                .chars()
                .next_back()
                .is_some_and(|pc| pc.is_alphanumeric() || pc == '_' || pc == '.');
            if !prev_is_ident {
                out.push_str(dst);
                out.push('.');
                i = end + 1;
                continue;
            }
        }

        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '_' })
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
        let sql = "INSERT INTO \"src\".用户表 (名称, 说明) VALUES ('中文\"src\".保留', 'src.不替换'); SELECT src.列 FROM `src`.表 WHERE 备注 = '你好世界';";
        let out = apply_namespace_mapping(sql, &map);
        assert_eq!(
            out,
            "INSERT INTO \"dst\".用户表 (名称, 说明) VALUES ('中文\"src\".保留', 'src.不替换'); SELECT dst.列 FROM `dst`.表 WHERE 备注 = '你好世界';"
        );

        let mut cn_map = BTreeMap::new();
        cn_map.insert("旧库".into(), "新库".into());
        let cn_sql = "SELECT * FROM 旧库.订单 WHERE 描述 = '旧库.原文'";
        assert_eq!(
            apply_namespace_mapping(cn_sql, &cn_map),
            "SELECT * FROM 新库.订单 WHERE 描述 = '旧库.原文'"
        );
    }
}
