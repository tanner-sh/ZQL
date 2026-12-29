use crate::drivers::{
    ConnectParams, DbSession, open_session, parse_endpoint, rewrite_url_for_tunnel,
    sanitize_jdbc_url_for_display,
};
use crate::i18n::drivers::{
    DriverMsg, format_max_active_pools_reached, format_pool_exhausted,
    format_ssh_tunnel_parse_url_failed,
};
use crate::ssh::{SshTunnelGuard, SshTunnelManager};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, Semaphore};
use tokio_util::sync::CancellationToken;
use zql_core::{ConnectionProfile, DbType, ErrorCode, SshTunnelConfig, ZqlError, ZqlResult};
use zql_store::{ConnectionSecrets, Store};

pub const DEFAULT_MAX_POOLS: usize = 50;
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_IDLE_SESSION_TTL: Duration = Duration::from_secs(300);
pub const DEFAULT_IDLE_POOL_TTL: Duration = Duration::from_secs(600);
const POOL_REAPER_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

static POOL_MONOTONIC_ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

fn pool_monotonic_ms() -> u64 {
    POOL_MONOTONIC_ORIGIN.elapsed().as_millis() as u64
}

struct IdleSession {
    session: Arc<dyn DbSession>,
    returned_at: Instant,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPoolStats {
    pub connection_id: i64,
    pub connection_name: String,
    pub db_type: DbType,
    pub active: usize,
    pub idle: usize,
    pub total: usize,
    pub waiting: usize,
    pub max_pool_size: usize,
    pub ssh_active: bool,
    pub last_used_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPoolOverview {
    pub max_pools: usize,
    pub active_pools: usize,
    pub maximum_pool_size: usize,
    pub pools: Vec<ConnectionPoolStats>,
}

struct PoolEntry {
    profile: ConnectionProfile,
    config_version: AtomicU64,
    connection_id: i64,
    connection_name: String,
    db_type: DbType,
    connect_params: ConnectParams,
    ssh_tunnel: Option<Arc<SshTunnelGuard>>,
    max_size: Arc<AtomicUsize>,
    pending_shrink: Arc<AtomicUsize>,
    semaphore: Arc<Semaphore>,
    idle: Arc<Mutex<VecDeque<IdleSession>>>,
    active_count: Arc<AtomicUsize>,
    waiting_count: Arc<AtomicUsize>,
    last_used_epoch_ms: Arc<AtomicU64>,
    last_used_mono_ms: Arc<AtomicU64>,
}

impl PoolEntry {
    fn is_ssh_alive(&self) -> bool {
        self.ssh_tunnel.as_ref().is_some_and(|t| t.is_alive())
    }

    fn has_dead_ssh_tunnel(&self) -> bool {
        self.ssh_tunnel.as_ref().is_some_and(|t| !t.is_alive())
    }

    async fn resize(&self, new_max: usize) {
        let clamped = new_max.clamp(1, 100);
        let prev = self.max_size.swap(clamped, Ordering::AcqRel);
        if clamped > prev {
            let delta = clamped - prev;
            // Cancel any pending shrinks before adding new permits to the semaphore.
            // Keep the CAS closure pure (no captured mutation) so CAS retries never lose permits.
            let prev_pending = self
                .pending_shrink
                .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                    if cur == 0 {
                        None
                    } else {
                        Some(cur.saturating_sub(delta))
                    }
                })
                .unwrap_or(0);
            let cancelled = prev_pending.min(delta);
            let to_add = delta - cancelled;
            if to_add > 0 {
                self.semaphore.add_permits(to_add);
            }
        } else if clamped < prev {
            let mut need_shrink = prev - clamped;
            while need_shrink > 0 {
                match self.semaphore.clone().try_acquire_owned() {
                    Ok(permit) => {
                        permit.forget();
                        need_shrink -= 1;
                    }
                    Err(_) => break,
                }
            }
            if need_shrink > 0 {
                self.pending_shrink.fetch_add(need_shrink, Ordering::AcqRel);
            }
            // Trim excess idle connections down to the new upper bound
            let mut idle_guard = self.idle.lock().await;
            while idle_guard.len() > clamped {
                idle_guard.pop_front();
            }
        }
    }
}

