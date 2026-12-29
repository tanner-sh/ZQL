use super::{AgentProbeInfo, ConnectParams, agent::AgentSession, uses_postgres_wire_protocol};
use crate::i18n::drivers::{
    DriverMsg, format_action_hint_missing_companions, format_action_hint_prepare_or_import_jar,
    format_endpoint_note, format_external_agent_not_found, format_h2_pg_compat_hint,
    format_jdbc_missing_bundled_agent, format_jdbc_missing_java,
    format_summary_external_agent_detected, format_summary_jdbc_missing_companions,
    format_summary_jdbc_ready,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{OnceLock, RwLock};
use zql_core::{
    DbType, DriverMatrixEntry, DriverMode, DriverRuntimeOverview, DriverRuntimeStatus, DriverTier,
    ErrorCode, JavaRuntimeSource, ZqlError, ZqlResult,
};
use zql_store::AppHome;

pub const ENV_DRIVERS_DIR: &str = "ZQL_DRIVERS_DIR";
pub const ENV_JAVA_BIN: &str = "ZQL_JAVA_BIN";
pub const ENV_JDBC_AGENT_JAR: &str = "ZQL_JDBC_AGENT_JAR";
pub const ENV_JDBC_EXTRA_JARS: &str = "ZQL_JDBC_EXTRA_JARS";
/// File inside `<drivers_root>/jre/` recording the active managed JRE subdirectory name.
pub const MANAGED_JRE_CURRENT_FILE: &str = "current";

/// Detailed result of executing `<java> -version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JavaProbeOutcome {
    Supported { banner: String, version: String },
    TooOld { banner: String, major: u32 },
    Unrecognized { detail: String },
}

/// Per-directory discovery and download isolation policy for `drivers_root`.
///
/// Allows tests to validate missing-component and offline diagnostic paths
/// concurrently without mutating process-wide environment variables or
/// triggering live Maven/Adoptium network downloads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriverIsolationPolicy {
    /// Ignore host environment overrides (`ZQL_JDBC_AGENT_JAR`, `ZQL_JAVA_BIN`,
    /// `ZQL_JDBC_EXTRA_JARS`, `ZQL_AGENT_BIN_*`) and executable-adjacent agent
    /// bundles; inspect only artifacts inside `drivers_root`.
    pub isolate_from_host_env: bool,
    /// Reject automatic remote Maven/Adoptium downloads for this `drivers_root`.
    pub disable_auto_download: bool,
}

/// RAII guard restoring default driver discovery for `root` on drop.
pub struct DriverIsolationGuard {
    root: PathBuf,
}

impl Drop for DriverIsolationGuard {
    fn drop(&mut self) {
        if let Some(map) = ISOLATION_POLICIES.get()
            && let Ok(mut guard) = map.write()
        {
            guard.remove(&self.root);
        }
    }
}

static ISOLATION_POLICIES: OnceLock<RwLock<HashMap<PathBuf, DriverIsolationPolicy>>> =
    OnceLock::new();

/// Register a thread-safe isolation policy scoped exclusively to `root`.
pub fn isolate_drivers_root(
    root: impl Into<PathBuf>,
    policy: DriverIsolationPolicy,
) -> DriverIsolationGuard {
    let root = root.into();
    let map = ISOLATION_POLICIES.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(mut guard) = map.write() {
        guard.insert(root.clone(), policy);
    }
    DriverIsolationGuard { root }
}

pub(crate) fn isolation_policy_for(drivers_root: &Path) -> DriverIsolationPolicy {
    let Some(map) = ISOLATION_POLICIES.get() else {
        return DriverIsolationPolicy::default();
    };
    let Ok(guard) = map.read() else {
        return DriverIsolationPolicy::default();
    };
    if guard.is_empty() {
        return DriverIsolationPolicy::default();
    }
    if let Some(policy) = guard.get(drivers_root) {
        return *policy;
    }
    guard
        .iter()
        .find(|(root, _)| drivers_root.starts_with(root))
        .map(|(_, policy)| *policy)
        .unwrap_or_default()
}

/// Concrete execution route resolved from `ConnectParams` and local runtime capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverRoute {
    NativeBuiltin,
    ExternalBinaryAgent {
        binary_path: PathBuf,
    },
    JdbcAgent {
        java_bin: PathBuf,
        agent_jar: PathBuf,
        jdbc_dir: PathBuf,
        extra_jars: Vec<PathBuf>,
    },
}

