//! 共享 Tokio 运行时卸载与 panic 安全捕获原语，支持上层 Future Drop 自动中止取消（[`AbortOnDrop`]），
//! 并自动跨线程透传 `zql_core::i18n::Locale`。

use crate::i18n::format_background_task_panicked;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use zql_client::{ClientFuture, box_client_future};
use zql_core::i18n::{current_locale, with_locale};
use zql_core::{ZqlError, ZqlResult};
use zql_ops::i18n::with_locale_async;

static SHARED_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Wrapper around [`tokio::task::JoinHandle`] that aborts the underlying Tokio task whenever the
/// awaiting future is dropped (e.g., tab closed, connection switched, or debounced search replaced).
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx)
    }
}

/// Obtain a handle to the shared multi-threaded Tokio runtime used by desktop adapters.
pub fn tokio_handle() -> tokio::runtime::Handle {
    SHARED_RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("zql-client-local")
                .build()
                .expect("failed to build shared Tokio runtime for zql-client-local")
        })
        .handle()
        .clone()
}

/// Spawn an async backend call on `handle`, preserving current UI locale, aborting the Tokio task
/// if the returned future is dropped, and catching task panics so GPUI's foreground executor never
/// aborts.
pub fn run_on_handle<F, T>(handle: tokio::runtime::Handle, fut: F) -> ClientFuture<'static, ZqlResult<T>>
where
    F: Future<Output = ZqlResult<T>> + Send + 'static,
    T: Send + 'static,
{
    let locale = current_locale();
    box_client_future(async move {
        let jh = AbortOnDrop(handle.spawn(with_locale_async(locale, fut)));
        match jh.await {
            Ok(result) => result,
            Err(join_err) => Err(ZqlError::internal(format_background_task_panicked(join_err))),
        }
    })
}

/// Spawn a detached async backend call on `handle` that intentionally keeps running to completion
/// even if the caller drops the returned future (for explicit background job submission handshakes).
pub fn run_on_handle_detached<F, T>(
    handle: tokio::runtime::Handle,
    fut: F,
) -> ClientFuture<'static, ZqlResult<T>>
where
    F: Future<Output = ZqlResult<T>> + Send + 'static,
    T: Send + 'static,
{
    let locale = current_locale();
    box_client_future(async move {
        let jh = handle.spawn(with_locale_async(locale, fut));
        match jh.await {
            Ok(result) => result,
            Err(join_err) => Err(ZqlError::internal(format_background_task_panicked(join_err))),
        }
    })
}

/// Spawn a blocking backend call on `handle`'s blocking pool, preserving locale, cancelling queued
/// blocking work on drop, and catching panics.
pub fn run_blocking_on_handle<F, T>(
    handle: tokio::runtime::Handle,
    f: F,
) -> ClientFuture<'static, ZqlResult<T>>
where
    F: FnOnce() -> ZqlResult<T> + Send + 'static,
    T: Send + 'static,
{
    let locale = current_locale();
    box_client_future(async move {
        let jh = AbortOnDrop(handle.spawn_blocking(move || with_locale(locale, f)));
        match jh.await {
            Ok(result) => result,
            Err(join_err) => Err(ZqlError::internal(format_background_task_panicked(join_err))),
        }
    })
}

/// Convenience wrapper using [`tokio_handle`].
pub fn run_on_tokio<F, T>(fut: F) -> ClientFuture<'static, ZqlResult<T>>
where
    F: Future<Output = ZqlResult<T>> + Send + 'static,
    T: Send + 'static,
{
    run_on_handle(tokio_handle(), fut)
}

/// Convenience detached wrapper using [`tokio_handle`].
pub fn run_on_tokio_detached<F, T>(fut: F) -> ClientFuture<'static, ZqlResult<T>>
where
    F: Future<Output = ZqlResult<T>> + Send + 'static,
    T: Send + 'static,
{
    run_on_handle_detached(tokio_handle(), fut)
}

/// Convenience blocking wrapper using [`tokio_handle`].
pub fn run_blocking_on_tokio<F, T>(f: F) -> ClientFuture<'static, ZqlResult<T>>
where
    F: FnOnce() -> ZqlResult<T> + Send + 'static,
    T: Send + 'static,
{
    run_blocking_on_handle(tokio_handle(), f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn run_on_handle_aborts_task_when_future_is_dropped() {
        let dropped = Arc::new(AtomicBool::new(false));
        let started = Arc::new(tokio::sync::Notify::new());
        let dropped_bg = dropped.clone();
        let started_bg = started.clone();

        let mut fut = run_on_handle(tokio::runtime::Handle::current(), async move {
            let _flag = DropFlag(dropped_bg);
            started_bg.notify_one();
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(())
        });

        // Poll once to start the spawned task, wait until it enters sleep, then drop the future.
        let handle = tokio::spawn(async move {
            let _ = (&mut fut).await;
        });
        started.notified().await;
        handle.abort();
        let _ = handle.await;

        tokio::time::timeout(Duration::from_secs(2), async {
            while !dropped.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("spawned task must be aborted promptly when awaiting future is dropped");
    }

    #[tokio::test]
    async fn run_on_handle_detached_continues_after_caller_drop() {
        let finished = Arc::new(AtomicBool::new(false));
        let started = Arc::new(tokio::sync::Notify::new());
        let finished_bg = finished.clone();
        let started_bg = started.clone();

        let fut = run_on_handle_detached(tokio::runtime::Handle::current(), async move {
            started_bg.notify_one();
            tokio::time::sleep(Duration::from_millis(40)).await;
            finished_bg.store(true, Ordering::SeqCst);
            Ok(())
        });

        let handle = tokio::spawn(async move {
            let _ = fut.await;
        });
        started.notified().await;
        handle.abort();
        let _ = handle.await;

        tokio::time::timeout(Duration::from_secs(2), async {
            while !finished.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("detached task must run to completion even after caller drop");
    }
}