/// Borrowed session that automatically returns to the pool's idle queue when dropped.
/// Retains a shared `Arc<SshTunnelGuard>` so pool eviction never interrupts an in-flight query's SSH tunnel.
pub struct PooledSession {
    session: Option<Arc<dyn DbSession>>,
    _ssh_tunnel: Option<Arc<SshTunnelGuard>>,
    idle: Arc<Mutex<VecDeque<IdleSession>>>,
    active_count: Arc<AtomicUsize>,
    last_used_epoch_ms: Arc<AtomicU64>,
    last_used_mono_ms: Arc<AtomicU64>,
    pending_shrink: Arc<AtomicUsize>,
    permit: Option<OwnedSemaphorePermit>,
    discard: bool,
    namespace_dirty: bool,
}

impl PooledSession {
    pub fn session(&self) -> &Arc<dyn DbSession> {
        self.session.as_ref().expect("session present until drop")
    }

    /// 切换前标记会话，取消、提前返回、恢复失败时一律不再复用。
    /// 若未指定目标或会话已处于目标命名空间，跳过冗余的 `USE` 与恢复往返。
    pub(crate) async fn select_namespace(
        &mut self,
        target: Option<&str>,
    ) -> ZqlResult<Option<String>> {
        let Some(ns) = target.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let original = self.session().current_namespace().await?;
        if original
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(ns))
        {
            return Ok(None);
        }
        self.namespace_dirty = true;
        self.session().activate_namespace(ns).await?;
        Ok(original)
    }

    /// Cancellable variant of [`Self::select_namespace`]; marks the session broken when cancelled
    /// mid-switch so a half-switched/desynced connection is never returned to the idle pool.
    pub(crate) async fn select_namespace_cancellable(
        &mut self,
        target: Option<&str>,
        cancel: &CancellationToken,
    ) -> ZqlResult<Option<String>> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        let cancelled = tokio::select! {
            biased;
            _ = cancel.cancelled() => true,
            res = self.select_namespace(target) => return res,
        };
        if cancelled {
            self.mark_broken();
        }
        Err(ZqlError::new(
            409,
            ErrorCode::SqlCancelled,
            DriverMsg::SqlCancelled.text(),
        ))
    }

    pub(crate) async fn restore_namespace(&mut self, original: Option<&str>) {
        if self.is_broken() {
            return;
        }
        if let Some(ns) = original {
            self.namespace_dirty = true;
            if self.session().activate_namespace(ns).await.is_ok() {
                self.namespace_dirty = false;
            }
        }
    }

    /// Mark session broken so it is dropped instead of returned to the idle pool.
    pub fn mark_broken(&mut self) {
        self.discard = true;
    }

    pub fn is_broken(&self) -> bool {
        self.discard
            || self.session.as_ref().is_some_and(|s| s.is_broken())
            || self._ssh_tunnel.as_ref().is_some_and(|t| !t.is_alive())
    }
}

impl Drop for PooledSession {
    fn drop(&mut self) {
        self.active_count.fetch_sub(1, Ordering::Relaxed);
        self.last_used_epoch_ms
            .store(Utc::now().timestamp_millis() as u64, Ordering::Relaxed);
        self.last_used_mono_ms
            .store(pool_monotonic_ms(), Ordering::Release);
        let permit = self.permit.take();

        // If the pool was shrunk in-place while this session was active, consume one pending
        // shrink slot by forgetting the permit and dropping this session cleanly.
        let consumed_shrink = self
            .pending_shrink
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                cur.checked_sub(1)
            })
            .is_ok();
        if consumed_shrink {
            drop(self.session.take());
            if let Some(p) = permit {
                p.forget();
            }
            return;
        }

        let tunnel_dead = self._ssh_tunnel.as_ref().is_some_and(|t| !t.is_alive());
        if !self.discard
            && !self.namespace_dirty
            && !tunnel_dead
            && let Some(sess) = self.session.take()
            && !sess.is_broken()
        {
            let wrapped = IdleSession {
                session: sess,
                returned_at: Instant::now(),
            };
            if let Ok(mut guard) = self.idle.try_lock() {
                guard.push_back(wrapped);
                drop(guard);
                drop(permit);
            } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let idle = self.idle.clone();
                handle.spawn(async move {
                    // Hold semaphore permit until session is back in idle queue so we never over-allocate
                    idle.lock().await.push_back(wrapped);
                    drop(permit);
                });
            } else {
                // Outside Tokio runtime: safely drop session and permit without panicking
                drop(wrapped);
                drop(permit);
            }
        } else {
            drop(self.session.take());
            drop(permit);
        }
    }
}

