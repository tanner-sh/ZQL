use crate::{crypto::CryptoService, home::AppHome, migrations};
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

pub(crate) type PatLastUsedCache = HashMap<String, (Instant, Option<String>)>;

const READER_POOL_SIZE: usize = 3;
const PREPARED_STMT_CACHE_CAPACITY: usize = 64;

/// Lazy on-demand WAL read-only connection pool (up to `READER_POOL_SIZE` connections).
/// Readers are opened only when first needed and scaled up only under real read contention,
/// minimizing startup cost and file-descriptor footprint while keeping concurrent reads
/// non-blocking against both the writer and other long-running read queries.
struct ReadPool {
    db_path: PathBuf,
    slots: Vec<OnceLock<Mutex<Connection>>>,
    next: AtomicUsize,
}

impl ReadPool {
    fn new(path: PathBuf, size: usize) -> Self {
        let mut slots = Vec::with_capacity(size);
        for _ in 0..size {
            slots.push(OnceLock::new());
        }
        Self {
            db_path: path,
            slots,
            next: AtomicUsize::new(0),
        }
    }

    fn open_reader(&self) -> ZqlResult<Connection> {
        let mut rconn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!(
                    "Failed to open read-only SQLite DB {}: {e}",
                    self.db_path.display()
                ),
            )
        })?;
        configure_connection(&mut rconn, false, true)?;
        Ok(rconn)
    }

    fn lock_any(&self) -> ZqlResult<MutexGuard<'_, Connection>> {
        let len = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % len;

        // 1. Prefer an already-open idle reader without blocking or opening extra FDs.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Some(mutex) = self.slots[idx].get() {
                match mutex.try_lock() {
                    Ok(guard) => return Ok(guard),
                    Err(std::sync::TryLockError::WouldBlock) => continue,
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(ZqlError::new(
                            500,
                            ErrorCode::InternalError,
                            "SQLite read-pool mutex poisoned",
                        ));
                    }
                }
            }
        }

        // 2. All open readers are busy (or none opened yet): lazily open the next slot on demand.
        for slot in &self.slots {
            if slot.get().is_none() {
                let conn = self.open_reader()?;
                let _ = slot.set(Mutex::new(conn));
                if let Some(mutex) = slot.get() {
                    return mutex.lock().map_err(|_| {
                        ZqlError::new(
                            500,
                            ErrorCode::InternalError,
                            "SQLite read-pool mutex poisoned",
                        )
                    });
                }
            }
        }

        // 3. All `READER_POOL_SIZE` readers are open and busy: wait on round-robin slot.
        self.slots[start]
            .get()
            .expect("all reader slots initialized")
            .lock()
            .map_err(|_| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    "SQLite read-pool mutex poisoned",
                )
            })
    }
}

/// Thread-safe SQLite metadata store + crypto service + desktop paths facade.
/// File-backed databases use WAL mode with 1 exclusive writer connection (preserving atomic
/// 11-field SHA-256 audit hash chaining) plus a dedicated read-only connection pool so concurrent
/// reads never contend with writers or with each other.
#[derive(Clone)]
pub struct Store {
    writer: Arc<Mutex<Connection>>,
    readers: Option<Arc<ReadPool>>,
    crypto: Arc<CryptoService>,
    home: AppHome,
    schedule_revision: Arc<AtomicU64>,
    connections_version: Arc<AtomicU64>,
    mcp_config_version: Arc<AtomicU64>,
    pat_last_used_cache: Arc<Mutex<PatLastUsedCache>>,
    pub(crate) alerts: Arc<std::sync::OnceLock<crate::audit::AlertSettings>>,
}

impl Store {
    /// Open or initialize the SQLite WAL database under `home` using Keychain/file master key.
    pub fn open(home: AppHome) -> ZqlResult<Self> {
        let crypto = Arc::new(CryptoService::load_or_init(&home, true)?);
        Self::open_with_crypto(home, crypto)
    }