/// Resolve the root directory containing `agents/` and `jdbc/`.
pub fn resolve_drivers_root(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if let Ok(env_dir) = std::env::var(ENV_DRIVERS_DIR) {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(home) = AppHome::resolve() {
        return home.drivers_dir();
    }
    std::env::temp_dir().join("zql-drivers")
}

/// Locate `bin/java` (or `bin/java.exe`) inside a JRE/JDK directory tree in a deterministic order.
pub(crate) fn find_java_executable_in_tree(root: &Path) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    for direct in [
        root.join("bin").join(exe),
        root.join("Contents").join("Home").join("bin").join(exe),
    ] {
        if direct.is_file() {
            return Some(direct);
        }
    }
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
        std::collections::VecDeque::from([(root.to_path_buf(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if depth > 6 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                queue.push_back((path, depth + 1));
            } else if meta.is_file()
                && path.file_name().and_then(|name| name.to_str()) == Some(exe)
                && path
                    .parent()
                    .and_then(|parent| parent.file_name())
                    .and_then(|name| name.to_str())
                    == Some("bin")
            {
                return Some(path);
            }
        }
    }
    None
}

fn read_managed_jre_current_dir(jre_root: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(jre_root.join(MANAGED_JRE_CURRENT_FILE)).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', '\0'])
    {
        return None;
    }
    let candidate = jre_root.join(trimmed);
    candidate.is_dir().then_some(candidate)
}

/// Locate a ZQL-managed JRE binary under `<drivers_root>/jre` deterministically.
pub fn find_managed_java_bin(drivers_root: &Path) -> Option<PathBuf> {
    let jre_root = drivers_root.join("jre");
    if !jre_root.is_dir() {
        return None;
    }
    // 1. Honor the explicit `current` pointer file when present and valid.
    if let Some(active_dir) = read_managed_jre_current_dir(&jre_root)
        && let Some(java) = find_java_executable_in_tree(&active_dir)
    {
        return Some(java);
    }

    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    // 2. Direct `<drivers_root>/jre/bin/java` or macOS `<drivers_root>/jre/Contents/Home/bin/java`.
    for direct in [
        jre_root.join("bin").join(exe),
        jre_root.join("Contents").join("Home").join("bin").join(exe),
    ] {
        if direct.is_file() {
            return Some(direct);
        }
    }

    // 3. Scan managed version subdirectories deterministically (newest mtime first, then name desc).
    let Ok(entries) = std::fs::read_dir(&jre_root) else {
        return None;
    };
    let mut subdirs: Vec<(std::time::SystemTime, String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((mtime, name, path))
        })
        .collect();
    subdirs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, _, dir) in subdirs {
        if let Some(java) = find_java_executable_in_tree(&dir) {
            return Some(java);
        }
    }
    None
}

/// Locate a usable `java` executable and report where it was discovered
/// (`ZQL_JAVA_BIN` -> managed JRE -> `JAVA_HOME` -> `PATH`).
pub fn find_java_bin_with_source(drivers_root: &Path) -> Option<(PathBuf, JavaRuntimeSource)> {
    let isolate = isolation_policy_for(drivers_root).isolate_from_host_env;
    if !isolate && let Ok(explicit) = std::env::var(ENV_JAVA_BIN) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some((p, JavaRuntimeSource::EnvVar));
        }
    }

    if let Some(managed) = find_managed_java_bin(drivers_root) {
        return Some((managed, JavaRuntimeSource::Managed));
    }

    let exe = if cfg!(windows) { "java.exe" } else { "java" };

    if !isolate && let Ok(java_home) = std::env::var("JAVA_HOME") {
        let trimmed = java_home.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed).join("bin").join(exe);
            if candidate.is_file() && probe_java_version(&candidate).is_some() {
                return Some((candidate, JavaRuntimeSource::JavaHome));
            }
        }
    }

    if !isolate && let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe);
            if candidate.is_file() && probe_java_version(&candidate).is_some() {
                return Some((candidate, JavaRuntimeSource::Path));
            }
        }
    }
    None
}

/// Locate a usable `java` executable (explicit env -> managed JRE -> JAVA_HOME -> PATH).
pub fn find_java_bin(drivers_root: &Path) -> Option<PathBuf> {
    find_java_bin_with_source(drivers_root).map(|(p, _)| p)
}

/// Probe `java -version` with detailed classification (Java 17+ / too old / unrecognized).
pub fn probe_java_version_detailed(java_bin: &Path) -> Result<JavaProbeOutcome, std::io::Error> {
    let out = Command::new(java_bin).arg("-version").output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if out.status.success() {
        for line in &combined {
            if let Some((major, version)) = parse_java_version_line(line) {
                if major >= 17 {
                    return Ok(JavaProbeOutcome::Supported {
                        banner: (*line).to_string(),
                        version,
                    });
                }
                return Ok(JavaProbeOutcome::TooOld {
                    banner: (*line).to_string(),
                    major,
                });
            }
        }
    }

    let snippet = combined
        .first()
        .copied()
        .map(|s| s.chars().take(160).collect::<String>())
        .unwrap_or_else(|| format!("exit {}", out.status));
    Ok(JavaProbeOutcome::Unrecognized { detail: snippet })
}

/// Probe the first banner line from `java -version` when it reports Java 17 or newer.
pub fn probe_java_version(java_bin: &Path) -> Option<String> {
    match probe_java_version_detailed(java_bin).ok()? {
        JavaProbeOutcome::Supported { banner, .. } => Some(banner),
        _ => None,
    }
}

pub(crate) fn parse_java_version_line(line: &str) -> Option<(u32, String)> {
    let (_, rest) = line.split_once("version \"")?;
    let raw_version = rest.split('"').next()?.trim();
    if raw_version.is_empty() {
        return None;
    }
    let mut parts = raw_version.split(['.', '-', '+', '_']);
    let first = parts.next()?.parse::<u32>().ok()?;
    let major = if first == 1 {
        parts.next().and_then(|p| p.parse::<u32>().ok()).unwrap_or(1)
    } else {
        first
    };
    Some((major, raw_version.to_string()))
}

#[cfg(test)]
fn supports_agent_java(line: &str) -> bool {
    parse_java_version_line(line).is_some_and(|(major, _)| major >= 17)
}

