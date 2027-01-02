//! 固定版本 JDBC 驱动制品清单与文件名匹配规则（纯逻辑，支持 native 与 wasm32）。

use crate::enums::DbType;
use crate::i18n::messages::CoreMsg;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A pinned Maven Central artifact used for a JDBC driver.
///
/// Versions are intentionally supplied by ZQL's component manifest. The
/// downloader never resolves `latest` or follows a dependency graph.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MavenArtifact {
    pub component_id: String,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub sha256: String,
    pub license: Option<String>,
    pub db_type: DbType,
}

impl MavenArtifact {
    pub fn jar_url(&self) -> String {
        let group_path = self.group_id.replace('.', "/");
        format!(
            "https://repo1.maven.org/maven2/{group_path}/{artifact}/{version}/{artifact}-{version}.jar",
            artifact = self.artifact_id,
            version = self.version
        )
    }

    pub fn file_name(&self) -> String {
        format!("{}-{}.jar", self.artifact_id, self.version)
    }

    pub fn matches_pinned(&self, other: &Self) -> bool {
        self.component_id == other.component_id
            && self.group_id == other.group_id
            && self.artifact_id == other.artifact_id
            && self.version == other.version
            && self.sha256 == other.sha256
            && self.db_type == other.db_type
    }
}

/// Return the pinned public JDBC artifacts used by the automatic component
/// bootstrap. A missing entry deliberately falls back to the user-import or
/// enterprise-mirror flow instead of guessing a vendor package.
pub fn default_maven_artifact(db_type: DbType) -> Option<MavenArtifact> {
    let (component_id, group_id, artifact_id, version, sha256, license) = match db_type {
        DbType::H2 => (
            "h2-jdbc",
            "com.h2database",
            "h2",
            "2.2.224",
            "b9d8f19358ada82a4f6eb5b174c6cfe320a375b5a9cb5a4fe456d623e6e55497",
            "MPL-2.0 OR EPL-1.0",
        ),
        DbType::SqlServer => (
            "sqlserver-jdbc",
            "com.microsoft.sqlserver",
            "mssql-jdbc",
            "13.2.1.jre11",
            "2d137aa308c78932878952fe3624ea090ecfe644414b8b23e71a305f425698c5",
            "MIT",
        ),
        DbType::Oracle => (
            "oracle-jdbc",
            "com.oracle.database.jdbc",
            "ojdbc11",
            "23.26.4.0.0",
            "df977e9291499cd4ceee7d577462c285987dd2ad0216637c0865eb98956a9e6e",
            "Oracle FUTC",
        ),
        DbType::OceanBaseOracle => (
            "oceanbase-oracle-jdbc",
            "com.oceanbase",
            "oceanbase-client",
            "2.4.6",
            "16cd8a39b17f46260edaf1f93dc9d2313e544057eea97826b0be3d0014fa05f6",
            "LGPL-2.1",
        ),
        DbType::Dameng => (
            "dameng-jdbc",
            "com.dameng",
            "DmJdbcDriver18",
            "8.1.2.192",
            "afc60f332c8b79d514c1c19d2b58164c3e42112fea455eae68c9d56716834a97",
            CoreMsg::DriverVendorLicense.text(),
        ),
        _ => return None,
    };
    Some(MavenArtifact {
        component_id: component_id.to_string(),
        group_id: group_id.to_string(),
        artifact_id: artifact_id.to_string(),
        version: version.to_string(),
        sha256: sha256.to_string(),
        license: Some(license.to_string()),
        db_type,
    })
}

/// Return pinned companion JAR artifacts required alongside the primary JDBC driver
/// (e.g. `orai18n` for Oracle non-UTF-8 character sets such as `ZHS16GBK`).
pub fn companion_maven_artifacts(db_type: DbType) -> Vec<MavenArtifact> {
    match db_type {
        DbType::Oracle => vec![MavenArtifact {
            component_id: "oracle-jdbc-i18n".to_string(),
            group_id: "com.oracle.database.nls".to_string(),
            artifact_id: "orai18n".to_string(),
            version: "23.26.4.0.0".to_string(),
            sha256: "684a2e3469cdfdf96275ebe0d548b5366d8ec511de1ba36b13920d7afe0b084b".to_string(),
            license: Some("Oracle FUTC".to_string()),
            db_type,
        }],
        _ => Vec::new(),
    }
}

/// Return all pinned Maven artifacts (primary driver + required companions) for `db_type`.
pub fn default_maven_artifacts(db_type: DbType) -> Vec<MavenArtifact> {
    let mut out = Vec::new();
    if let Some(primary) = default_maven_artifact(db_type) {
        out.push(primary);
        out.extend(companion_maven_artifacts(db_type));
    }
    out
}

/// Check whether a bare filename matches a primary JDBC JAR for `db_type`.
pub fn matches_jdbc_jar_name(db_type: DbType, file_name: &str) -> bool {
    let patterns: &[&str] = match db_type {
        DbType::Oracle => &["ojdbc", "oracle"],
        DbType::OceanBaseOracle => &["oceanbase"],
        DbType::Dameng => &["dmjdbc", "dm8", "dameng"],
        DbType::H2 => &["h2-", "h2."],
        DbType::SqlServer => &["mssql-jdbc", "sqljdbc", "jtds"],
        DbType::PostgreSql => &["postgresql"],
        DbType::MySql => &["mysql-connector"],
        DbType::OceanBaseMySql => &["mysql-connector", "oceanbase"],
        DbType::MariaDb => &["mariadb-java-client"],
        DbType::Sqlite => &["sqlite-jdbc"],
        DbType::ClickHouse => &["clickhouse-jdbc"],
    };

    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".jar")
        && !lower.ends_with("-sources.jar")
        && !lower.ends_with("-javadoc.jar")
        && patterns.iter().any(|pat| lower.contains(pat))
}

pub fn matches_jdbc_jar(db_type: DbType, path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches_jdbc_jar_name(db_type, name))
}

/// Check whether a bare filename matches a companion JDBC JAR (such as Oracle `orai18n`).
pub fn matches_companion_jdbc_jar_name(db_type: DbType, artifact_id: &str, file_name: &str) -> bool {
    let patterns: &[&str] = match (db_type, artifact_id) {
        (DbType::Oracle, "orai18n") => &["orai18n"],
        _ => return false,
    };

    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".jar")
        && !lower.ends_with("-sources.jar")
        && !lower.ends_with("-javadoc.jar")
        && patterns.iter().any(|pat| lower.contains(pat))
}

pub fn matches_companion_jdbc_jar(db_type: DbType, artifact_id: &str, path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches_companion_jdbc_jar_name(db_type, artifact_id, name))
}
