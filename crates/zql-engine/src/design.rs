use crate::i18n::ops::{OpsMsg, format_invalid_mysql_ident_value, format_table_design_unsupported};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::{ErrorCode, ExecutionGuard, StatementKind, TableDesignRequest, ZqlError, ZqlResult};
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDesignResponse {
    pub statements: Vec<String>,
    pub executed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub enum TableLifecycleAction {
    Create {
        design: TableDesignRequest,
    },
    Rename {
        schema_name: Option<String>,
        table_name: String,
        new_table_name: String,
    },
    Drop {
        schema_name: Option<String>,
        table_name: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MySqlTablePropertiesChange {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub engine: Option<String>,
    pub charset: Option<String>,
    pub collation: Option<String>,
    pub auto_increment: Option<i64>,
    pub table_comment: Option<String>,
    pub production_confirmation: Option<String>,
}

pub struct TableDesignService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
}

impl TableDesignService {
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

    pub async fn preview_design(
        &self,
        connection_id: i64,
        req: &TableDesignRequest,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        if !dialect.capabilities().table_design {
            return Err(ZqlError::bad_request(format_table_design_unsupported(
                profile.db_type,
            )));
        }
        self.metadata.invalidate_connection(connection_id).await;
        let original = self
            .metadata
            .object_detail(connection_id, req.schema_name.as_deref(), &req.table_name)
            .await?;
        if let Some(expected) = req.expected_structure_version.as_deref()
            && !expected.is_empty()
            && expected != original.structure_version
        {
            return Err(ZqlError::conflict(
                ErrorCode::StaleTableDesign,
                OpsMsg::StaleTableDesign.text(),
            ));
        }
        let statements =
            dialect.alter_table_sql(req.schema_name.as_deref(), &req.table_name, &original, req)?;
        Ok(TableDesignResponse {
            statements,
            executed: false,
        })
    }

    pub async fn execute_design(
        &self,
        connection_id: i64,
        req: &TableDesignRequest,
        actor: &str,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;
        let preview = self.preview_design(connection_id, req).await?;
        let mut pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        let mut executed_any = false;
        let mut exec_res: ZqlResult<()> = Ok(());
        for stmt in &preview.statements {
            match pooled
                .session()
                .execute_update(stmt, &[], 60, CancellationToken::new())
                .await
            {
                Ok(_) => executed_any = true,
                Err(err) => {
                    if matches!(err.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout) {
                        pooled.mark_broken();
                    }
                    exec_res = Err(err);
                    break;
                }
            }
        }
        if !pooled.is_broken() {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        drop(pooled);
        // Always invalidate metadata cache if at least one DDL statement took effect (P2-15)
        if executed_any {
            self.metadata.invalidate_connection(connection_id).await;
        }
        exec_res?;
        if !executed_any {
            self.metadata.invalidate_connection(connection_id).await;
        }
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "TABLE_DESIGN_EXECUTE".into(),
            connection_id: Some(connection_id),
            target: Some(format!(
                "connection:{connection_id} table:{}",
                req.table_name
            )),
            detail: Some(preview.statements.join("; ")),
            ..Default::default()
        });
        Ok(TableDesignResponse {
            statements: preview.statements,
            executed: true,
        })
    }

    pub async fn preview_lifecycle(
        &self,
        connection_id: i64,
        action: &TableLifecycleAction,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        if matches!(action, TableLifecycleAction::Create { .. })
            && !dialect.capabilities().table_design
        {
            return Err(ZqlError::bad_request(format_table_design_unsupported(
                profile.db_type,
            )));
        }
        let statements = match action {
            TableLifecycleAction::Create { design } => dialect.create_table_sql(
                design.schema_name.as_deref(),
                &design.table_name,
                design,
            )?,
            TableLifecycleAction::Rename {
                schema_name,
                table_name,
                new_table_name,
            } => vec![dialect.rename_table_sql(schema_name.as_deref(), table_name, new_table_name)],
            TableLifecycleAction::Drop {
                schema_name,
                table_name,
            } => vec![dialect.drop_table_sql(schema_name.as_deref(), table_name)],
        };
        Ok(TableDesignResponse {
            statements,
            executed: false,
        })
    }

    pub async fn execute_lifecycle(
        &self,
        connection_id: i64,
        action: &TableLifecycleAction,
        production_confirmation: Option<&str>,
        actor: &str,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            production_confirmation,
            &[],
            true,
        )?;
        let preview = self.preview_lifecycle(connection_id, action).await?;
        let target_schema = match action {
            TableLifecycleAction::Create { design } => design.schema_name.as_deref(),
            TableLifecycleAction::Rename { schema_name, .. }
            | TableLifecycleAction::Drop { schema_name, .. } => schema_name.as_deref(),
        };
        let mut pooled = self.pools.borrow(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        let orig_ns = pooled.select_namespace(target_schema).await?;
        let mut executed_any = false;
        let mut exec_res: ZqlResult<()> = Ok(());
        for stmt in &preview.statements {
            match pooled
                .session()
                .execute_update(stmt, &[], 60, CancellationToken::new())
                .await
            {
                Ok(_) => executed_any = true,
                Err(err) => {
                    if matches!(err.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout) {
                        pooled.mark_broken();
                    }
                    exec_res = Err(err);
                    break;
                }
            }
        }
        if !pooled.is_broken() {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        drop(pooled);
        if executed_any {
            self.metadata.invalidate_connection(connection_id).await;
        }
        exec_res?;
        if !executed_any {
            self.metadata.invalidate_connection(connection_id).await;
        }

        let (audit_action, table_name) = match action {
            TableLifecycleAction::Create { design } => ("TABLE_CREATE", design.table_name.as_str()),
            TableLifecycleAction::Rename { table_name, .. } => {
                ("TABLE_RENAME", table_name.as_str())
            }
            TableLifecycleAction::Drop { table_name, .. } => ("TABLE_DROP", table_name.as_str()),
        };
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: audit_action.into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} table:{table_name}")),
            detail: Some(preview.statements.join("; ")),
            ..Default::default()
        });
        Ok(TableDesignResponse {
            statements: preview.statements,
            executed: true,
        })
    }

    pub fn preview_mysql_properties(
        &self,
        connection_id: i64,
        change: &MySqlTablePropertiesChange,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        if !profile.db_type.is_mysql_compatible() {
            return Err(ZqlError::bad_request(
                OpsMsg::TablePropertiesMysqlOnly.text(),
            ));
        }
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(change.schema_name.as_deref(), &change.table_name);
        for token in [&change.engine, &change.charset, &change.collation]
            .into_iter()
            .flatten()
        {
            if !token
                .trim()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(ZqlError::bad_request(
                    OpsMsg::InvalidMysqlTableOptions.text(),
                ));
            }
        }
        if change.auto_increment.is_some_and(|v| v < 1)
            || change
                .table_comment
                .as_deref()
                .is_some_and(|v| v.contains(['\\', '\0']))
        {
            return Err(ZqlError::bad_request(
                OpsMsg::InvalidAutoIncrementOrComment.text(),
            ));
        }
        let mut clauses = Vec::new();
        if let Some(eng) = change
            .engine
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_mysql_ident_token(OpsMsg::MysqlIdentEngine, eng)?;
            clauses.push(format!("ENGINE = {eng}"));
        }
        if let Some(cs) = change
            .charset
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_mysql_ident_token(OpsMsg::MysqlIdentCharset, cs)?;
            clauses.push(format!("DEFAULT CHARSET = {cs}"));
        }
        if let Some(col) = change
            .collation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_mysql_ident_token(OpsMsg::MysqlIdentCollate, col)?;
            clauses.push(format!("COLLATE = {col}"));
        }
        if let Some(ai) = change.auto_increment {
            clauses.push(format!("AUTO_INCREMENT = {ai}"));
        }
        if let Some(comment) = change.table_comment.as_deref() {
            let escaped = comment.replace('\\', "\\\\").replace('\'', "''");
            clauses.push(format!("COMMENT = '{escaped}'"));
        }
        let statements = if clauses.is_empty() {
            vec![]
        } else {
            vec![format!("ALTER TABLE {qualified} {}", clauses.join(", "))]
        };
        Ok(TableDesignResponse {
            statements,
            executed: false,
        })
    }

    pub async fn execute_mysql_properties(
        &self,
        connection_id: i64,
        change: &MySqlTablePropertiesChange,
        actor: &str,
    ) -> ZqlResult<TableDesignResponse> {
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            change.production_confirmation.as_deref(),
            &[],
            true,
        )?;
        let preview = self.preview_mysql_properties(connection_id, change)?;
        let pooled = self.pools.borrow(connection_id).await?;
        for stmt in &preview.statements {
            pooled
                .session()
                .execute_update(stmt, &[], 60, CancellationToken::new())
                .await?;
        }
        self.metadata.invalidate_connection(connection_id).await;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "TABLE_PROPERTIES_UPDATE".into(),
            connection_id: Some(connection_id),
            target: Some(format!(
                "connection:{connection_id} table:{}",
                change.table_name
            )),
            detail: Some(preview.statements.join("; ")),
            ..Default::default()
        });
        Ok(TableDesignResponse {
            statements: preview.statements,
            executed: true,
        })
    }
}

