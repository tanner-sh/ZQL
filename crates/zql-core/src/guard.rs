use crate::enums::{Environment, StatementKind};
use crate::error::{ErrorCode, ZqlError, ZqlResult};
use crate::i18n::messages;
use crate::models::ConnectionProfile;

/// Unified safety gate enforcing read-only, production confirmation, and unscoped mutation rules.
pub struct ExecutionGuard;

impl ExecutionGuard {
    /// Validate write/DDL/production/unscoped-mutation safety before executing a statement or script.
    pub fn check_execution(
        connection: &ConnectionProfile,
        kind: StatementKind,
        production_confirmation: Option<&str>,
        unscoped_statements: &[String],
        unscoped_confirmed: bool,
    ) -> ZqlResult<()> {
        Self::check_readonly(connection, kind)?;
        Self::check_production(connection, production_confirmation)?;
        Self::check_unscoped_mutations(unscoped_statements, unscoped_confirmed)?;
        Ok(())
    }

    /// Reject any non-Query operation on a read-only connection.
    pub fn check_readonly(connection: &ConnectionProfile, kind: StatementKind) -> ZqlResult<()> {
        if connection.readonly && kind != StatementKind::Query {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyConnection,
                messages::format_guard_readonly(&connection.name),
            ));
        }
        Ok(())
    }

    /// Require exact connection name confirmation for any gated operation on a `prod` connection.
    pub fn check_production(
        connection: &ConnectionProfile,
        production_confirmation: Option<&str>,
    ) -> ZqlResult<()> {
        if connection.environment == Environment::Prod {
            let confirmed = production_confirmation
                .map(|v| v == connection.name)
                .unwrap_or(false);
            if !confirmed {
                return Err(ZqlError::conflict(
                    ErrorCode::ProductionConfirmationRequired,
                    messages::format_guard_production(&connection.name),
                )
                .with_confirmation_text(&connection.name));
            }
        }
        Ok(())
    }

    /// Require explicit secondary confirmation when any `UPDATE` or `DELETE` lacks a top-level `WHERE`.
    pub fn check_unscoped_mutations(
        unscoped_statements: &[String],
        unscoped_confirmed: bool,
    ) -> ZqlResult<()> {
        if !unscoped_statements.is_empty() && !unscoped_confirmed {
            return Err(ZqlError::conflict(
                ErrorCode::UnscopedMutationConfirmationRequired,
                messages::format_guard_unscoped_mutations(unscoped_statements.len()),
            )
            .with_statements(unscoped_statements.to_vec()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::DbType;
    use crate::models::SshTunnelSummary;

    fn sample_conn(env: Environment, readonly: bool) -> ConnectionProfile {
        ConnectionProfile {
            id: 1,
            name: "prod-orders".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://localhost:5432/orders".into(),
            username: "app".into(),
            environment: env,
            readonly,
            driver_mode: crate::enums::DriverMode::Auto,
            group_name: None,
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn readonly_blocks_mutations_and_ddl_but_allows_queries() {
        let conn = sample_conn(Environment::Dev, true);
        assert!(
            ExecutionGuard::check_execution(&conn, StatementKind::Query, None, &[], false).is_ok()
        );
        let err = ExecutionGuard::check_execution(&conn, StatementKind::Mutation, None, &[], false)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ReadonlyConnection);
        assert_eq!(err.status, 403);
        let err = ExecutionGuard::check_execution(&conn, StatementKind::Ddl, None, &[], false)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ReadonlyConnection);
    }

    #[test]
    fn production_requires_exact_connection_name() {
        let conn = sample_conn(Environment::Prod, false);
        let err =
            ExecutionGuard::check_execution(&conn, StatementKind::Query, Some("wrong"), &[], false)
                .unwrap_err();
        assert_eq!(err.code, ErrorCode::ProductionConfirmationRequired);
        assert_eq!(err.status, 409);
        assert_eq!(err.confirmation_text.as_deref(), Some("prod-orders"));

        assert!(
            ExecutionGuard::check_execution(
                &conn,
                StatementKind::Query,
                Some("prod-orders"),
                &[],
                false
            )
            .is_ok()
        );
    }

    #[test]
    fn unscoped_mutation_requires_secondary_confirmation() {
        let conn = sample_conn(Environment::Dev, false);
        let stmts = vec!["DELETE FROM orders".to_string()];
        let err =
            ExecutionGuard::check_execution(&conn, StatementKind::Mutation, None, &stmts, false)
                .unwrap_err();
        assert_eq!(err.code, ErrorCode::UnscopedMutationConfirmationRequired);
        assert_eq!(err.statements, stmts);

        assert!(
            ExecutionGuard::check_execution(&conn, StatementKind::Mutation, None, &stmts, true)
                .is_ok()
        );
    }

    #[test]
    fn guard_messages_localize_without_altering_codes_or_confirmation_text() {
        use crate::i18n::{Locale, contains_cjk, with_locale};

        let ro_conn = sample_conn(Environment::Dev, true);
        let prod_conn = sample_conn(Environment::Prod, false);
        let dev_conn = sample_conn(Environment::Dev, false);

        for &locale in Locale::ALL {
            with_locale(locale, || {
                let err =
                    ExecutionGuard::check_readonly(&ro_conn, StatementKind::Mutation).unwrap_err();
                assert_eq!(err.code, ErrorCode::ReadonlyConnection);
                assert_eq!(err.status, 403);
                assert!(err.message.contains("prod-orders"));
                if locale == Locale::En {
                    assert!(!contains_cjk(&err.message));
                }

                let err = ExecutionGuard::check_production(&prod_conn, Some("wrong")).unwrap_err();
                assert_eq!(err.code, ErrorCode::ProductionConfirmationRequired);
                assert_eq!(err.status, 409);
                assert_eq!(err.confirmation_text.as_deref(), Some("prod-orders"));
                assert!(err.message.contains("prod-orders"));
                if locale == Locale::En {
                    assert!(!contains_cjk(&err.message));
                }
                assert!(ExecutionGuard::check_production(&prod_conn, Some("prod-orders")).is_ok());

                let one = vec!["DELETE FROM orders".to_string()];
                let err1 = ExecutionGuard::check_unscoped_mutations(&one, false).unwrap_err();
                assert_eq!(err1.code, ErrorCode::UnscopedMutationConfirmationRequired);
                assert_eq!(err1.statements, one);
                if locale == Locale::En {
                    assert!(err1.message.contains("1 UPDATE/DELETE statement without"));
                    assert!(!contains_cjk(&err1.message));
                }

                let two = vec![
                    "DELETE FROM orders".to_string(),
                    "UPDATE orders SET x=1".to_string(),
                ];
                let err2 = ExecutionGuard::check_unscoped_mutations(&two, false).unwrap_err();
                assert_eq!(err2.code, ErrorCode::UnscopedMutationConfirmationRequired);
                if locale == Locale::En {
                    assert!(err2.message.contains("2 UPDATE/DELETE statements without"));
                    assert!(!contains_cjk(&err2.message));
                }
                assert!(
                    ExecutionGuard::check_execution(
                        &dev_conn,
                        StatementKind::Mutation,
                        None,
                        &two,
                        true
                    )
                    .is_ok()
                );
            });
        }
    }
}