/// Locate the generic `zql-jdbc-agent.jar` binary.
pub fn find_jdbc_agent_jar(drivers_root: &Path) -> Option<PathBuf> {
    let isolate = isolation_policy_for(drivers_root).isolate_from_host_env;
    if !isolate && let Ok(explicit) = std::env::var(ENV_JDBC_AGENT_JAR) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let mut candidates = vec![
        drivers_root.join("agents").join("zql-jdbc-agent.jar"),
        drivers_root.join("zql-jdbc-agent.jar"),
    ];

    if !isolate
        && let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        candidates.push(exe_dir.join("agents").join("zql-jdbc-agent.jar"));
        candidates.push(exe_dir.join("zql-jdbc-agent.jar"));
        if let Some(parent) = exe_dir.parent() {
            candidates.push(
                parent
                    .join("Resources")
                    .join("agents")
                    .join("zql-jdbc-agent.jar"),
            );
            candidates.push(parent.join("agents").join("zql-jdbc-agent.jar"));
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// Locate an optional standalone native binary agent for `db_type` (Tier 2 extension slot).
pub fn find_external_agent_bin(db_type: DbType, drivers_root: &Path) -> Option<PathBuf> {
    let isolate = isolation_policy_for(drivers_root).isolate_from_host_env;
    if !isolate {
        let env_key = format!(
            "ZQL_AGENT_BIN_{}",
            db_type.code().to_ascii_uppercase().replace('-', "_")
        );
        if let Ok(explicit) = std::env::var(&env_key) {
            let p = PathBuf::from(explicit.trim());
            if p.is_file() {
                return Some(p);
            }
        }
        if db_type == DbType::OceanBaseOracle
            && let Ok(explicit) = std::env::var("ZQL_AGENT_BIN_ORACLE")
        {
            let p = PathBuf::from(explicit.trim());
            if p.is_file() {
                return Some(p);
            }
        }
    }

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let mut names = vec![format!("zql-agent-{}{suffix}", db_type.code())];
    if db_type == DbType::OceanBaseOracle {
        names.push(format!("zql-agent-oracle{suffix}"));
    }

    let mut search_dirs = vec![drivers_root.join("agents"), drivers_root.to_path_buf()];
    if !isolate
        && let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        search_dirs.push(exe_dir.join("agents"));
        if let Some(parent) = exe_dir.parent() {
            search_dirs.push(parent.join("Resources").join("agents"));
            search_dirs.push(parent.join("agents"));
        }
    }

    for dir in search_dirs {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Probe a Tier 2 standalone native binary agent via sessionless `session.ping`.
pub async fn probe_external_agent(binary_path: &Path) -> ZqlResult<AgentProbeInfo> {
    AgentSession::probe_binary(binary_path).await
}

/// Probe the Tier 3 generic JDBC agent via sessionless `session.ping`.
pub async fn probe_jdbc_agent(explicit_drivers_dir: Option<&Path>) -> ZqlResult<AgentProbeInfo> {
    let drivers_root = resolve_drivers_root(explicit_drivers_dir);
    let route = resolve_jdbc_route(DbType::Oracle, "", &drivers_root)?;
    match route {
        DriverRoute::JdbcAgent {
            java_bin,
            agent_jar,
            jdbc_dir,
            extra_jars,
        } => AgentSession::probe_jdbc(&java_bin, &agent_jar, &jdbc_dir, &extra_jars).await,
        _ => Err(ZqlError::internal(
            DriverMsg::UnexpectedJdbcAgentRoute.text(),
        )),
    }
}

pub(super) fn is_h2_pg_agent_url(jdbc_url: &str) -> bool {
    let lower = jdbc_url.trim().to_ascii_lowercase();
    lower.starts_with("jdbc:h2:pg:") || lower.starts_with("h2:pg:")
}

/// Collect all `.jar` files from `<drivers_root>/jdbc` plus optional `ZQL_JDBC_EXTRA_JARS`.
pub fn collect_jdbc_jars(drivers_root: &Path) -> Vec<PathBuf> {
    let mut jars = Vec::new();
    let jdbc_dir = drivers_root.join("jdbc");
    if let Ok(entries) = std::fs::read_dir(&jdbc_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
            {
                jars.push(path);
            }
        }
    }
    if !isolation_policy_for(drivers_root).isolate_from_host_env
        && let Ok(extra) = std::env::var(ENV_JDBC_EXTRA_JARS)
    {
        for path in std::env::split_paths(&extra) {
            if path.is_file() && !jars.contains(&path) {
                jars.push(path);
            }
        }
    }
    jars.sort();
    jars
}

pub(super) fn list_installed_external_agents(drivers_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let agents_dir = drivers_root.join("agents");
    if let Ok(entries) = std::fs::read_dir(&agents_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.starts_with("zql-agent-")
                && !name.ends_with(".jar")
            {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out
}

pub fn recommended_jdbc_jar_hint(db_type: DbType) -> &'static str {
    match db_type {
        DbType::Oracle => DriverMsg::JarHintOracle.text(),
        DbType::OceanBaseOracle => "oceanbase-client-*.jar",
        DbType::Dameng => "DmJdbcDriver18.jar",
        DbType::H2 => DriverMsg::JarHintH2.text(),
        DbType::SqlServer => DriverMsg::JarHintSqlServer.text(),
        DbType::PostgreSql => DriverMsg::JarHintPostgreSql.text(),
        DbType::MySql | DbType::OceanBaseMySql => DriverMsg::JarHintMySql.text(),
        DbType::MariaDb => DriverMsg::JarHintMariaDb.text(),
        DbType::Sqlite => DriverMsg::JarHintSqlite.text(),
        DbType::ClickHouse => DriverMsg::JarHintClickHouse.text(),
    }
}

pub fn matches_jdbc_jar(db_type: DbType, path: &Path) -> bool {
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

    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".jar")
                && !lower.ends_with("-sources.jar")
                && !lower.ends_with("-javadoc.jar")
                && patterns.iter().any(|pat| lower.contains(pat))
        })
}