fn validate_mysql_ident_token(label: OpsMsg, value: &str) -> ZqlResult<()> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(ZqlError::bad_request(format_invalid_mysql_ident_value(
            label, value,
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_mysql_property_sql_injection_tokens() {
        assert!(validate_mysql_ident_token(OpsMsg::MysqlIdentEngine, "InnoDB").is_ok());
        assert!(validate_mysql_ident_token(OpsMsg::MysqlIdentCharset, "utf8mb4").is_ok());
        assert!(
            validate_mysql_ident_token(OpsMsg::MysqlIdentCollate, "utf8mb4_0900_ai_ci").is_ok()
        );
        assert!(
            validate_mysql_ident_token(
                OpsMsg::MysqlIdentEngine,
                "InnoDB COMMENT='injected_via_engine'"
            )
            .is_err()
        );
        assert!(
            validate_mysql_ident_token(OpsMsg::MysqlIdentCharset, "utf8mb4; DROP TABLE users")
                .is_err()
        );
        assert!(validate_mysql_ident_token(OpsMsg::MysqlIdentCollate, "utf8-bad").is_err());
    }

    #[tokio::test]
    async fn clickhouse_rejects_table_design_when_capability_disabled() {
        use zql_core::{ConnectionRequest, DbType, DriverMode, Environment};
        let store = Arc::new(Store::open_in_memory("design-cap-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = TableDesignService::new(store.clone(), pools, dialects, metadata);
        let ch = store
            .create_connection(&ConnectionRequest {
                name: "ch-design".into(),
                db_type: DbType::ClickHouse,
                jdbc_url: "jdbc:clickhouse://localhost:8123/default".into(),
                username: "default".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let design_req = TableDesignRequest {
            schema_name: Some("default".into()),
            table_name: "events".into(),
            columns: vec![],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        };
        assert_eq!(
            svc.preview_design(ch.id, &design_req)
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );
        assert_eq!(
            svc.preview_lifecycle(ch.id, &TableLifecycleAction::Create { design: design_req })
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );
    }

    #[tokio::test]
    async fn execute_design_invalidates_metadata_cache_even_on_partial_failure() {
        use zql_core::{
            ColumnDesign, ConnectionRequest, DbType, DriverMode, Environment, IndexDesign,
        };

        let path =
            std::env::temp_dir().join(format!("zql-design-partial-{}.db", uuid::Uuid::new_v4()));
        let store = Arc::new(Store::open_in_memory("design-partial-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let svc = TableDesignService::new(store.clone(), pools.clone(), dialects, metadata.clone());
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "sqlite-design-partial".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        {
            let pooled = pools.borrow(conn.id).await.unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE TABLE other_items (x TEXT)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            pooled
                .session()
                .execute_update(
                    "CREATE INDEX idx_bad ON other_items (x)",
                    &[],
                    10,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
        }
        // Prime metadata cache before alter
        let detail_before = metadata
            .object_detail(conn.id, Some("main"), "items")
            .await
            .unwrap();
        assert_eq!(detail_before.columns.len(), 2);

        // Statement #1 adds `note TEXT` (succeeds), Statement #2 attempts to create a duplicate schema-wide index `idx_bad` (fails)
        let req = TableDesignRequest {
            schema_name: Some("main".into()),
            table_name: "items".into(),
            columns: vec![
                ColumnDesign {
                    name: "id".into(),
                    original_name: Some("id".into()),
                    type_name: "INTEGER".into(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: false,
                    default_value: None,
                    remarks: None,
                },
                ColumnDesign {
                    name: "name".into(),
                    original_name: Some("name".into()),
                    type_name: "TEXT".into(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    remarks: None,
                },
                ColumnDesign {
                    name: "note".into(),
                    original_name: None,
                    type_name: "TEXT".into(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    default_value: None,
                    remarks: None,
                },
            ],
            indexes: vec![IndexDesign {
                name: "idx_bad".into(),
                original_name: None,
                columns: vec!["name".into()],
                unique: false,
            }],
            expected_structure_version: None,
            production_confirmation: None,
        };
        assert!(svc.execute_design(conn.id, &req, "tester").await.is_err());

        // Metadata cache must have been invalidated so `note` is visible immediately (P2-15)
        let detail_after = metadata
            .object_detail(conn.id, Some("main"), "items")
            .await
            .unwrap();
        assert!(
            detail_after.columns.iter().any(|c| c.name == "note"),
            "partial DDL failure must invalidate metadata cache: {:?}",
            detail_after.columns
        );
        let _ = std::fs::remove_file(path);
    }
}
