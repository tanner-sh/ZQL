use chrono::Utc;
use rusqlite::{Connection, params};
use zql_core::{ErrorCode, ZqlError, ZqlResult};

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

/// Latest applied SQLite schema version persisted in `PRAGMA user_version` for O(1) startup checks.
pub const LATEST_SCHEMA_VERSION: i64 = 5;

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_34_tables",
        sql: INITIAL_SCHEMA_SQL,
    },
    Migration {
        version: 2,
        name: "indexes_and_lockout_columns",
        sql: INDEXES_SQL,
    },
    Migration {
        version: 3,
        name: "connection_driver_mode",
        sql: CONNECTION_DRIVER_MODE_SQL,
    },
    Migration {
        version: 4,
        name: "rbac_and_token_indexes",
        sql: RBAC_AND_TOKEN_INDEXES_SQL,
    },
    Migration {
        version: 5,
        name: "backup_retention_and_schedule_anchor",
        sql: BACKUP_RETENTION_AND_SCHEDULE_ANCHOR_SQL,
    },
];

/// Run all pending deterministic SQLite schema migrations and seed singleton settings rows.
/// Fast-paths warm databases in a single `PRAGMA user_version` read once already at `LATEST_SCHEMA_VERSION`.
pub fn run_migrations(conn: &mut Connection) -> ZqlResult<()> {
    let current_version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sql_err)?;
    if current_version == LATEST_SCHEMA_VERSION {
        return Ok(());
    }

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )
    .map_err(sql_err)?;

    for m in MIGRATIONS {
        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM schema_migrations WHERE version = ?1",
                params![m.version],
                |row| row.get(0),
            )
            .map_err(sql_err)?;
        if applied > 0 {
            continue;
        }
        let tx = conn.transaction().map_err(sql_err)?;
        tx.execute_batch(m.sql).map_err(sql_err)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![m.version, m.name, Utc::now().to_rfc3339()],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
    }

    // Seed singleton rows idempotently
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO remote_pool_settings (id, maximum_pool_size, updated_at) VALUES (1, 10, ?1)",
        params![&now],
    )
    .map_err(sql_err)?;
    conn.execute(
        "INSERT OR IGNORE INTO mcp_settings (
            id, enabled, default_query_rows, max_query_rows, max_result_cells,
            max_result_text_chars, max_cell_text_chars, max_sql_chars,
            query_timeout_seconds, execute_timeout_seconds, export_max_kilobytes,
            script_max_concurrent_per_connection, metadata_page_size, max_metadata_page_size,
            table_page_size, max_table_page_size, session_ttl_minutes, created_at, updated_at
        ) VALUES (
            1, 1, 100, 500, 20000,
            1000000, 20000, 200000,
            30, 60, 1024,
            1, 50, 200,
            50, 100, 120, ?1, ?1
        )",
        params![&now],
    )
    .map_err(sql_err)?;

    conn.execute_batch(&format!("PRAGMA user_version = {LATEST_SCHEMA_VERSION};"))
        .map_err(sql_err)?;

    Ok(())
}

fn sql_err(err: rusqlite::Error) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        format!("SQLite migration error: {err}"),
    )
}

const INITIAL_SCHEMA_SQL: &str = r#"
-- 1. Connections & Pool Settings
CREATE TABLE IF NOT EXISTS db_connection (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    db_type TEXT NOT NULL,
    jdbc_url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    encrypted_password TEXT,
    environment TEXT NOT NULL DEFAULT 'dev',
    readonly INTEGER NOT NULL DEFAULT 0,
    group_name TEXT,
    tags TEXT,
    default_schema TEXT,
    init_sql TEXT,
    description TEXT,
    ssh_enabled INTEGER NOT NULL DEFAULT 0,
    ssh_host TEXT,
    ssh_port INTEGER DEFAULT 22,
    ssh_username TEXT,
    ssh_auth_mode TEXT DEFAULT 'PASSWORD',
    ssh_encrypted_password TEXT,
    ssh_encrypted_private_key TEXT,
    ssh_encrypted_passphrase TEXT,
    ssh_server_fingerprint TEXT,
    ssh_skip_host_key_check INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS remote_pool_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    maximum_pool_size INTEGER NOT NULL DEFAULT 10,
    updated_at TEXT NOT NULL
);