pub fn matches_companion_jdbc_jar(db_type: DbType, artifact_id: &str, path: &Path) -> bool {
    let patterns: &[&str] = match (db_type, artifact_id) {
        (DbType::Oracle, "orai18n") => &["orai18n"],
        _ => return false,
    };

    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".jar")
                && !lower.ends_with("-sources.jar")
                && !lower.ends_with("-javadoc.jar")
                && patterns.iter().any(|pat| lower.contains(pat))
        })
}

pub fn missing_companion_artifacts(
    db_type: DbType,
    jars: &[PathBuf],
) -> Vec<super::components::MavenArtifact> {
    super::components::companion_maven_artifacts(db_type)
        .into_iter()
        .filter(|companion| {
            !jars
                .iter()
                .any(|path| matches_companion_jdbc_jar(db_type, &companion.artifact_id, path))
        })
        .collect()
}

pub fn match_jdbc_jars_for_db(db_type: DbType, jars: &[PathBuf]) -> Vec<String> {
    let companions = super::components::companion_maven_artifacts(db_type);
    jars.iter()
        .filter(|path| {
            matches_jdbc_jar(db_type, path)
                || companions
                    .iter()
                    .any(|c| matches_companion_jdbc_jar(db_type, &c.artifact_id, path))
        })
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .map(ToString::to_string)
        .collect()
}

pub fn has_native_builtin(db_type: DbType, jdbc_url: &str) -> bool {
    match db_type {
        DbType::Sqlite => true,
        DbType::PostgreSql => cfg!(feature = "driver-postgres"),
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => cfg!(feature = "driver-mysql"),
        DbType::SqlServer => cfg!(feature = "driver-mssql"),
        DbType::ClickHouse => cfg!(feature = "driver-clickhouse"),
        DbType::H2 => {
            cfg!(feature = "driver-postgres") && uses_postgres_wire_protocol(db_type, jdbc_url)
        }
        DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => false,
    }
}

#[cfg(not(all(
    feature = "driver-postgres",
    feature = "driver-mysql",
    feature = "driver-mssql",
    feature = "driver-clickhouse"
)))]
fn disabled_builtin_feature(db_type: DbType, jdbc_url: &str) -> Option<&'static str> {
    match db_type {
        DbType::PostgreSql if !cfg!(feature = "driver-postgres") => Some("driver-postgres"),
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql
            if !cfg!(feature = "driver-mysql") =>
        {
            Some("driver-mysql")
        }
        DbType::SqlServer if !cfg!(feature = "driver-mssql") => Some("driver-mssql"),
        DbType::ClickHouse if !cfg!(feature = "driver-clickhouse") => Some("driver-clickhouse"),
        DbType::H2
            if !cfg!(feature = "driver-postgres")
                && uses_postgres_wire_protocol(db_type, jdbc_url) =>
        {
            Some("driver-postgres")
        }
        _ => None,
    }
}

fn endpoint_note(db_type: DbType, jdbc_url: &str) -> String {
    match super::parse_endpoint(db_type, jdbc_url) {
        Some(ep) => format_endpoint_note(&ep.host, ep.port),
        None => String::new(),
    }
}

fn resolve_jdbc_route(
    db_type: DbType,
    jdbc_url: &str,
    drivers_root: &Path,
) -> ZqlResult<DriverRoute> {
    let jdbc_dir = drivers_root.join("jdbc");
    let ep_note = endpoint_note(db_type, jdbc_url);
    let Some(java_bin) = find_java_bin(drivers_root) else {
        return Err(ZqlError::new(
            501,
            ErrorCode::ConnectionTestFailed,
            format_jdbc_missing_java(db_type, &ep_note),
        ));
    };

    let Some(agent_jar) = find_jdbc_agent_jar(drivers_root) else {
        return Err(ZqlError::new(
            501,
            ErrorCode::ConnectionTestFailed,
            format_jdbc_missing_bundled_agent(db_type, &ep_note),
        ));
    };

    let extra_jars = if !isolation_policy_for(drivers_root).isolate_from_host_env
        && let Ok(extra) = std::env::var(ENV_JDBC_EXTRA_JARS)
    {
        std::env::split_paths(&extra)
            .filter(|p| p.is_file())
            .collect()
    } else {
        Vec::new()
    };

    Ok(DriverRoute::JdbcAgent {
        java_bin,
        agent_jar,
        jdbc_dir,
        extra_jars,
    })
}