/// Connection pool cache & lifecycle registry (enforces `max_pools` = 50, configurable `maximum_pool_size`,
/// SSH tunnel binding, init_sql, and eviction on connection config mutation).
pub struct PoolRegistry {
    store: Arc<Store>,
    max_pools: usize,
    pools: Arc<RwLock<HashMap<i64, Arc<PoolEntry>>>>,
    reaper_active: Arc<AtomicBool>,
}

impl PoolRegistry {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            max_pools: DEFAULT_MAX_POOLS,
            pools: Arc::new(RwLock::new(HashMap::new())),
            reaper_active: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ensure_idle_reaper_spawned(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .reaper_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let pools_weak = Arc::downgrade(&self.pools);
        let flag = self.reaper_active.clone();
        handle.spawn(async move {
            loop {
                tokio::time::sleep(POOL_REAPER_SWEEP_INTERVAL).await;
                let Some(pools_arc) = pools_weak.upgrade() else {
                    flag.store(false, Ordering::Release);
                    break;
                };
                let _ =
                    reap_idle_entries(&pools_arc, DEFAULT_IDLE_SESSION_TTL, DEFAULT_IDLE_POOL_TTL)
                        .await;
                let empty = pools_arc.read().await.is_empty();
                drop(pools_arc);
                if empty {
                    flag.store(false, Ordering::Release);
                    if let Some(p2) = pools_weak.upgrade()
                        && !p2.read().await.is_empty()
                        && flag
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        continue;
                    }
                    break;
                }
            }
        });
    }

    pub fn max_pool_size(&self) -> usize {
        self.store
            .get_remote_pool_settings()
            .map(|s| s.maximum_pool_size.clamp(1, 100) as usize)
            .unwrap_or(10)
    }

    /// Borrow a pooled database session for `connection_id`.
    pub async fn borrow(&self, connection_id: i64) -> ZqlResult<PooledSession> {
        let entry = self.get_or_create_entry(connection_id).await?;
        self.borrow_from_entry(entry).await
    }

    /// Borrow a pooled database session while honoring `cancel` across pool-slot waits,
    /// SSH tunnel handshakes, and new session opening.
    pub async fn borrow_cancellable(
        &self,
        connection_id: i64,
        cancel: &CancellationToken,
    ) -> ZqlResult<PooledSession> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            )),
            res = self.borrow(connection_id) => res,
        }
    }

    /// Borrow a pooled database session while verifying `connection_id` still matches `expected`.
    pub async fn borrow_for(&self, expected: &ConnectionProfile) -> ZqlResult<PooledSession> {
        self.ensure_current(expected)?;
        let entry = self.get_or_create_entry(expected.id).await?;
        self.ensure_current(expected)?;
        let session = self.borrow_from_entry(entry).await?;
        self.ensure_current(expected)?;
        Ok(session)
    }

    async fn borrow_from_entry(&self, entry: Arc<PoolEntry>) -> ZqlResult<PooledSession> {
        let waiting_guard = WaitingGuard::new(entry.waiting_count.clone());
        let permit_res = tokio::time::timeout(
            std::time::Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            entry.semaphore.clone().acquire_owned(),
        )
        .await;
        drop(waiting_guard);

        let permit = match permit_res {
            Ok(Ok(p)) => p,
            _ => {
                return Err(ZqlError::new(
                    503,
                    ErrorCode::RemotePoolExhausted,
                    format_pool_exhausted(
                        &entry.connection_name,
                        entry.max_size.load(Ordering::Acquire),
                    ),
                ));
            }
        };

        self.ensure_entry_current(&entry)?;
        let existing = {
            let mut guard = entry.idle.lock().await;
            let mut healthy = None;
            // LIFO (`pop_back`): reuse warmest session so cold burst sessions age out at front
            while let Some(candidate) = guard.pop_back() {
                if !candidate.session.is_broken()
                    && candidate.returned_at.elapsed() < DEFAULT_IDLE_SESSION_TTL
                {
                    healthy = Some(candidate.session);
                    break;
                }
            }
            healthy
        };
        let session = match existing {
            Some(s) => s,
            None => open_session(&entry.connect_params).await?,
        };

        self.ensure_entry_current(&entry)?;
        entry.active_count.fetch_add(1, Ordering::Relaxed);
        entry
            .last_used_epoch_ms
            .store(Utc::now().timestamp_millis() as u64, Ordering::Relaxed);
        entry
            .last_used_mono_ms
            .store(pool_monotonic_ms(), Ordering::Release);

        Ok(PooledSession {
            session: Some(session),
            _ssh_tunnel: entry.ssh_tunnel.clone(),
            idle: entry.idle.clone(),
            active_count: entry.active_count.clone(),
            last_used_epoch_ms: entry.last_used_epoch_ms.clone(),
            last_used_mono_ms: entry.last_used_mono_ms.clone(),
            pending_shrink: entry.pending_shrink.clone(),
            permit: Some(permit),
            discard: false,
            namespace_dirty: false,
        })
    }

    /// Open a dedicated unpooled session while verifying the connection still matches `expected`.
    pub async fn open_dedicated_for(
        &self,
        expected: &ConnectionProfile,
    ) -> ZqlResult<(Arc<dyn DbSession>, Option<Arc<SshTunnelGuard>>)> {
        self.ensure_current(expected)?;
        let res = self.open_dedicated(expected.id).await?;
        self.ensure_current(expected)?;
        Ok(res)
    }

    /// Open a dedicated unpooled session while honoring `cancel` across SSH tunnel handshakes
    /// and new session opening.
    pub async fn open_dedicated_cancellable(
        &self,
        connection_id: i64,
        cancel: &CancellationToken,
    ) -> ZqlResult<(Arc<dyn DbSession>, Option<Arc<SshTunnelGuard>>)> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            )),
            res = self.open_dedicated(connection_id) => res,
        }
    }

    /// Open a dedicated unpooled session (used by manual transactions, scripts, imports, and restores
    /// so TX state never leaks into the pool). Reuses the pool entry's live SSH tunnel whenever
    /// healthy to avoid redundant 200-1000ms SSH handshakes.
    pub async fn open_dedicated(
        &self,
        connection_id: i64,
    ) -> ZqlResult<(Arc<dyn DbSession>, Option<Arc<SshTunnelGuard>>)> {
        match self.get_or_create_entry(connection_id).await {
            Ok(entry) => {
                self.ensure_entry_current(&entry)?;
                match open_session(&entry.connect_params).await {
                    Ok(sess) => {
                        self.ensure_entry_current(&entry)?;
                        Ok((sess, entry.ssh_tunnel.clone()))
                    }
                    Err(err) if entry.has_dead_ssh_tunnel() => {
                        // Tunnel dropped mid-open: evict stale entry and rebuild once.
                        let mut guard = self.pools.write().await;
                        if let Some(cur) = guard.get(&connection_id)
                            && Arc::ptr_eq(cur, &entry)
                        {
                            guard.remove(&connection_id);
                        }
                        drop(guard);
                        let refreshed = self.get_or_create_entry(connection_id).await?;
                        self.ensure_entry_current(&refreshed)?;
                        let sess = open_session(&refreshed.connect_params)
                            .await
                            .map_err(|_| err)?;
                        self.ensure_entry_current(&refreshed)?;
                        Ok((sess, refreshed.ssh_tunnel.clone()))
                    }
                    Err(err) => Err(err),
                }
            }
            Err(err) if err.code == ErrorCode::RemotePoolExhausted => {
                // All max_pools slots are actively occupied by other connections: fall back to a
                // standalone tunnel/connection so dedicated operations are not blocked by max_pools.
                let ver = self.store.connections_version();
                let profile = self.store.get_connection(connection_id)?;
                let secrets = self.store.get_connection_secrets(connection_id)?;
                self.ensure_current_since(&profile, ver)?;
                let (params, tunnel) =
                    build_connect_params(&profile, &secrets, Some(self.store.home().drivers_dir()))
                        .await?;
                self.ensure_current_since(&profile, ver)?;
                let sess = open_session(&params).await?;
                self.ensure_current_since(&profile, ver)?;
                Ok((sess, tunnel.map(Arc::new)))
            }
            Err(err) => Err(err),
        }
    }

    pub fn ensure_current(&self, expected: &ConnectionProfile) -> ZqlResult<()> {
        if &self.store.get_connection(expected.id)? != expected {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionOperationFailed,
                DriverMsg::PoolConfigChangedReconnect.text(),
            ));
        }
        Ok(())
    }

    /// O(1) fast-path version check against `Store::connections_version()`; falls back to
    /// `ensure_current` only when any connection row was mutated since `captured_version`.
    pub fn ensure_current_since(
        &self,
        expected: &ConnectionProfile,
        captured_version: u64,
    ) -> ZqlResult<()> {
        if self.store.connections_version() == captured_version {
            return Ok(());
        }
        self.ensure_current(expected)
    }

    fn ensure_entry_current(&self, entry: &PoolEntry) -> ZqlResult<()> {
        let current_ver = self.store.connections_version();
        if entry.config_version.load(Ordering::Acquire) == current_ver {
            return Ok(());
        }
        self.ensure_current(&entry.profile)?;
        entry.config_version.store(current_ver, Ordering::Release);
        Ok(())
    }

    async fn get_or_create_entry(&self, connection_id: i64) -> ZqlResult<Arc<PoolEntry>> {
        let current_ver = self.store.connections_version();
        let cached = self.pools.read().await.get(&connection_id).cloned();
        let (profile, profile_ver) = if let Some(existing) = cached {
            if existing.config_version.load(Ordering::Acquire) == current_ver
                && !existing.has_dead_ssh_tunnel()
            {
                return Ok(existing);
            }
            let ver = self.store.connections_version();
            let profile = self.store.get_connection(connection_id)?;
            if existing.profile == profile && !existing.has_dead_ssh_tunnel() {
                existing.config_version.store(ver, Ordering::Release);
                return Ok(existing);
            }
            // Config changed or SSH tunnel dropped: evict stale entry and transparently rebuild
            let mut guard = self.pools.write().await;
            if let Some(cur) = guard.get(&connection_id)
                && Arc::ptr_eq(cur, &existing)
            {
                guard.remove(&connection_id);
            }
            (profile, ver)
        } else {
            let ver = self.store.connections_version();
            let profile = self.store.get_connection(connection_id)?;
            (profile, ver)
        };

        // Build outside write lock so SSH/network handshakes never stall other connections
        let secrets = self.store.get_connection_secrets(connection_id)?;
        let (connect_params, tunnel) =
            build_connect_params(&profile, &secrets, Some(self.store.home().drivers_dir())).await?;
        let max_size = self.max_pool_size();

        let new_entry = Arc::new(PoolEntry {
            profile: profile.clone(),
            config_version: AtomicU64::new(profile_ver),
            connection_id: profile.id,
            connection_name: profile.name.clone(),
            db_type: profile.db_type,
            connect_params,
            ssh_tunnel: tunnel.map(Arc::new),
            max_size: Arc::new(AtomicUsize::new(max_size)),
            pending_shrink: Arc::new(AtomicUsize::new(0)),
            semaphore: Arc::new(Semaphore::new(max_size)),
            idle: Arc::new(Mutex::new(VecDeque::new())),
            active_count: Arc::new(AtomicUsize::new(0)),
            waiting_count: Arc::new(AtomicUsize::new(0)),
            last_used_epoch_ms: Arc::new(AtomicU64::new(Utc::now().timestamp_millis() as u64)),
            last_used_mono_ms: Arc::new(AtomicU64::new(pool_monotonic_ms())),
        });

        let mut guard = self.pools.write().await;
        self.ensure_current_since(&profile, profile_ver)?;
        if let Some(existing) = guard.get(&connection_id).cloned()
            && existing.profile == profile
            && !existing.has_dead_ssh_tunnel()
        {
            return Ok(existing);
        }
        if guard.len() >= self.max_pools && !guard.contains_key(&connection_id) {
            // Evict least-recently-used idle pool
            let lru_id = guard
                .values()
                .filter(|p| p.active_count.load(Ordering::Relaxed) == 0)
                .min_by_key(|p| p.last_used_epoch_ms.load(Ordering::Relaxed))
                .map(|p| p.connection_id);
            if let Some(evict_id) = lru_id {
                guard.remove(&evict_id);
            } else {
                return Err(ZqlError::new(
                    503,
                    ErrorCode::RemotePoolExhausted,
                    format_max_active_pools_reached(self.max_pools),
                ));
            }
        }
        guard.insert(connection_id, new_entry.clone());
        drop(guard);
        self.ensure_idle_reaper_spawned();
        Ok(new_entry)
    }

    /// Reap expired idle DB sessions (releasing TCP sockets / SQLite worker threads) and evict
    /// completely idle `PoolEntry`s (closing idle SSH tunnels). Returns `(sessions_reaped, pools_reaped)`.
    pub async fn reap_idle(&self, session_ttl: Duration, pool_ttl: Duration) -> (usize, usize) {
        reap_idle_entries(&self.pools, session_ttl, pool_ttl).await
    }

    pub async fn evict(&self, connection_id: i64) -> bool {
        self.pools.write().await.remove(&connection_id).is_some()
    }

    pub async fn evict_all(&self) {
        self.pools.write().await.clear();
    }

    /// Smoothly adjust the maximum connection limit of all active pools in place without
    /// disrupting in-flight queries or active SSH tunnels.
    pub async fn resize_all(&self, new_max_size: usize) {
        let clamped = new_max_size.clamp(1, 100);
        let entries: Vec<Arc<PoolEntry>> = self.pools.read().await.values().cloned().collect();
        for entry in entries {
            entry.resize(clamped).await;
        }
    }

    pub async fn overview(&self) -> ConnectionPoolOverview {
        let entries: Vec<Arc<PoolEntry>> = self.pools.read().await.values().cloned().collect();
        let mut pools = Vec::with_capacity(entries.len());
        for entry in entries {
            let active = entry.active_count.load(Ordering::Relaxed);
            let idle = entry.idle.lock().await.len();
            let waiting = entry.waiting_count.load(Ordering::Relaxed);
            let ts_ms = entry.last_used_epoch_ms.load(Ordering::Relaxed) as i64;
            let last_used_at = chrono::DateTime::from_timestamp_millis(ts_ms)
                .map(|d| d.to_rfc3339())
                .unwrap_or_default();
            pools.push(ConnectionPoolStats {
                connection_id: entry.connection_id,
                connection_name: entry.connection_name.clone(),
                db_type: entry.db_type,
                active,
                idle,
                total: active + idle,
                waiting,
                max_pool_size: entry.max_size.load(Ordering::Acquire),
                ssh_active: entry.is_ssh_alive(),
                last_used_at,
            });
        }
        pools.sort_by_key(|p| p.connection_id);
        ConnectionPoolOverview {
            max_pools: self.max_pools,
            active_pools: pools.len(),
            maximum_pool_size: self.max_pool_size(),
            pools,
        }
    }
}

