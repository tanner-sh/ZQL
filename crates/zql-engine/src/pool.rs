use crate::drivers::{
    open_session, parse_endpoint, rewrite_url_for_tunnel, ConnectParams, DbSession,
};
use crate::ssh::{SshTunnelGuard, SshTunnelManager};
use chrono::Utc;
use zql_core::{
    ConnectionProfile, DbType, ErrorCode, ZqlError, ZqlResult, SshTunnelConfig,
};
use zql_store::{ConnectionSecrets, Store};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, Semaphore};

pub const DEFAULT_MAX_POOLS: usize = 50;
pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;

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
    connection_id: i64,
    connection_name: String,
    db_type: DbType,
    connect_params: ConnectParams,
    ssh_tunnel: Option<Arc<SshTunnelGuard>>,
    max_size: Arc<AtomicUsize>,
    pending_shrink: Arc<AtomicUsize>,
    semaphore: Arc<Semaphore>,
    idle: Arc<Mutex<VecDeque<Arc<dyn DbSession>>>>,
    active_count: Arc<AtomicUsize>,
    waiting_count: Arc<AtomicUsize>,
    last_used_epoch_ms: Arc<AtomicU64>,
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
    idle: Arc<Mutex<VecDeque<Arc<dyn DbSession>>>>,
    active_count: Arc<AtomicUsize>,
    last_used_epoch_ms: Arc<AtomicU64>,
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
    pub(crate) async fn select_namespace(&mut self, target: Option<&str>) -> ZqlResult<Option<String>> {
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
            if let Ok(mut guard) = self.idle.try_lock() {
                guard.push_back(sess);
                drop(guard);
                drop(permit);
            } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let idle = self.idle.clone();
                handle.spawn(async move {
                    // Hold semaphore permit until session is back in idle queue so we never over-allocate
                    idle.lock().await.push_back(sess);
                    drop(permit);
                });
            } else {
                // Outside Tokio runtime: safely drop session and permit without panicking
                drop(sess);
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
    pools: RwLock<HashMap<i64, Arc<PoolEntry>>>,
}

impl PoolRegistry {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            max_pools: DEFAULT_MAX_POOLS,
            pools: RwLock::new(HashMap::new()),
        }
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
        entry.waiting_count.fetch_add(1, Ordering::Relaxed);
        let permit_res = tokio::time::timeout(
            std::time::Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            entry.semaphore.clone().acquire_owned(),
        )
        .await;
        entry.waiting_count.fetch_sub(1, Ordering::Relaxed);

        let permit = match permit_res {
            Ok(Ok(p)) => p,
            _ => {
                return Err(ZqlError::new(
                    503,
                    ErrorCode::RemotePoolExhausted,
                    format!(
                        "连接「{}」的连接池已满（上限 {}），请稍后重试或调大连接池上限。",
                        entry.connection_name,
                        entry.max_size.load(Ordering::Acquire)
                    ),
                ));
            }
        };

        self.ensure_current(&entry.profile)?;
        let existing = {
            let mut guard = entry.idle.lock().await;
            let mut healthy = None;
            while let Some(candidate) = guard.pop_front() {
                if !candidate.is_broken() {
                    healthy = Some(candidate);
                    break;
                }
            }
            healthy
        };
        let session = match existing {
            Some(s) => s,
            None => open_session(&entry.connect_params).await?,
        };

        self.ensure_current(&entry.profile)?;
        entry.active_count.fetch_add(1, Ordering::Relaxed);
        entry
            .last_used_epoch_ms
            .store(Utc::now().timestamp_millis() as u64, Ordering::Relaxed);

        Ok(PooledSession {
            session: Some(session),
            _ssh_tunnel: entry.ssh_tunnel.clone(),
            idle: entry.idle.clone(),
            active_count: entry.active_count.clone(),
            last_used_epoch_ms: entry.last_used_epoch_ms.clone(),
            pending_shrink: entry.pending_shrink.clone(),
            permit: Some(permit),
            discard: false,
            namespace_dirty: false,
        })
    }

    /// Open a dedicated unpooled session (used by manual transactions so TX state never leaks into the pool).
    pub async fn open_dedicated(&self, connection_id: i64) -> ZqlResult<(Arc<dyn DbSession>, Option<SshTunnelGuard>)> {
        let profile = self.store.get_connection(connection_id)?;
        let secrets = self.store.get_connection_secrets(connection_id)?;
        let (params, tunnel) =
            build_connect_params(&profile, &secrets, Some(self.store.home().drivers_dir())).await?;
        self.ensure_current(&profile)?;
        let sess = open_session(&params).await?;
        self.ensure_current(&profile)?;
        Ok((sess, tunnel))
    }

    pub fn ensure_current(&self, expected: &ConnectionProfile) -> ZqlResult<()> {
        if &self.store.get_connection(expected.id)? != expected {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionOperationFailed,
                "连接配置已变更，请重新连接后再执行。",
            ));
        }
        Ok(())
    }

    async fn get_or_create_entry(&self, connection_id: i64) -> ZqlResult<Arc<PoolEntry>> {
        let profile = self.store.get_connection(connection_id)?;
        let cached = self.pools.read().await.get(&connection_id).cloned();
        if let Some(existing) = cached {
            if existing.profile == profile && !existing.has_dead_ssh_tunnel() {
                return Ok(existing);
            }
            // SSH tunnel dropped: evict stale entry and transparently rebuild
            let mut guard = self.pools.write().await;
            if let Some(cur) = guard.get(&connection_id)
                && Arc::ptr_eq(cur, &existing)
            {
                guard.remove(&connection_id);
            }
        }

        // Build outside write lock so SSH/network handshakes never stall other connections
        let secrets = self.store.get_connection_secrets(connection_id)?;
        let (connect_params, tunnel) =
            build_connect_params(&profile, &secrets, Some(self.store.home().drivers_dir())).await?;
        let max_size = self.max_pool_size();

        let new_entry = Arc::new(PoolEntry {
            profile: profile.clone(),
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
        });

        let mut guard = self.pools.write().await;
        self.ensure_current(&profile)?;
        if let Some(existing) = guard.get(&connection_id).cloned()
            && existing.profile == profile && !existing.has_dead_ssh_tunnel()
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
                    format!("已达到最大活动连接池数量上限（{}）。", self.max_pools),
                ));
            }
        }
        guard.insert(connection_id, new_entry.clone());
        Ok(new_entry)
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
            ZqlError::bad_request(format!("启用 SSH 隧道时无法解析目标库地址：{}", profile.jdbc_url))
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
        effective_url = rewrite_url_for_tunnel(profile.db_type, &profile.jdbc_url, guard.local_port());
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
}
