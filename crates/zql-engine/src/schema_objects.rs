use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use zql_core::{
    CellValue, CompilationError, ErrorCode, ExecutionGuard, ZqlError, ZqlResult,
    SchemaObjectKind, SchemaObjectOperation, StatementKind,
};
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectSummary {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub status: String,
    pub object_key: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectDetail {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub source: String,
    pub compilation_errors: Vec<CompilationError>,
    pub dependencies: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleRequest {
    pub kind: SchemaObjectKind,
    pub operation: SchemaObjectOperation,
    pub schema_name: Option<String>,
    pub name: String,
    pub ddl: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectLifecycleResponse {
    pub statements: Vec<String>,
    pub executed: bool,
    pub compilation_errors: Vec<CompilationError>,
}

pub struct SchemaObjectService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
}

impl SchemaObjectService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
        metadata: Arc<MetadataCacheService>,
    ) -> Self {
        Self {
            store,
            pools,
            dialects,
            metadata,
        }
    }

    pub async fn list(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        keyword: Option<&str>,
        status_filter: Option<&str>,
    ) -> ZqlResult<Vec<SchemaObjectSummary>> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let list_sql = dialect.schema_objects().list_sql(kind).ok_or_else(|| {
            ZqlError::new(
                400,
                ErrorCode::SchemaObjectKindUnsupported,
                format!("{} 不支持 {} 对象。", profile.db_type.label(), kind.label()),
            )
        })?;

        let params = if list_sql.contains('?') || list_sql.contains("$1") || list_sql.contains("@P1") {
            vec![schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null)]
        } else {
            vec![]
        };

        let pooled = self.pools.borrow(connection_id).await?;
        let raw = pooled
            .session()
            .execute_query(list_sql, &params, 2000, 30, CancellationToken::new())
            .await?;

        let kw = keyword.unwrap_or("").trim().to_lowercase();
        let st_filter = status_filter.map(|s| s.trim().to_ascii_uppercase());

        let mut items = Vec::new();
        for row in raw.rows {
            let s_name = row.first().filter(|v| !v.is_null()).map(|v| v.as_display_string());
            let name = match row.get(1) {
                Some(v) if !v.is_null() => v.as_display_string(),
                _ => continue,
            };
            let status = row
                .get(2)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
                .unwrap_or_else(|| "VALID".into());

            if !kw.is_empty() && !name.to_lowercase().contains(&kw) {
                continue;
            }
            if let Some(ref sf) = st_filter
                && !sf.is_empty() && !status.eq_ignore_ascii_case(sf) {
                    continue;
                }
            let object_key = format!(
                "{:?}:{}:{}",
                kind,
                s_name.as_deref().unwrap_or(""),
                name
            );
            items.push(SchemaObjectSummary {
                kind,
                schema_name: s_name,
                name,
                status,
                object_key,
            });
        }
        Ok(items)
    }

    pub async fn detail(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<SchemaObjectDetail> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let detail_sql = dialect.schema_objects().detail_sql(kind).ok_or_else(|| {
            ZqlError::bad_request(format!("{} 不支持查看 {} 源码。", profile.db_type.label(), kind.label()))
        })?;

        let params = if detail_sql.contains("$2") || detail_sql.contains("@P2") || detail_sql.matches('?').count() >= 2 {
            vec![
                schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null),
                CellValue::String(name.to_string()),
            ]
        } else if detail_sql.contains('?') || detail_sql.contains("$1") {
            vec![CellValue::String(name.to_string())]
        } else {
            vec![]
        };

        let pooled = self.pools.borrow(connection_id).await?;
        let raw = pooled
            .session()
            .execute_query(detail_sql, &params, 5000, 30, CancellationToken::new())
            .await?;

        let source = raw
            .rows
            .iter()
            .filter_map(|r| r.first().filter(|v| !v.is_null()).map(|v| v.as_display_string()))
            .collect::<Vec<_>>()
            .join("\n");

        let mut compilation_errors = Vec::new();
        if let Some(err_sql) = dialect.compilation_errors_sql() {
            let err_params = [
                schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null),
                CellValue::String(name.to_string()),
                CellValue::String(oracle_object_type_name(kind).to_string()),
            ];
            if let Ok(eraw) = pooled
                .session()
                .execute_query(err_sql, &err_params, 200, 10, CancellationToken::new())
                .await
            {
                for r in eraw.rows {
                    if let (Some(l), Some(t)) = (r.first(), r.get(2)) {
                        compilation_errors.push(CompilationError {
                            line: l.as_display_string().parse().unwrap_or(0),
                            position: r
                                .get(1)
                                .and_then(|v| v.as_display_string().parse().ok())
                                .unwrap_or(0),
                            text: t.as_display_string(),
                        });
                    }
                }
            }
        }

        let mut dependencies = Vec::new();
        if let Some(dep_sql) = dialect.schema_objects().dependencies_sql(kind) {
            let dep_params = if dep_sql.contains("$2")
                || dep_sql.contains("@P2")
                || dep_sql.matches('?').count() >= 2
            {
                vec![
                    schema
                        .map(|s| CellValue::String(s.to_string()))
                        .unwrap_or(CellValue::Null),
                    CellValue::String(name.to_string()),
                ]
            } else if dep_sql.contains('?') || dep_sql.contains("$1") || dep_sql.contains("@P1") {
                vec![CellValue::String(name.to_string())]
            } else {
                vec![]
            };
            if let Ok(draw) = pooled
                .session()
                .execute_query(dep_sql, &dep_params, 500, 10, CancellationToken::new())
                .await
            {
                for row in draw.rows {
                    let parts: Vec<String> = row
                        .iter()
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.trim().is_empty())
                        .collect();
                    if !parts.is_empty() {
                        dependencies.push(parts.join("."));
                    }
                }
            }
        }

        Ok(SchemaObjectDetail {
            kind,
            schema_name: schema.map(Into::into),
            name: name.to_string(),
            source,
            compilation_errors,
            dependencies,
        })
    }

    pub fn template(
        &self,
        connection_id: i64,
        kind: SchemaObjectKind,
        schema: Option<&str>,
        name: &str,
    ) -> ZqlResult<String> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        dialect
            .schema_objects()
            .template_ddl(kind, schema, name)
            .ok_or_else(|| {
                ZqlError::bad_request(format!("{} 不支持创建 {}。", profile.db_type.label(), kind.label()))
            })
    }

    pub fn preview_lifecycle(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let objs = dialect.schema_objects();

        let sql = match req.operation {
            SchemaObjectOperation::Create | SchemaObjectOperation::Replace => {
                let ddl = req
                    .ddl
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ZqlError::bad_request("对象定义 DDL 不能为空。"))?;
                objs.create_or_replace_sql(req.kind, ddl)
            }
            SchemaObjectOperation::Drop => objs
                .drop_sql(req.kind, req.schema_name.as_deref(), &req.name)
                .ok_or_else(|| ZqlError::bad_request("当前方言不支持删除该对象类型。"))?,
            SchemaObjectOperation::Refresh => objs
                .refresh_sql(req.schema_name.as_deref(), &req.name)
                .ok_or_else(|| ZqlError::bad_request("当前方言不支持刷新该物化视图。"))?,
            SchemaObjectOperation::Enable => objs
                .toggle_trigger_sql(req.schema_name.as_deref(), &req.name, true)
                .ok_or_else(|| ZqlError::bad_request("当前方言不支持启用触发器。"))?,
            SchemaObjectOperation::Disable => objs
                .toggle_trigger_sql(req.schema_name.as_deref(), &req.name, false)
                .ok_or_else(|| ZqlError::bad_request("当前方言不支持禁用触发器。"))?,
            _ => {
                return Err(ZqlError::bad_request("不支持的对象生命周期操作。"));
            }
        };

        Ok(SchemaObjectLifecycleResponse {
            statements: vec![sql],
            executed: false,
            compilation_errors: vec![],
        })
    }

    pub async fn execute_lifecycle(
        &self,
        connection_id: i64,
        req: &SchemaObjectLifecycleRequest,
        actor: &str,
    ) -> ZqlResult<SchemaObjectLifecycleResponse> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;
        let preview = self.preview_lifecycle(connection_id, req)?;
        let pooled = self.pools.borrow(connection_id).await?;
        for stmt in &preview.statements {
            pooled
                .session()
                .execute_update(stmt, &[], 60, CancellationToken::new())
                .await?;
        }
        self.metadata.invalidate_connection(connection_id).await;

        let compilation_errors = if matches!(
            req.operation,
            SchemaObjectOperation::Create | SchemaObjectOperation::Replace
        ) {
            self.detail(connection_id, req.kind, req.schema_name.as_deref(), &req.name)
                .await
                .map(|d| d.compilation_errors)
                .unwrap_or_default()
        } else {
            vec![]
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXECUTE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} {:?}:{}", req.kind, req.name)),
            detail: Some(format!("{:?}", req.operation)),
            ..Default::default()
        });

        Ok(SchemaObjectLifecycleResponse {
            statements: preview.statements,
            executed: true,
            compilation_errors,
        })
    }
}

/// Format `SchemaObjectKind` for Oracle `ALL_ERRORS.TYPE` (`MATERIALIZED VIEW` includes a space).
pub fn oracle_object_type_name(kind: SchemaObjectKind) -> &'static str {
    match kind {
        SchemaObjectKind::View => "VIEW",
        SchemaObjectKind::MaterializedView => "MATERIALIZED VIEW",
        SchemaObjectKind::Sequence => "SEQUENCE",
        SchemaObjectKind::Trigger => "TRIGGER",
        SchemaObjectKind::Procedure => "PROCEDURE",
        SchemaObjectKind::Function => "FUNCTION",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_materialized_view_type_has_space() {
        assert_eq!(
            oracle_object_type_name(SchemaObjectKind::MaterializedView),
            "MATERIALIZED VIEW"
        );
        assert_eq!(oracle_object_type_name(SchemaObjectKind::Procedure), "PROCEDURE");
    }
}