/// Resolve the driver execution route for `params` according to ZQL's tiered driver strategy.
pub fn resolve_driver_route(params: &ConnectParams) -> ZqlResult<DriverRoute> {
    let drivers_root = resolve_drivers_root(params.drivers_dir.as_deref());
    let native_ok = has_native_builtin(params.db_type, &params.jdbc_url);

    match params.driver_mode {
        DriverMode::Native => {
            if native_ok {
                Ok(DriverRoute::NativeBuiltin)
            } else {
                #[cfg(not(all(
                    feature = "driver-postgres",
                    feature = "driver-mysql",
                    feature = "driver-mssql",
                    feature = "driver-clickhouse"
                )))]
                if let Some(missing) = disabled_builtin_feature(params.db_type, &params.jdbc_url) {
                    return Err(super::unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        missing,
                    ));
                }
                if params.db_type == DbType::H2 {
                    Err(super::unsupported::h2_embedded_diagnostic(&params.jdbc_url))
                } else {
                    Err(super::unsupported::proprietary_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                    ))
                }
            }
        }
        DriverMode::ExternalAgent => {
            if let Some(binary_path) = find_external_agent_bin(params.db_type, &drivers_root) {
                Ok(DriverRoute::ExternalBinaryAgent { binary_path })
            } else {
                let env_suffix = params.db_type.code().to_ascii_uppercase().replace('-', "_");
                Err(ZqlError::new(
                    501,
                    ErrorCode::ConnectionTestFailed,
                    format_external_agent_not_found(
                        params.db_type,
                        drivers_root.join("agents").display(),
                        params.db_type.code(),
                        &env_suffix,
                    ),
                ))
            }
        }
        DriverMode::JdbcAgent => {
            resolve_jdbc_route(params.db_type, &params.jdbc_url, &drivers_root)
        }
        DriverMode::Auto => {
            if native_ok {
                return Ok(DriverRoute::NativeBuiltin);
            }
            if params.db_type == DbType::H2 && !is_h2_pg_agent_url(&params.jdbc_url) {
                // Embedded H2 (`jdbc:h2:mem:` / `jdbc:h2:file:`) prefers JDBC Agent over `zql-agent-h2`
                // because `zql-agent-h2` speaks H2 PostgreSQL Wire Server protocol.
                if let Ok(route) =
                    resolve_jdbc_route(params.db_type, &params.jdbc_url, &drivers_root)
                {
                    return Ok(route);
                }
                if let Some(binary_path) = find_external_agent_bin(params.db_type, &drivers_root) {
                    return Ok(DriverRoute::ExternalBinaryAgent { binary_path });
                }
                let jdbc_err = resolve_jdbc_route(params.db_type, &params.jdbc_url, &drivers_root)
                    .unwrap_err();
                return Err(ZqlError::new(
                    501,
                    ErrorCode::ConnectionTestFailed,
                    format_h2_pg_compat_hint(&jdbc_err.message),
                ));
            }
            if let Some(binary_path) = find_external_agent_bin(params.db_type, &drivers_root) {
                return Ok(DriverRoute::ExternalBinaryAgent { binary_path });
            }
            match resolve_jdbc_route(params.db_type, &params.jdbc_url, &drivers_root) {
                Ok(route) => Ok(route),
                Err(jdbc_err) => {
                    if params.db_type == DbType::H2 {
                        Err(ZqlError::new(
                            501,
                            ErrorCode::ConnectionTestFailed,
                            format_h2_pg_compat_hint(&jdbc_err.message),
                        ))
                    } else {
                        Err(jdbc_err)
                    }
                }
            }
        }
    }
}

