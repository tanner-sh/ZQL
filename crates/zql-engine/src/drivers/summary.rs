//! 仅供系统信息使用的短期摘要。连接路由和驱动诊断始终实时探测。
use super::registry::{
    ENV_JAVA_BIN, ENV_JDBC_AGENT_JAR, ENV_JDBC_EXTRA_JARS, collect_jdbc_jars, find_java_bin,
    find_jdbc_agent_jar, list_installed_external_agents,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use zql_core::{ZqlError, ZqlResult};

// 安装和导入可能不经过 EngineHub。各实例只共享失效信号，不共享驱动数据。
static COMPONENT_REVISION: AtomicU64 = AtomicU64::new(0);
const TTL: Duration = Duration::from_secs(5);

pub(super) fn component_installed() {
    COMPONENT_REVISION.fetch_add(1, Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverRuntimeSummary {
    pub jdbc_agent_ready: bool,
    pub installed_jdbc_jars: usize,
    pub installed_external_agents: usize,
}

fn inspect(root: &Path) -> DriverRuntimeSummary {
    DriverRuntimeSummary {
        // 没有通用代理时无需启动 Java，也无需构造完整的方言诊断矩阵。
        jdbc_agent_ready: find_jdbc_agent_jar(root).is_some() && find_java_bin(root).is_some(),
        installed_jdbc_jars: collect_jdbc_jars(root)
            .iter()
            .filter_map(|path| path.file_name()?.to_str())
            .count(),
        installed_external_agents: list_installed_external_agents(root).len(),
    }
}

#[derive(PartialEq, Eq)]
struct ProbeKey {
    root: PathBuf,
    config: [Option<OsString>; 5],
    revision: u64,
}

struct CachedSummary {
    key: ProbeKey,
    scanned: Instant,
    summary: DriverRuntimeSummary,
}

#[derive(Default)]
pub(crate) struct DriverSummaryCache {
    entry: Arc<Mutex<Option<CachedSummary>>>,
}

impl DriverSummaryCache {
    pub(crate) async fn get(&self, root: PathBuf) -> ZqlResult<DriverRuntimeSummary> {
        self.get_or_probe(root, &COMPONENT_REVISION, inspect).await
    }

    async fn get_or_probe(
        &self,
        root: PathBuf,
        revision: &AtomicU64,
        probe: impl FnOnce(&Path) -> DriverRuntimeSummary + Send + 'static,
    ) -> ZqlResult<DriverRuntimeSummary> {
        let mut entry = self.entry.clone().lock_owned().await;
        // 排队后再读取版本。探测期间有新组件发布时，下一次访问会重新探测。
        let key = ProbeKey {
            root,
            config: [
                ENV_JAVA_BIN,
                ENV_JDBC_AGENT_JAR,
                ENV_JDBC_EXTRA_JARS,
                "JAVA_HOME",
                "PATH",
            ]
            .map(std::env::var_os),
            revision: revision.load(Ordering::Acquire),
        };
        if let Some(cached) = entry.as_ref()
            && cached.key == key
            && cached.scanned.elapsed() < TTL
        {
            return Ok(cached.summary);
        }

        // 由阻塞任务持有锁，即使首个请求取消，其他请求也能复用本次结果。
        tokio::task::spawn_blocking(move || {
            let summary = probe(&key.root);
            *entry = Some(CachedSummary {
                key,
                scanned: Instant::now(),
                summary,
            });
            summary
        })
        .await
        .map_err(|err| {
            ZqlError::internal(crate::i18n::drivers::format_driver_summary_probe_failed(
                err,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn driver_summary_coalesces_requests_and_refreshes_on_install_or_expiry() {
        let cache = DriverSummaryCache::default();
        let revision = AtomicU64::new(0);
        let probes = Arc::new(AtomicU64::new(0));
        let request = || {
            let probes = probes.clone();
            cache.get_or_probe(PathBuf::new(), &revision, move |_| DriverRuntimeSummary {
                jdbc_agent_ready: false,
                installed_jdbc_jars: probes.fetch_add(1, Ordering::Relaxed) as usize,
                installed_external_agents: 0,
            })
        };
        let (a, b, c) = tokio::join!(request(), request(), request());
        let first = a.unwrap();
        assert_eq!(first, b.unwrap());
        assert_eq!(first, c.unwrap());
        assert_eq!(probes.load(Ordering::Relaxed), 1);

        revision.fetch_add(1, Ordering::Release);
        assert_eq!(request().await.unwrap().installed_jdbc_jars, 1);
        cache.entry.lock().await.as_mut().unwrap().scanned -= TTL;
        assert_eq!(request().await.unwrap().installed_jdbc_jars, 2);
    }
}