    /// Open or initialize the SQLite WAL database with an explicit `CryptoService`.
    pub fn open_with_crypto(home: AppHome, crypto: Arc<CryptoService>) -> ZqlResult<Self> {
        home.ensure_dirs()?;
        let db_path = home.db_path();
        precreate_private_file(&db_path)?;
        let mut conn = Connection::open(&db_path).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to open SQLite DB {}: {e}", db_path.display()),
            )
        })?;
        configure_connection(&mut conn, true, false)?;
        migrations::run_migrations(&mut conn)?;
        verify_stored_secrets(&conn, &crypto)?;
        restrict_sqlite_files(&db_path)?;
        let readers = ReadPool::new(db_path, READER_POOL_SIZE);

        Ok(Self {
            writer: Arc::new(Mutex::new(conn)),
            readers: Some(Arc::new(readers)),
            alerts: Arc::default(),
            schedule_revision: Arc::new(AtomicU64::new(1)),
            connections_version: Arc::new(AtomicU64::new(1)),
            mcp_config_version: Arc::new(AtomicU64::new(1)),
            pat_last_used_cache: Arc::new(Mutex::new(HashMap::new())),
            crypto,
            home,
        })
    }

    /// Open an isolated in-memory SQLite store (fast, deterministic for unit/integration tests).
    pub fn open_in_memory(master_key: &str) -> ZqlResult<Self> {
        let mut conn = Connection::open_in_memory().map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to open in-memory SQLite DB: {e}"),
            )
        })?;
        configure_connection(&mut conn, false, false)?;
        migrations::run_migrations(&mut conn)?;
        let crypto = Arc::new(CryptoService::new(master_key));
        let temp_home = AppHome::new(
            std::env::temp_dir().join(format!("zql-mem-{}", uuid::Uuid::new_v4())),
        );
        Ok(Self {
            writer: Arc::new(Mutex::new(conn)),
            readers: None,
            alerts: Arc::default(),
            schedule_revision: Arc::new(AtomicU64::new(1)),
            connections_version: Arc::new(AtomicU64::new(1)),
            mcp_config_version: Arc::new(AtomicU64::new(1)),
            pat_last_used_cache: Arc::new(Mutex::new(HashMap::new())),
            crypto,
            home: temp_home,
        })
    }

    pub fn crypto(&self) -> &Arc<CryptoService> {
        &self.crypto
    }

    pub fn home(&self) -> &AppHome {
        &self.home
    }

    /// Acquire the exclusive SQLite writer connection lock (used for writes and atomic transactions).
    pub fn lock_conn(&self) -> ZqlResult<MutexGuard<'_, Connection>> {
        self.writer.lock().map_err(|_| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                "SQLite store mutex poisoned",
            )
        })
    }

    /// Acquire a read-only SQLite connection from the WAL reader pool (falls back to the writer
    /// connection for `:memory:` stores).
    pub fn lock_read_conn(&self) -> ZqlResult<MutexGuard<'_, Connection>> {
        if let Some(pool) = self.readers.as_ref() {
            pool.lock_any()
        } else {
            self.lock_conn()
        }
    }

    /// Execute a closure with exclusive access to the underlying `rusqlite::Connection`.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> ZqlResult<T>) -> ZqlResult<T> {
        let mut guard = self.lock_conn()?;
        let out = f(&mut guard);
        self.bump_schedule_revision();
        self.bump_connections_version();
        self.bump_mcp_config_version();
        out
    }

    /// Monotonic counter incremented whenever scheduled tasks (`backup_task`, `scheduled_query`,
    /// `schema_snapshot_target`) may have been modified.
    pub fn schedule_revision(&self) -> u64 {
        self.schedule_revision.load(Ordering::Acquire)
    }

    pub fn bump_schedule_revision(&self) {
        self.schedule_revision.fetch_add(1, Ordering::AcqRel);
    }

    /// Monotonic counter incremented whenever `db_connection` rows may have been created,
    /// updated, deleted, or overwritten via archive import.
    pub fn connections_version(&self) -> u64 {
        self.connections_version.load(Ordering::Acquire)
    }

    pub fn bump_connections_version(&self) {
        self.connections_version.fetch_add(1, Ordering::AcqRel);
    }

    /// Monotonic counter incremented whenever `mcp_settings` or `mcp_allowed_origin` changes.
    pub fn mcp_config_version(&self) -> u64 {
        self.mcp_config_version.load(Ordering::Acquire)
    }

    pub fn bump_mcp_config_version(&self) {
        self.mcp_config_version.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn pat_last_used_cache(&self) -> &Mutex<PatLastUsedCache> {
        &self.pat_last_used_cache
    }

    /// Fast index-backed existence check across all 3 scheduled task tables so idle desktop Cron
    /// sweeps avoid full table scans and struct deserialization when zero tasks are enabled.
    pub fn has_any_enabled_schedules(&self) -> ZqlResult<bool> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT CASE
                    WHEN EXISTS(SELECT 1 FROM backup_task WHERE enabled = 1 AND cron IS NOT NULL AND TRIM(cron) != '') THEN 1
                    WHEN EXISTS(SELECT 1 FROM scheduled_query WHERE enabled = 1) THEN 1
                    WHEN EXISTS(SELECT 1 FROM schema_snapshot_target WHERE enabled = 1) THEN 1
                    ELSE 0
                 END",
            )
            .map_err(sqlite_err)?;
        let active: i64 = stmt.query_row([], |r| r.get(0)).map_err(sqlite_err)?;
        Ok(active != 0)
    }

    /// Run a non-blocking passive WAL checkpoint during periodic maintenance to prevent
    /// `<ZQL_HOME>/data/zql.db-wal` from growing indefinitely on disk.
    pub fn checkpoint_wal_passive(&self) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        Ok(())
    }

    /// Verify all encrypted secrets in `db_connection` and `storage_profile` decrypt cleanly.
    pub fn verify_secrets(&self) -> ZqlResult<()> {
        let guard = self.lock_read_conn()?;
        verify_stored_secrets(&guard, &self.crypto)
    }

    /// List all user table names present in SQLite (excluding internal `sqlite_*` tables).
    pub fn list_table_names(&self) -> ZqlResult<Vec<String>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(sqlite_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(sqlite_err)?);
        }
        Ok(out)
    }
}

