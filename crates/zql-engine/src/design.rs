use crate::i18n::ops::{OpsMsg, format_invalid_mysql_ident_value};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use zql_core::{
    ErrorCode, ExecutionGuard, ZqlError, ZqlResult, StatementKind, TableDesignRequest,
};
use zql_dialects::DialectRegistry;
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDesignResponse {
    pub statements: Vec<String>,
    pub executed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub enum TableLifecycleAction {
    Create { design: TableDesignRequest },
    Rename { schema_name: Option<String>, table_name: String, new_table_name: String },
    Drop { schema_name: Option<String>, table_name: String },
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        self.metadata.invalidate_connection(connection_id).await;
        let original = self
            .metadata
            .object_detail(connection_id, req.schema_name.as_deref(), &req.table_name)
            .await?;
        if let Some(expected) = req.expected_structure_version.as_deref()
            && !expected.is_empty() && expected != original.structure_version {
                return Err(ZqlError::conflict(
                    ErrorCode::StaleTableDesign,
                    OpsMsg::StaleTableDesign.text(),
                ));
            }
        let statements = dialect.alter_table_sql(
            req.schema_name.as_deref(),
            &req.table_name,
            &original,
            req,
        )?;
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
            action: "TABLE_DESIGN_EXECUTE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} table:{}", req.table_name)),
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let statements = match action {
            TableLifecycleAction::Create { design } => {
                dialect.create_table_sql(design.schema_name.as_deref(), &design.table_name, design)?
            }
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
        let pooled = self.pools.borrow(connection_id).await?;
        for stmt in &preview.statements {
            pooled
                .session()
                .execute_update(stmt, &[], 60, CancellationToken::new())
                .await?;
        }
        self.metadata.invalidate_connection(connection_id).await;

        let (audit_action, table_name) = match action {
            TableLifecycleAction::Create { design } => ("TABLE_CREATE", design.table_name.as_str()),
            TableLifecycleAction::Rename { table_name, .. } => ("TABLE_RENAME", table_name.as_str()),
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let qualified = dialect.qualified_name(change.schema_name.as_deref(), &change.table_name);
        for token in [&change.engine, &change.charset, &change.collation].into_iter().flatten() {
            if !token.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(ZqlError::bad_request(
                    OpsMsg::InvalidMysqlTableOptions.text(),
                ));
            }
        }
        if change.auto_increment.is_some_and(|v| v < 1)
            || change.table_comment.as_deref().is_some_and(|v| v.contains(['\\', '\0']))
        {
            return Err(ZqlError::bad_request(
                OpsMsg::InvalidAutoIncrementOrComment.text(),
            ));
        }
        let mut clauses = Vec::new();
        if let Some(eng) = change.engine.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            validate_mysql_ident_token(OpsMsg::MysqlIdentEngine, eng)?;
            clauses.push(format!("ENGINE = {eng}"));
        }
        if let Some(cs) = change.charset.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            validate_mysql_ident_token(OpsMsg::MysqlIdentCharset, cs)?;
            clauses.push(format!("DEFAULT CHARSET = {cs}"));
        }
        if let Some(col) = change.collation.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
            target: Some(format!("connection:{connection_id} table:{}", change.table_name)),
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
        assert!(validate_mysql_ident_token(OpsMsg::MysqlIdentCollate, "utf8mb4_0900_ai_ci").is_ok());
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
}