/// RAII guard keeping `PoolEntry::waiting_count` exact even if an async borrow is cancelled/dropped.
struct WaitingGuard {
    counter: Arc<AtomicUsize>,
}

impl WaitingGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self { counter }
    }
}

impl Drop for WaitingGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn reap_idle_entries(
    pools: &RwLock<HashMap<i64, Arc<PoolEntry>>>,
    session_ttl: Duration,
    pool_ttl: Duration,
) -> (usize, usize) {
    let entries: Vec<Arc<PoolEntry>> = pools.read().await.values().cloned().collect();
    let mut reaped_sessions = 0usize;
    let mut candidate_evicts: Vec<(i64, Arc<PoolEntry>)> = Vec::new();
    let now_mono = pool_monotonic_ms();
    let pool_ttl_ms = pool_ttl.as_millis() as u64;

    for entry in entries {
        let idle_empty = {
            let mut idle_guard = entry.idle.lock().await;
            let before = idle_guard.len();
            idle_guard.retain(|item| {
                !item.session.is_broken() && item.returned_at.elapsed() < session_ttl
            });
            reaped_sessions += before.saturating_sub(idle_guard.len());
            idle_guard.is_empty()
        };
        let last_mono = entry.last_used_mono_ms.load(Ordering::Acquire);
        let pool_idle_expired = now_mono.saturating_sub(last_mono) >= pool_ttl_ms;
        if entry.has_dead_ssh_tunnel()
            || (idle_empty
                && pool_idle_expired
                && entry.active_count.load(Ordering::Acquire) == 0
                && entry.waiting_count.load(Ordering::Acquire) == 0)
        {
            candidate_evicts.push((entry.connection_id, entry));
        }
    }

    let mut reaped_pools = 0usize;
    if !candidate_evicts.is_empty() {
        let mut guard = pools.write().await;
        for (cid, expected) in candidate_evicts {
            let still_evictable = guard.get(&cid).is_some_and(|cur| {
                Arc::ptr_eq(cur, &expected)
                    && (cur.has_dead_ssh_tunnel()
                        || (cur.active_count.load(Ordering::Acquire) == 0
                            && cur.waiting_count.load(Ordering::Acquire) == 0
                            && now_mono
                                .saturating_sub(cur.last_used_mono_ms.load(Ordering::Acquire))
                                >= pool_ttl_ms
                            && cur.idle.try_lock().is_ok_and(|g| g.is_empty())))
            });
            if still_evictable {
                guard.remove(&cid);
                reaped_pools += 1;
            }
        }
    }
    (reaped_sessions, reaped_pools)
}