fn configure_connection(conn: &mut Connection, wal: bool, read_only: bool) -> ZqlResult<()> {
    conn.set_prepared_statement_cache_capacity(PREPARED_STMT_CACHE_CAPACITY);
    let mut pragmas = String::from(
        "PRAGMA busy_timeout = 5000; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16000;",
    );
    if read_only {
        pragmas.push_str(" PRAGMA query_only = ON; PRAGMA mmap_size = 67108864;");
    } else {
        pragmas.push_str(" PRAGMA foreign_keys = ON;");
        if wal {
            pragmas.push_str(
                " PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA mmap_size = 67108864;",
            );
        }
    }
    conn.execute_batch(&pragmas).map_err(sqlite_err)
}

/// Startup invariant: verify every existing encrypted secret can be decrypted with the active master key.
fn verify_stored_secrets(conn: &Connection, crypto: &CryptoService) -> ZqlResult<()> {
    verify_stored_secrets_count(conn, crypto).map(|_| ())
}

fn table_exists(conn: &Connection, table_name: &str) -> ZqlResult<bool> {
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table_name],
            |row| row.get(0),
        )
        .map_err(sqlite_err)?;
    Ok(exists > 0)
}

/// Verify every existing encrypted secret in `db_connection` and `storage_profile`,
/// returning the total number of decrypted secret fields.
pub(crate) fn verify_stored_secrets_count(
    conn: &Connection,
    crypto: &CryptoService,
) -> ZqlResult<usize> {
    let mut verified_count = 0usize;

    if table_exists(conn, "db_connection")? {
        let mut stmt = conn
            .prepare(
                "SELECT id, encrypted_password, ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase
                 FROM db_connection",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(sqlite_err)?;

        for row in rows {
            let (id, pw, ssh_pw, ssh_key, ssh_pass) = row.map_err(sqlite_err)?;
            for (field, val) in [
                ("password", pw),
                ("ssh_password", ssh_pw),
                ("ssh_private_key", ssh_key),
                ("ssh_passphrase", ssh_pass),
            ] {
                if let Some(ct) = val.as_deref()
                    && !ct.is_empty()
                {
                    crypto.decrypt(ct).map_err(|_| {
                        ZqlError::new(
                            500,
                            ErrorCode::InternalError,
                            format!(
                                "Startup secret check failed: cannot decrypt db_connection#{id}.{field} with current master key"
                            ),
                        )
                    })?;
                    verified_count += 1;
                }
            }
        }
    }

    if table_exists(conn, "storage_profile")? {
        let mut sp_stmt = conn
            .prepare(
                "SELECT id, encrypted_password, encrypted_private_key, encrypted_private_key_passphrase
                 FROM storage_profile",
            )
            .map_err(sqlite_err)?;
        let sp_rows = sp_stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(sqlite_err)?;

        for row in sp_rows {
            let (id, pw, pk, pp) = row.map_err(sqlite_err)?;
            for (field, val) in [
                ("password", pw),
                ("private_key", pk),
                ("private_key_passphrase", pp),
            ] {
                if let Some(ct) = val.as_deref()
                    && !ct.is_empty()
                {
                    crypto.decrypt(ct).map_err(|_| {
                        ZqlError::new(
                            500,
                            ErrorCode::InternalError,
                            format!(
                                "Startup secret check failed: cannot decrypt storage_profile#{id}.{field} with current master key"
                            ),
                        )
                    })?;
                    verified_count += 1;
                }
            }
        }
    }

    Ok(verified_count)
}

pub(crate) fn sqlite_err(err: rusqlite::Error) -> ZqlError {
    ZqlError::new(500, ErrorCode::InternalError, format!("SQLite error: {err}"))
}

pub(crate) fn clamp_sqlite_limit(limit: usize, max_limit: usize) -> i64 {
    limit.min(max_limit).min(i64::MAX as usize) as i64
}

pub(crate) fn clamp_sqlite_offset(offset: usize) -> i64 {
    offset.min(i64::MAX as usize) as i64
}

fn precreate_private_file(path: &std::path::Path) -> ZqlResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Failed to create private SQLite DB {}: {e}", path.display()),
                ));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn restrict_sqlite_files(db_path: &std::path::Path) -> ZqlResult<()> {
    crate::home::restrict_file_permissions(db_path)?;
    // Tighten WAL/SHM sidecar files if SQLite created them under process umask.
    let base = db_path.as_os_str();
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = base.to_os_string();
        sidecar.push(suffix);
        let sidecar_path = std::path::PathBuf::from(sidecar);
        if sidecar_path.is_file() {
            let _ = crate::home::restrict_file_permissions(&sidecar_path);
        }
    }
    Ok(())
}

pub(crate) fn bool_to_int(v: bool) -> i64 {
    if v { 1 } else { 0 }
}

pub(crate) fn int_to_bool(v: i64) -> bool {
    v != 0
}
