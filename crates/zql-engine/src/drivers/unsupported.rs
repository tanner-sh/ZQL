use super::{parse_endpoint, sanitize_jdbc_url_for_display};
use crate::i18n::drivers::{
    DriverMsg, format_driver_not_ready, format_endpoint_parsed, format_endpoint_unrecognized,
    format_h2_embedded_diagnostic,
};
use zql_core::{DbType, ErrorCode, ZqlError};

/// Actionable diagnostic when Oracle / OceanBase-Oracle / Dameng native client libraries
/// are not configured in this pure-Rust build.
pub fn proprietary_driver_diagnostic(db_type: DbType, jdbc_url: &str) -> ZqlError {
    let safe_url = sanitize_jdbc_url_for_display(jdbc_url);
    let endpoint_note = match parse_endpoint(db_type, jdbc_url) {
        Some(ep) => format_endpoint_parsed(&ep.host, ep.port, &ep.database),
        None => format_endpoint_unrecognized(&safe_url),
    };
    let hint = match db_type {
        DbType::Oracle | DbType::OceanBaseOracle => DriverMsg::NativeHintOracle.text(),
        DbType::Dameng => DriverMsg::NativeHintDameng.text(),
        _ => DriverMsg::NativeHintDisabled.text(),
    };
    ZqlError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format_driver_not_ready(db_type, &endpoint_note, hint),
    )
}

/// Actionable diagnostic when an embedded JVM H2 URL (`jdbc:h2:mem:` / `jdbc:h2:file:`) is given.
pub fn h2_embedded_diagnostic(jdbc_url: &str) -> ZqlError {
    let safe_url = sanitize_jdbc_url_for_display(jdbc_url);
    ZqlError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format_h2_embedded_diagnostic(&safe_url),
    )
}

/// Structured 501 diagnostic when a built-in native driver was excluded at compile time
/// via Cargo feature flags (for example `--no-default-features`).
#[cfg(any(
    test,
    not(all(
        feature = "driver-postgres",
        feature = "driver-mysql",
        feature = "driver-mssql",
        feature = "driver-clickhouse"
    ))
))]
pub fn feature_disabled_driver_diagnostic(
    db_type: DbType,
    jdbc_url: &str,
    feature_name: &'static str,
) -> ZqlError {
    let safe_url = sanitize_jdbc_url_for_display(jdbc_url);
    let endpoint_note = match parse_endpoint(db_type, jdbc_url) {
        Some(ep) => format_endpoint_parsed(&ep.host, ep.port, &ep.database),
        None => format_endpoint_unrecognized(&safe_url),
    };
    ZqlError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format!(
            "{} built-in native driver is not enabled in this build (missing Cargo feature `{feature_name}`). {endpoint_note}",
            db_type.label()
        ),
    )
    .with_details(serde_json::json!({
        "dbType": db_type.code(),
        "missingFeature": feature_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_disabled_driver_diagnostic_redacts_unrecognized_url_credentials() {
        let cases = [
            (
                DbType::PostgreSql,
                "driver-postgres",
                "badscheme://admin:SuperSecret99@db.internal:5432/prod?password=QuerySecret&token=Tok42",
                &["SuperSecret99", "QuerySecret", "Tok42"][..],
            ),
            (
                DbType::SqlServer,
                "driver-mssql",
                "jdbc:sqlserver://;user=sa;password=SemicolonSecret;pwd=PwdSecret;encrypt=true",
                &["SemicolonSecret", "PwdSecret"][..],
            ),
            (
                DbType::MySql,
                "driver-mysql",
                "not-a-valid-url?password=LeakMePlease&sslPassword=SslLeak",
                &["LeakMePlease", "SslLeak"][..],
            ),
        ];

        for (db_type, feature_name, raw_url, secrets) in cases {
            let err = feature_disabled_driver_diagnostic(db_type, raw_url, feature_name);
            assert_eq!(err.status, 501);
            assert_eq!(err.code, ErrorCode::ConnectionTestFailed);
            assert_eq!(
                err.details
                    .as_ref()
                    .and_then(|d| d.get("missingFeature"))
                    .and_then(|v| v.as_str()),
                Some(feature_name)
            );
            for secret in secrets {
                assert!(
                    !err.message.contains(secret),
                    "feature_disabled_driver_diagnostic leaked secret `{secret}` in message: {}",
                    err.message
                );
            }
        }
    }

    #[test]
    fn proprietary_and_h2_diagnostics_redact_url_credentials() {
        let ora_err = proprietary_driver_diagnostic(
            DbType::Oracle,
            "jdbc:oracle:thin:scott/OracleSecret@not-parseable?password=QueryLeak",
        );
        assert_eq!(ora_err.status, 501);
        assert!(!ora_err.message.contains("OracleSecret"));
        assert!(!ora_err.message.contains("QueryLeak"));

        let h2_err = h2_embedded_diagnostic("jdbc:h2:mem:test;USER=sa;PASSWORD=H2SecretPass");
        assert_eq!(h2_err.status, 501);
        assert!(!h2_err.message.contains("H2SecretPass"));
    }
}