pub async fn build_connect_params(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    drivers_dir: Option<std::path::PathBuf>,
) -> ZqlResult<(ConnectParams, Option<SshTunnelGuard>)> {
    if let Some(sql) = &profile.init_sql {
        crate::execution_policy::validate_init_sql(sql, profile.db_type, Some(profile))?;
    }
    let mut effective_url = profile.jdbc_url.clone();
    let mut tunnel = None;

    if profile.ssh.enabled {
        let ep = parse_endpoint(profile.db_type, &profile.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_ssh_tunnel_parse_url_failed(
                &sanitize_jdbc_url_for_display(&profile.jdbc_url),
            ))
        })?;
        let ssh_cfg = SshTunnelConfig {
            enabled: true,
            host: profile.ssh.host.clone(),
            port: profile.ssh.port,
            username: profile.ssh.username.clone(),
            auth_mode: profile.ssh.auth_mode,
            password: secrets.ssh_password.clone(),
            private_key: secrets.ssh_private_key.clone(),
            passphrase: secrets.ssh_passphrase.clone(),
            server_fingerprint: profile.ssh.server_fingerprint.clone(),
            skip_host_key_check: profile.ssh.skip_host_key_check,
        };
        let guard = SshTunnelManager::open_tunnel(&ssh_cfg, &ep.host, ep.port).await?;
        effective_url =
            rewrite_url_for_tunnel(profile.db_type, &profile.jdbc_url, guard.local_port());
        tunnel = Some(guard);
    }

    Ok((
        ConnectParams {
            db_type: profile.db_type,
            jdbc_url: effective_url,
            username: profile.username.clone(),
            password: secrets.password.clone().unwrap_or_default(),
            default_schema: profile.default_schema.clone(),
            init_sql: profile.init_sql.clone(),
            connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS,
            driver_mode: profile.driver_mode,
            drivers_dir,
            readonly: profile.readonly,
        },
        tunnel,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ConnectionRequest, DriverMode, Environment};

    #[tokio::test]
    async fn pool_resize_cancels_pending_shrink_and_preserves_exact_permits() {
        let store = Arc::new(Store::open_in_memory("pool-resize-cas-key").unwrap());
        store.update_remote_pool_settings(3).unwrap();
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "pool-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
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

        let pools = PoolRegistry::new(store);
        // Borrow all 3 permits so shrinking from 3 -> 1 records pending_shrink = 2
        let s1 = pools.borrow(conn.id).await.unwrap();
        let s2 = pools.borrow(conn.id).await.unwrap();
        let s3 = pools.borrow(conn.id).await.unwrap();

        pools.resize_all(1).await;
        // Now grow from 1 -> 4 while all 3 sessions are still active:
        // delta = 3 cancels pending_shrink = 2 and adds 1 new permit (total capacity = 4)
        pools.resize_all(4).await;
        let s4 = pools.borrow(conn.id).await.unwrap();
        // 4 active out of max 4 -> semaphore has 0 available permits right now
        let entry = pools.pools.read().await.get(&conn.id).cloned().unwrap();
        assert_eq!(entry.pending_shrink.load(Ordering::Acquire), 0);
        assert_eq!(entry.semaphore.available_permits(), 0);

        drop((s1, s2, s3, s4));
        assert_eq!(entry.semaphore.available_permits(), 4);
    }

    #[tokio::test]
    async fn pool_reap_idle_drops_expired_sessions_and_evicts_empty_idle_pools() {
        let store = Arc::new(Store::open_in_memory("pool-idle-reap-key").unwrap());
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "idle-reap-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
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

        let pools = PoolRegistry::new(store);
        let s1 = pools.borrow(conn.id).await.unwrap();
        let s2 = pools.borrow(conn.id).await.unwrap();
        drop(s1);
        tokio::time::sleep(Duration::from_millis(35)).await;
        // Return s2 later so s1 is expired (>= 25ms) while s2 is still fresh (< 25ms)
        drop(s2);
        assert_eq!(pools.overview().await.pools[0].idle, 2);

        let (reaped_sess, reaped_pools) = pools
            .reap_idle(Duration::from_millis(25), Duration::from_millis(60))
            .await;
        assert_eq!(reaped_sess, 1);
        assert_eq!(reaped_pools, 0);
        assert_eq!(pools.overview().await.pools[0].idle, 1);

        // Keep an active borrow: pool entry must NOT be evicted even after pool_ttl elapses
        let active = pools.borrow(conn.id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(45)).await;
        let (_, reaped_while_active) = pools
            .reap_idle(Duration::from_millis(10), Duration::from_millis(20))
            .await;
        assert_eq!(reaped_while_active, 0);
        assert_eq!(pools.overview().await.active_pools, 1);

        // Release active borrow and let both session_ttl and pool_ttl expire
        drop(active);
        tokio::time::sleep(Duration::from_millis(35)).await;
        let (reaped_sess_final, reaped_pools_final) = pools
            .reap_idle(Duration::from_millis(15), Duration::from_millis(20))
            .await;
        assert_eq!(reaped_sess_final, 1);
        assert_eq!(reaped_pools_final, 1);
        assert_eq!(pools.overview().await.active_pools, 0);
    }

    #[tokio::test]
    async fn cancelled_borrow_releases_waiting_count_and_allows_idle_reap() {
        let store = Arc::new(Store::open_in_memory("pool-wait-cancel-key").unwrap());
        store.update_remote_pool_settings(1).unwrap();
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "wait-cancel-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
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

        let pools = PoolRegistry::new(store);
        let held = pools.borrow(conn.id).await.unwrap();
        for _ in 0..3 {
            let timed_out =
                tokio::time::timeout(Duration::from_millis(40), pools.borrow(conn.id)).await;
            assert!(timed_out.is_err());
        }
        assert_eq!(pools.overview().await.pools[0].waiting, 0);

        drop(held);
        assert_eq!(pools.overview().await.pools[0].waiting, 0);
        tokio::time::sleep(Duration::from_millis(25)).await;
        let (reaped_sess, reaped_pools) = pools
            .reap_idle(Duration::from_millis(10), Duration::from_millis(15))
            .await;
        assert_eq!(reaped_sess, 1);
        assert_eq!(reaped_pools, 1);
        assert_eq!(pools.overview().await.active_pools, 0);
    }

    #[tokio::test]
    async fn borrow_cancellable_aborts_pool_wait_immediately_on_cancel() {
        let store = Arc::new(Store::open_in_memory("pool-borrow-cancel-key").unwrap());
        store.update_remote_pool_settings(1).unwrap();
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "borrow-cancel-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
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

        let pools = PoolRegistry::new(store);
        let held = pools.borrow(conn.id).await.unwrap();
        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            cancel_trigger.cancel();
        });

        let started = Instant::now();
        let err = pools
            .borrow_cancellable(conn.id, &cancel)
            .await
            .err()
            .expect("cancelled borrow must return Err");
        assert_eq!(err.status, 409);
        assert_eq!(err.code, ErrorCode::SqlCancelled);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "borrow_cancellable took {:?} instead of aborting immediately",
            started.elapsed()
        );
        assert_eq!(pools.overview().await.pools[0].waiting, 0);
        drop(held);
    }
}