/// Inspect the local driver directory, Java runtime, external agents, and JDBC JAR inventory.
pub fn inspect_driver_overview(explicit_drivers_dir: Option<&Path>) -> DriverRuntimeOverview {
    let drivers_root = resolve_drivers_root(explicit_drivers_dir);
    let agents_dir = drivers_root.join("agents");
    let jdbc_dir = drivers_root.join("jdbc");
    let managed_jre_dir = drivers_root.join("jre");

    let (java_bin, java_source) = match find_java_bin_with_source(&drivers_root) {
        Some((bin, src)) => (Some(bin), Some(src)),
        None => (None, None),
    };
    let java_version = java_bin.as_deref().and_then(probe_java_version);
    let jdbc_agent_jar = find_jdbc_agent_jar(&drivers_root);
    let jdbc_agent_ready = java_bin.is_some() && jdbc_agent_jar.is_some();
    let all_jars = collect_jdbc_jars(&drivers_root);
    let installed_jdbc_jars: Vec<String> = all_jars
        .iter()
        .filter_map(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })
        .collect();
    let installed_external_agents = list_installed_external_agents(&drivers_root);

    let mut entries = Vec::with_capacity(DbType::ALL.len());
    for &db_type in DbType::ALL {
        let tier = db_type.default_driver_tier();
        let native_builtin = matches!(tier, DriverTier::Native) && has_native_builtin(db_type, "");
        let external_agent = find_external_agent_bin(db_type, &drivers_root);
        let has_primary_jar = all_jars.iter().any(|p| matches_jdbc_jar(db_type, p));
        let missing_companions = missing_companion_artifacts(db_type, &all_jars);
        let matched_jars = match_jdbc_jars_for_db(db_type, &all_jars);
        let jar_hint = recommended_jdbc_jar_hint(db_type).to_string();

        let mut supported_modes = vec![DriverMode::Auto];
        if native_builtin || db_type == DbType::H2 {
            supported_modes.push(DriverMode::Native);
        }
        supported_modes.push(DriverMode::ExternalAgent);
        supported_modes.push(DriverMode::JdbcAgent);

        let (effective_mode, status, summary, action_hint) = if native_builtin {
            let summary = match db_type {
                DbType::SqlServer => DriverMsg::SummaryNativeSqlServer.text().to_string(),
                DbType::ClickHouse => DriverMsg::SummaryNativeClickHouse.text().to_string(),
                DbType::Sqlite => DriverMsg::SummaryNativeSqlite.text().to_string(),
                DbType::PostgreSql => DriverMsg::SummaryNativePostgreSql.text().to_string(),
                _ => DriverMsg::SummaryNativeMySql.text().to_string(),
            };
            (
                DriverMode::Native,
                DriverRuntimeStatus::Ready,
                summary,
                None,
            )
        } else if let Some(ref agent_path) = external_agent {
            (
                DriverMode::ExternalAgent,
                DriverRuntimeStatus::Ready,
                format_summary_external_agent_detected(
                    agent_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("zql-agent"),
                ),
                None,
            )
        } else if java_bin.is_none() {
            let summary = if db_type == DbType::H2 {
                DriverMsg::SummaryH2MissingRuntime.text().to_string()
            } else {
                DriverMsg::SummaryGenericMissingRuntime.text().to_string()
            };
            (
                DriverMode::JdbcAgent,
                DriverRuntimeStatus::MissingRuntime,
                summary,
                Some(DriverMsg::ActionHintAutoDownloadOrManage.text().into()),
            )
        } else if jdbc_agent_jar.is_none() {
            (
                DriverMode::JdbcAgent,
                DriverRuntimeStatus::MissingAgent,
                DriverMsg::SummaryMissingAgentJar.text().to_string(),
                Some(DriverMsg::ActionHintRepairBundledAgent.text().to_string()),
            )
        } else if !has_primary_jar {
            let summary = if db_type == DbType::H2 {
                DriverMsg::SummaryH2MissingDriverJar.text().to_string()
            } else {
                DriverMsg::SummaryGenericMissingDriverJar.text().to_string()
            };
            (
                DriverMode::JdbcAgent,
                DriverRuntimeStatus::MissingDriverJar,
                summary,
                Some(format_action_hint_prepare_or_import_jar(&jar_hint)),
            )
        } else if !missing_companions.is_empty() {
            let missing_names: Vec<&str> = missing_companions
                .iter()
                .map(|c| c.artifact_id.as_str())
                .collect();
            let loaded_joined = matched_jars.join(", ");
            let missing_joined = missing_names.join(", ");
            (
                DriverMode::JdbcAgent,
                DriverRuntimeStatus::MissingDriverJar,
                format_summary_jdbc_missing_companions(&loaded_joined, &missing_joined),
                Some(format_action_hint_missing_companions(&missing_joined)),
            )
        } else {
            (
                DriverMode::JdbcAgent,
                DriverRuntimeStatus::Ready,
                format_summary_jdbc_ready(&matched_jars.join(", ")),
                None,
            )
        };

        entries.push(DriverMatrixEntry {
            db_type,
            label: db_type.label().to_string(),
            tier,
            native_builtin,
            effective_mode,
            supported_modes,
            status,
            external_agent_path: external_agent.map(|p| p.display().to_string()),
            matched_jdbc_jars: matched_jars,
            recommended_jar_hint: Some(jar_hint),
            summary,
            action_hint,
        });
    }

    DriverRuntimeOverview {
        drivers_dir: drivers_root.display().to_string(),
        agents_dir: agents_dir.display().to_string(),
        jdbc_drivers_dir: jdbc_dir.display().to_string(),
        managed_jre_dir: managed_jre_dir.display().to_string(),
        java_bin: java_bin.map(|p| p.display().to_string()),
        java_version,
        java_source,
        jdbc_agent_jar: jdbc_agent_jar.map(|p| p.display().to_string()),
        jdbc_agent_ready,
        installed_jdbc_jars,
        installed_external_agents,
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn sample_params(db_type: DbType, url: &str, mode: DriverMode, dir: PathBuf) -> ConnectParams {
        ConnectParams {
            db_type,
            jdbc_url: url.into(),
            username: "sa".into(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: mode,
            drivers_dir: Some(dir),
            readonly: false,
        }
    }

    #[test]
    fn agent_needs_real_java_17_or_newer() {
        assert!(supports_agent_java(
            r#"openjdk version "17.0.15" 2025-04-15"#
        ));
        assert!(supports_agent_java(r#"java version "21" 2023-09-19 LTS"#));
        assert!(!supports_agent_java(r#"java version "1.8.0_202""#));
        assert!(!supports_agent_java("Unable to locate a Java Runtime."));
    }

    #[test]
    fn pinned_jars_match_their_database_without_hiding_oceanbase() {
        for &db in DbType::ALL {
            if let Some(artifact) = super::super::components::default_maven_artifact(db) {
                assert!(matches_jdbc_jar(db, Path::new(&artifact.file_name())));
                assert_eq!(artifact.sha256.len(), 64);
                assert!(artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            }
            for companion in super::super::components::companion_maven_artifacts(db) {
                assert!(matches_companion_jdbc_jar(
                    db,
                    &companion.artifact_id,
                    Path::new(&companion.file_name())
                ));
                assert!(!matches_jdbc_jar(db, Path::new(&companion.file_name())));
                assert_eq!(companion.sha256.len(), 64);
                assert!(companion.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
        assert!(!matches_jdbc_jar(
            DbType::OceanBaseOracle,
            Path::new("ojdbc11.jar")
        ));
        assert!(!matches_jdbc_jar(
            DbType::MySql,
            Path::new("oceanbase-client.jar")
        ));
        assert!(!matches_jdbc_jar(
            DbType::H2,
            Path::new("h2-2.2.224-sources.jar")
        ));
        assert!(matches_companion_jdbc_jar(
            DbType::Oracle,
            "orai18n",
            Path::new("orai18n.jar")
        ));
        assert!(!matches_companion_jdbc_jar(
            DbType::Oracle,
            "orai18n",
            Path::new("orai18n-23.26.4.0.0-sources.jar")
        ));
    }

    #[test]
    fn auto_routes_tier1_and_h2_pg_to_native() {
        let dir = std::env::temp_dir().join(format!("zql-drv-test-{}", Uuid::new_v4()));
        let sqlite = sample_params(
            DbType::Sqlite,
            "jdbc:sqlite::memory:",
            DriverMode::Auto,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&sqlite).unwrap(),
            DriverRoute::NativeBuiltin
        );

        #[cfg(feature = "driver-postgres")]
        {
            let pg = sample_params(
                DbType::PostgreSql,
                "jdbc:postgresql://localhost:5432/demo",
                DriverMode::Auto,
                dir.clone(),
            );
            assert_eq!(
                resolve_driver_route(&pg).unwrap(),
                DriverRoute::NativeBuiltin
            );

            let h2_pg = sample_params(
                DbType::H2,
                "jdbc:postgresql://localhost:5435/demo",
                DriverMode::Auto,
                dir.clone(),
            );
            assert_eq!(
                resolve_driver_route(&h2_pg).unwrap(),
                DriverRoute::NativeBuiltin
            );
        }

        let oracle_native = sample_params(
            DbType::Oracle,
            "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
            DriverMode::Native,
            dir,
        );
        let err = resolve_driver_route(&oracle_native).unwrap_err();
        assert_eq!(err.status, 501);
    }

    #[cfg(unix)]
    #[test]
    fn installer_does_not_shadow_jdbc_with_diagnostic_binaries() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-install-{}", Uuid::new_v4()));
        let tools = dir.join("tools");
        let binaries = dir.join("native-agent/target/release");
        let root = dir.join("drivers");
        for directory in [
            &tools,
            &binaries,
            &root.join("jre/bin"),
            &root.join("jdbc"),
            &root.join("agents"),
        ] {
            std::fs::create_dir_all(directory).unwrap();
        }
        for file in [
            "agents/zql-jdbc-agent.jar",
            "jre/bin/java",
            "jdbc/ojdbc11.jar",
            "jdbc/orai18n.jar",
            "jdbc/DmJdbcDriver18.jar",
        ] {
            std::fs::write(root.join(file), b"test").unwrap();
        }
        std::fs::write(binaries.join("zql-native-agent"), b"test").unwrap();
        let cargo = tools.join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = dir.join("install_agents.sh");
        std::fs::write(
            &script,
            include_str!("../../../../agents/install_agents.sh"),
        )
        .unwrap();
        let install = |extra: &[&str]| {
            let output = Command::new("sh")
                .arg(&script)
                .arg("--skip-jdbc")
                .args(extra)
                .env_remove("CARGO_TARGET_DIR")
                .env("PATH", format!("{}:/bin:/usr/bin", tools.display()))
                .env("ZQL_HOME", &dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        install(&[]);
        for db in [DbType::Oracle, DbType::Dameng] {
            let params = sample_params(db, db.default_url(), DriverMode::Auto, root.clone());
            assert!(matches!(
                resolve_driver_route(&params).unwrap(),
                DriverRoute::JdbcAgent { .. }
            ));
        }
        install(&["--features", "oci,dpi"]);
        for db in [DbType::Oracle, DbType::Dameng] {
            let params = sample_params(
                db,
                db.default_url(),
                DriverMode::ExternalAgent,
                root.clone(),
            );
            assert!(matches!(
                resolve_driver_route(&params).unwrap(),
                DriverRoute::ExternalBinaryAgent { .. }
            ));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn external_agent_slot_takes_priority_in_auto_for_tier2() {
        let dir = std::env::temp_dir().join(format!("zql-drv-agent-{}", Uuid::new_v4()));
        let agents_dir = dir.join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        let fake_bin = agents_dir.join(format!("zql-agent-oracle{suffix}"));
        std::fs::write(&fake_bin, b"placeholder").unwrap();

        let ora = sample_params(
            DbType::Oracle,
            "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
            DriverMode::Auto,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&ora).unwrap(),
            DriverRoute::ExternalBinaryAgent {
                binary_path: fake_bin.clone()
            }
        );

        // OceanBase-Oracle also reuses `zql-agent-oracle` when present
        let ob_ora = sample_params(
            DbType::OceanBaseOracle,
            "jdbc:oceanbase://localhost:2881/demo",
            DriverMode::Auto,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&ob_ora).unwrap(),
            DriverRoute::ExternalBinaryAgent {
                binary_path: fake_bin
            }
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overview_covers_all_11_db_types_and_matches_jars() {
        let dir = std::env::temp_dir().join(format!("zql-drv-overview-{}", Uuid::new_v4()));
        let jdbc_dir = dir.join("jdbc");
        std::fs::create_dir_all(&jdbc_dir).unwrap();
        std::fs::write(jdbc_dir.join("DmJdbcDriver18.jar"), b"fake").unwrap();
        std::fs::write(jdbc_dir.join("ojdbc11.jar"), b"fake").unwrap();

        let ov = inspect_driver_overview(Some(&dir));
        assert_eq!(ov.entries.len(), DbType::ALL.len());
        let dm = ov
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Dameng)
            .unwrap();
        assert_eq!(dm.matched_jdbc_jars, vec!["DmJdbcDriver18.jar"]);
        let ora = ov
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Oracle)
            .unwrap();
        assert_eq!(ora.matched_jdbc_jars, vec!["ojdbc11.jar"]);
        let sqlite = ov
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Sqlite)
            .unwrap();
        assert_eq!(sqlite.status, DriverRuntimeStatus::Ready);
        assert_eq!(sqlite.tier, DriverTier::Native);
        #[cfg(feature = "driver-postgres")]
        {
            let pg = ov
                .entries
                .iter()
                .find(|e| e.db_type == DbType::PostgreSql)
                .unwrap();
            assert_eq!(pg.status, DriverRuntimeStatus::Ready);
            assert_eq!(pg.tier, DriverTier::Native);
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oracle_overview_requires_orai18n_companion_for_ready_status() {
        let dir = std::env::temp_dir().join(format!("zql-drv-ora-i18n-{}", Uuid::new_v4()));
        let jdbc_dir = dir.join("jdbc");
        let agents_dir = dir.join("agents");
        let jre_bin_dir = dir.join("jre").join("bin");
        std::fs::create_dir_all(&jdbc_dir).unwrap();
        std::fs::create_dir_all(&agents_dir).unwrap();
        std::fs::create_dir_all(&jre_bin_dir).unwrap();
        let java_exe = if cfg!(windows) { "java.exe" } else { "java" };
        std::fs::write(jre_bin_dir.join(java_exe), b"fake-java").unwrap();
        std::fs::write(agents_dir.join("zql-jdbc-agent.jar"), b"fake-agent").unwrap();
        std::fs::write(jdbc_dir.join("ojdbc11-23.26.4.0.0.jar"), b"fake-ojdbc").unwrap();

        let ov = inspect_driver_overview(Some(&dir));
        let ora = ov
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Oracle)
            .unwrap();
        assert_eq!(ora.status, DriverRuntimeStatus::MissingDriverJar);
        assert_eq!(ora.matched_jdbc_jars, vec!["ojdbc11-23.26.4.0.0.jar"]);
        assert!(ora.summary.contains("orai18n"));

        std::fs::write(jdbc_dir.join("orai18n-23.26.4.0.0.jar"), b"fake-orai18n").unwrap();
        let ov2 = inspect_driver_overview(Some(&dir));
        let ora2 = ov2
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Oracle)
            .unwrap();
        assert_eq!(ora2.status, DriverRuntimeStatus::Ready);
        assert_eq!(
            ora2.matched_jdbc_jars,
            vec!["ojdbc11-23.26.4.0.0.jar", "orai18n-23.26.4.0.0.jar"]
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tier2_native_agents_route_dm_and_h2_pg_correctly() {
        let dir = std::env::temp_dir().join(format!("zql-drv-tier2-{}", Uuid::new_v4()));
        let agents_dir = dir.join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        let dm_bin = agents_dir.join(format!("zql-agent-dm{suffix}"));
        let h2_bin = agents_dir.join(format!("zql-agent-h2{suffix}"));
        std::fs::write(&dm_bin, b"placeholder").unwrap();
        std::fs::write(&h2_bin, b"placeholder").unwrap();

        // Dameng Auto routes to Tier 2 zql-agent-dm when installed
        let dm = sample_params(
            DbType::Dameng,
            "jdbc:dm://localhost:5236",
            DriverMode::Auto,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&dm).unwrap(),
            DriverRoute::ExternalBinaryAgent {
                binary_path: dm_bin.clone()
            }
        );

        // H2 `jdbc:h2:pg://` Auto routes to Tier 2 zql-agent-h2
        let h2_pg_agent = sample_params(
            DbType::H2,
            "jdbc:h2:pg://localhost:5435/demo",
            DriverMode::Auto,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&h2_pg_agent).unwrap(),
            DriverRoute::ExternalBinaryAgent {
                binary_path: h2_bin.clone()
            }
        );

        // H2 explicit ExternalAgent mode always routes to zql-agent-h2
        let h2_ext = sample_params(
            DbType::H2,
            "jdbc:h2:mem:demo",
            DriverMode::ExternalAgent,
            dir.clone(),
        );
        assert_eq!(
            resolve_driver_route(&h2_ext).unwrap(),
            DriverRoute::ExternalBinaryAgent {
                binary_path: h2_bin
            }
        );

        let ov = inspect_driver_overview(Some(&dir));
        assert!(
            ov.installed_external_agents
                .iter()
                .any(|n| n.starts_with("zql-agent-dm"))
        );
        assert!(
            ov.installed_external_agents
                .iter()
                .any(|n| n.starts_with("zql-agent-h2"))
        );
        let dm_entry = ov
            .entries
            .iter()
            .find(|e| e.db_type == DbType::Dameng)
            .unwrap();
        assert_eq!(dm_entry.effective_mode, DriverMode::ExternalAgent);
        assert_eq!(dm_entry.status, DriverRuntimeStatus::Ready);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drivers_root_isolation_guard_scopes_discovery_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!("zql-drv-iso-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("agents")).unwrap();
        {
            let _guard = isolate_drivers_root(
                &dir,
                DriverIsolationPolicy {
                    isolate_from_host_env: true,
                    disable_auto_download: true,
                },
            );
            assert!(isolation_policy_for(&dir).isolate_from_host_env);
            assert!(isolation_policy_for(&dir).disable_auto_download);
            assert!(find_jdbc_agent_jar(&dir).is_none());
            // Placing an agent inside the isolated root itself is still discovered.
            let local_jar = dir.join("agents").join("zql-jdbc-agent.jar");
            std::fs::write(&local_jar, b"fake").unwrap();
            assert_eq!(find_jdbc_agent_jar(&dir), Some(local_jar));
        }
        assert_eq!(isolation_policy_for(&dir), DriverIsolationPolicy::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
