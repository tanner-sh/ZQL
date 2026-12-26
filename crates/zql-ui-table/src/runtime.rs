use gpui_kit::{AsyncWindowContext, Entity, WeakEntity, Window};
use zql_core::{ConnectionProfile, Environment, ZqlError, ZqlResult};
use zql_ui_shell::{AppState, ConfirmationPrompt, ConfirmationResult};
use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::{Handle, Runtime};

static FALLBACK_RT: OnceLock<Runtime> = OnceLock::new();

/// Obtain the active Tokio runtime handle, or fall back to a shared multi-threaded runtime.
pub fn tokio_handle() -> Handle {
    if let Ok(handle) = Handle::try_current() {
        return handle;
    }
    FALLBACK_RT
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("zql-ui-table-tokio")
                .build()
                .expect("failed to start zql-ui-table tokio runtime")
        })
        .handle()
        .clone()
}

/// Run an async `Send + 'static` future on Tokio and await its result safely from GPUI's executor.
/// Captures `JoinError` (including task panics / cancellation) and returns a `ZqlError` instead of
/// panicking on the UI thread (which would abort the desktop process under release `panic = "abort"`).
pub async fn run_on_tokio<F, T>(fut: F) -> ZqlResult<T>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let handle = tokio_handle();
    handle.spawn(fut).await.map_err(|join_err| {
        eprintln!("[zql-ui-table] background engine task join error: {join_err}");
        let locale = zql_core::i18n::current_locale();
        ZqlError::internal(crate::i18n::CommonMsg::ErrBackgroundTaskFailed.get(locale))
    })
}

/// Run an async `Send + 'static` future returning `ZqlResult<T>` on Tokio and flatten `JoinError`.
pub async fn run_on_tokio_result<F, T>(fut: F) -> ZqlResult<T>
where
    F: Future<Output = ZqlResult<T>> + Send + 'static,
    T: Send + 'static,
{
    run_on_tokio(fut).await?
}

/// Prompt the user via `AppState::open_confirmation` and await their typed confirmation response.
pub async fn request_confirmation(
    app_state: Entity<AppState>,
    prompt: ConfirmationPrompt,
    cx: &mut AsyncWindowContext,
) -> Option<ConfirmationResult> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app_state.update(cx, |state, cx| {
        state.open_confirmation(prompt, tx, cx);
    });
    rx.await.ok().flatten()
}

/// If the target connection is `Environment::Prod`, request exact-name confirmation from the user.
/// Returns `Ok(None)` for non-prod connections, `Ok(Some(name))` when confirmed, or `Err` if cancelled.
pub async fn ensure_production_confirmation(
    app_state: Entity<AppState>,
    profile: Option<ConnectionProfile>,
    action_label: impl Into<String>,
    detail: Option<String>,
    cx: &mut AsyncWindowContext,
) -> ZqlResult<Option<String>> {
    let Some(conn) = profile else {
        return Ok(None);
    };
    if conn.environment != Environment::Prod {
        return Ok(None);
    }
    let prompt = ConfirmationPrompt::Production {
        connection_name: conn.name.clone(),
        action_label: action_label.into(),
        detail,
    };
    match request_confirmation(app_state.clone(), prompt, cx).await {
        Some(res) => Ok(Some(res.typed_text)),
        None => {
            let mut locale = zql_core::i18n::current_locale();
            app_state.update(cx, |state, _| {
                locale = state.locale();
            });
            Err(ZqlError::bad_request(
                crate::i18n::CommonMsg::ProdActionCancelled.get(locale),
            ))
        }
    }
}

/// Helper to safely update a weak entity from an async GPUI task.
pub fn update_weak<T: 'static>(
    weak: &WeakEntity<T>,
    cx: &mut AsyncWindowContext,
    f: impl FnOnce(&mut T, &mut Window, &mut gpui_kit::Context<T>),
) {
    let _ = weak.update_in(cx, f);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_on_tokio_catches_background_panic_without_aborting() {
        let rt = tokio_handle();
        let res: ZqlResult<i32> = rt.block_on(async {
            run_on_tokio(async {
                panic!("simulated driver panic");
            })
            .await
        });
        assert!(res.is_err());

        let ok_res = rt.block_on(async {
            run_on_tokio_result(async { Ok::<_, ZqlError>(42) }).await
        });
        assert_eq!(ok_res.ok(), Some(42));
    }
}