-- 2. SQL History, Snippets, File Executions, Command Window, Table Relations
CREATE TABLE IF NOT EXISTS sql_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL,
    sql_text TEXT NOT NULL,
    sql_type TEXT NOT NULL,
    status TEXT NOT NULL,
    elapsed_ms INTEGER NOT NULL,
    error_message TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_snippet (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    description TEXT,
    sql_text TEXT NOT NULL,
    db_type TEXT,
    tags TEXT,
    parameters_json TEXT,
    visibility TEXT NOT NULL DEFAULT 'PRIVATE',
    owner_user_id INTEGER,
    use_count INTEGER NOT NULL DEFAULT 0,
    last_used_at TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_file_execution (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL,
    connection_name TEXT NOT NULL,
    target_db_type TEXT NOT NULL,
    file_name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    detected_charset TEXT NOT NULL DEFAULT 'UTF-8',
    statement_delimiter TEXT,
    transaction_mode TEXT NOT NULL DEFAULT 'AUTOCOMMIT',
    end_of_file_action TEXT NOT NULL DEFAULT 'ROLLBACK',
    transaction_control_count INTEGER NOT NULL DEFAULT 0,
    opaque_count INTEGER NOT NULL DEFAULT 0,
    commit_count INTEGER NOT NULL DEFAULT 0,
    rollback_count INTEGER NOT NULL DEFAULT 0,
    last_commit_index INTEGER,
    transaction_outcome TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    processed_bytes INTEGER NOT NULL DEFAULT 0,
    statement_total INTEGER NOT NULL DEFAULT 0,
    statement_done INTEGER NOT NULL DEFAULT 0,
    failed_start_line INTEGER,
    failed_end_line INTEGER,
    failed_sql TEXT,
    compilation_errors TEXT,
    message TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    actor TEXT NOT NULL DEFAULT 'desktop',
    owner_agent_id TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_command_job (
    job_id INTEGER PRIMARY KEY REFERENCES sql_file_execution(id) ON DELETE CASCADE,
    on_error TEXT NOT NULL DEFAULT 'STOP',
    failed_count INTEGER NOT NULL DEFAULT 0,
    first_failed_index INTEGER,
    log_count INTEGER NOT NULL DEFAULT 0,
    log_truncated INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS sql_command_log (
    job_id INTEGER NOT NULL REFERENCES sql_command_job(job_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    statement_index INTEGER,
    start_line INTEGER,
    end_line INTEGER,
    elapsed_ms INTEGER,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (job_id, seq)
);

CREATE TABLE IF NOT EXISTS table_relation (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    relation_key TEXT NOT NULL,
    left_table TEXT NOT NULL,
    left_column TEXT NOT NULL,
    right_table TEXT NOT NULL,
    right_column TEXT NOT NULL,
    status TEXT NOT NULL,
    source TEXT NOT NULL,
    decided_by TEXT,
    decided_at TEXT NOT NULL,
    UNIQUE (connection_id, relation_key)
);

-- 3. Storage Profiles, Backup Tasks & History, Restore Uploads & Jobs
CREATE TABLE IF NOT EXISTS storage_profile (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    type TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER,
    base_path TEXT,
    username TEXT,
    encrypted_password TEXT,
    smb_share TEXT,
    smb_domain TEXT,
    nfs_export_path TEXT,
    nfs_uid INTEGER,
    nfs_gid INTEGER,
    nfs_groups TEXT,
    ftp_tls_mode TEXT,
    sftp_auth_mode TEXT,
    encrypted_private_key TEXT,
    encrypted_private_key_passphrase TEXT,
    server_fingerprint TEXT,
    skip_server_verification INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_test_status TEXT,
    last_test_message TEXT,
    last_tested_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_task (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    schema_name TEXT,
    table_name TEXT,
    backup_method TEXT NOT NULL DEFAULT 'SQL',
    tool_path TEXT,
    extra_args TEXT,
    native_connect_name TEXT,
    cron TEXT,
    schedule_zone TEXT DEFAULT 'UTC',
    retention_count INTEGER DEFAULT 10,
    storage_profile_id INTEGER REFERENCES storage_profile(id),
    remote_path TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_status TEXT,
    last_message TEXT,
    last_file_path TEXT,
    last_file_size INTEGER,
    last_run_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_task_table (
    task_id INTEGER NOT NULL REFERENCES backup_task(id) ON DELETE CASCADE,
    target_order INTEGER NOT NULL,
    table_name TEXT NOT NULL,
    PRIMARY KEY (task_id, target_order)
);

CREATE TABLE IF NOT EXISTS backup_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES backup_task(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL,
    status TEXT NOT NULL,
    message TEXT,
    file_path TEXT,
    remote_path TEXT,
    storage_profile_id INTEGER,
    staging_file_path TEXT,
    upload_status TEXT,
    file_size INTEGER,
    checksum_sha256 TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL,
    finished_at TEXT
);

CREATE TABLE IF NOT EXISTS restore_upload (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    original_name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    file_format TEXT NOT NULL,
    source_db_type TEXT,
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS restore_job (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_kind TEXT NOT NULL,
    source_id INTEGER NOT NULL,
    source_name TEXT NOT NULL,
    source_file_path TEXT NOT NULL,
    source_checksum TEXT,
    file_format TEXT NOT NULL,
    source_db_type TEXT,
    target_connection_id INTEGER NOT NULL,
    target_db_type TEXT NOT NULL,
    conflict_mode TEXT NOT NULL,
    namespace_mapping TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    progress_current INTEGER NOT NULL DEFAULT 0,
    progress_total INTEGER NOT NULL DEFAULT 0,
    message TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    actor TEXT NOT NULL DEFAULT 'desktop',
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

-- 4. Scheduled Exports & Schema Snapshots
CREATE TABLE IF NOT EXISTS scheduled_query (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sql_text TEXT NOT NULL,
    export_format TEXT NOT NULL,
    cron TEXT NOT NULL,
    schedule_zone TEXT NOT NULL DEFAULT 'UTC',
    enabled INTEGER NOT NULL DEFAULT 1,
    production_confirmed INTEGER NOT NULL DEFAULT 0,
    last_run_at TEXT,
    last_status TEXT,
    last_message TEXT,
    last_file TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scheduled_query_run (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES scheduled_query(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL,
    task_name TEXT NOT NULL,
    status TEXT NOT NULL,
    message TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    file_name TEXT,
    file_path TEXT,
    file_size INTEGER
);

CREATE TABLE IF NOT EXISTS schema_snapshot (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    schema_name TEXT NOT NULL,
    label TEXT,
    table_count INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    content TEXT NOT NULL,
    captured_by TEXT NOT NULL,
    captured_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS schema_snapshot_target (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    schema_name TEXT NOT NULL,
    cron TEXT NOT NULL,
    schedule_zone TEXT NOT NULL DEFAULT 'UTC',
    enabled INTEGER NOT NULL DEFAULT 1,
    keep_snapshots INTEGER NOT NULL DEFAULT 30,
    last_run_at TEXT,
    last_status TEXT,
    last_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (connection_id, schema_name)
);

-- 5. Heterogeneous Migration Engine (.zqlpkg)
CREATE TABLE IF NOT EXISTS migration_artifact (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    storage_profile_id INTEGER,
    remote_path TEXT,
    file_size INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    source_db_type TEXT NOT NULL,
    source_version TEXT,
    source_schema TEXT,
    format_version INTEGER NOT NULL DEFAULT 1,
    table_count INTEGER NOT NULL DEFAULT 0,
    total_rows INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    manifest_json TEXT NOT NULL,
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    expires_at TEXT
);

CREATE TABLE IF NOT EXISTS migration_job (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    mode TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_connection_id INTEGER,
    source_artifact_id INTEGER,
    source_db_type TEXT NOT NULL,
    source_schema TEXT,
    target_connection_id INTEGER,
    target_db_type TEXT NOT NULL,
    target_schema TEXT,
    output_artifact_id INTEGER,
    conflict_mode TEXT NOT NULL,
    options_json TEXT NOT NULL,
    assessment_json TEXT,
    snapshot_token TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    total_items INTEGER NOT NULL DEFAULT 0,
    completed_items INTEGER NOT NULL DEFAULT 0,
    failed_items INTEGER NOT NULL DEFAULT 0,
    total_rows INTEGER NOT NULL DEFAULT 0,
    migrated_rows INTEGER NOT NULL DEFAULT 0,
    migrated_bytes INTEGER NOT NULL DEFAULT 0,
    verify_status TEXT,
    verify_report_json TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS migration_item (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id INTEGER NOT NULL REFERENCES migration_job(id) ON DELETE CASCADE,
    item_kind TEXT NOT NULL,
    source_name TEXT NOT NULL,
    target_name TEXT NOT NULL,
    table_id TEXT,
    execution_order INTEGER NOT NULL,
    status TEXT NOT NULL,
    source_rows INTEGER DEFAULT 0,
    migrated_rows INTEGER DEFAULT 0,
    migrated_bytes INTEGER DEFAULT 0,
    total_parts INTEGER DEFAULT 0,
    completed_parts INTEGER DEFAULT 0,
    checkpoint_json TEXT,
    ddl_json TEXT,
    warnings_json TEXT,
    verify_status TEXT,
    verify_detail_json TEXT,
    error_message TEXT,
    started_at TEXT,
    finished_at TEXT
);

-- 6. MCP Server Settings & Agents
CREATE TABLE IF NOT EXISTS mcp_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 1,
    default_query_rows INTEGER NOT NULL DEFAULT 100,
    max_query_rows INTEGER NOT NULL DEFAULT 500,
    max_result_cells INTEGER NOT NULL DEFAULT 20000,
    max_result_text_chars INTEGER NOT NULL DEFAULT 1000000,
    max_cell_text_chars INTEGER NOT NULL DEFAULT 20000,
    max_sql_chars INTEGER NOT NULL DEFAULT 200000,
    query_timeout_seconds INTEGER NOT NULL DEFAULT 30,
    execute_timeout_seconds INTEGER NOT NULL DEFAULT 60,
    export_max_kilobytes INTEGER NOT NULL DEFAULT 1024,
    script_max_concurrent_per_connection INTEGER NOT NULL DEFAULT 1,
    metadata_page_size INTEGER NOT NULL DEFAULT 50,
    max_metadata_page_size INTEGER NOT NULL DEFAULT 200,
    table_page_size INTEGER NOT NULL DEFAULT 50,
    max_table_page_size INTEGER NOT NULL DEFAULT 100,
    session_ttl_minutes INTEGER NOT NULL DEFAULT 120,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_agent (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    agent_id TEXT NOT NULL UNIQUE,
    key_hash TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    allow_production INTEGER NOT NULL DEFAULT 0,
    allow_connection_management INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_agent_connection (
    agent_id TEXT NOT NULL REFERENCES mcp_agent(agent_id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    access_level TEXT NOT NULL DEFAULT 'READ_ONLY',
    PRIMARY KEY (agent_id, connection_id)
);

CREATE TABLE IF NOT EXISTS mcp_allowed_origin (
    origin TEXT PRIMARY KEY
);

-- 7. Users, Groups, Connection Access, PATs, Audit Log + Chain
CREATE TABLE IF NOT EXISTS app_user (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL DEFAULT 'LOCAL',
    subject TEXT,
    username TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    password_hash TEXT,
    role TEXT NOT NULL DEFAULT 'OPERATOR',
    enabled INTEGER NOT NULL DEFAULT 1,
    auth_version INTEGER NOT NULL DEFAULT 1,
    failed_login_attempts INTEGER NOT NULL DEFAULT 0,
    locked_until TEXT,
    last_login_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_user_group (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_user_group_member (
    group_id INTEGER NOT NULL REFERENCES app_user_group(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES app_user(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (group_id, user_id)
);

CREATE TABLE IF NOT EXISTS connection_access_policy (
    connection_id INTEGER PRIMARY KEY REFERENCES db_connection(id) ON DELETE CASCADE,
    access_mode TEXT NOT NULL DEFAULT 'OPEN',
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS connection_access_grant (
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    grantee_type TEXT NOT NULL,
    grantee_id INTEGER NOT NULL,
    permission TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (connection_id, grantee_type, grantee_id, permission)
);

CREATE TABLE IF NOT EXISTS app_access_token (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES app_user(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    secret_hash TEXT NOT NULL,
    issued_auth_version INTEGER NOT NULL,
    issued_provider TEXT NOT NULL,
    connection_scope TEXT NOT NULL DEFAULT 'ALL',
    expires_at TEXT,
    last_used_at TEXT,
    last_used_ip TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_access_token_connection (
    token_id TEXT NOT NULL REFERENCES app_access_token(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, connection_id)
);

CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    connection_id INTEGER,
    target TEXT,
    detail TEXT,
    remote_address TEXT,
    forwarded_for TEXT,
    user_agent TEXT,
    request_id TEXT,
    prev_hash TEXT,
    event_hash TEXT,
    created_at_ms INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_chain_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    anchor_hash TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

const INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_sql_history_conn_created ON sql_history(connection_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_sql_history_status ON sql_history(status);
CREATE INDEX IF NOT EXISTS idx_sql_history_actor ON sql_history(actor);
CREATE INDEX IF NOT EXISTS idx_sql_snippet_owner ON sql_snippet(owner_user_id, visibility);
CREATE INDEX IF NOT EXISTS idx_sql_file_exec_conn ON sql_file_execution(connection_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_backup_history_task ON backup_history(task_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_restore_job_target ON restore_job(target_connection_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_scheduled_query_run_task ON scheduled_query_run(task_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_schema_snapshot_conn_schema ON schema_snapshot(connection_id, schema_name, captured_at DESC);
CREATE INDEX IF NOT EXISTS idx_migration_item_job ON migration_item(job_id, execution_order ASC);
CREATE INDEX IF NOT EXISTS idx_app_access_token_user ON app_access_token(user_id);
CREATE INDEX IF NOT EXISTS idx_audit_log_created ON audit_log(created_at_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_audit_log_action ON audit_log(action);
CREATE INDEX IF NOT EXISTS idx_audit_log_conn ON audit_log(connection_id);
CREATE INDEX IF NOT EXISTS idx_audit_log_actor ON audit_log(actor);
"#;

const CONNECTION_DRIVER_MODE_SQL: &str = r#"
ALTER TABLE db_connection ADD COLUMN driver_mode TEXT NOT NULL DEFAULT 'auto';
"#;

const RBAC_AND_TOKEN_INDEXES_SQL: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS idx_app_user_username_nocase ON app_user(LOWER(username));
CREATE UNIQUE INDEX IF NOT EXISTS idx_app_access_token_secret_hash ON app_access_token(secret_hash);
CREATE INDEX IF NOT EXISTS idx_mcp_agent_key_hash ON mcp_agent(key_hash);
"#;

const BACKUP_RETENTION_AND_SCHEDULE_ANCHOR_SQL: &str = r#"
ALTER TABLE backup_task ADD COLUMN retention_days INTEGER;
ALTER TABLE scheduled_query ADD COLUMN confirmed_connection_name TEXT;
ALTER TABLE scheduled_query ADD COLUMN confirmed_config_fingerprint TEXT;
"#;
