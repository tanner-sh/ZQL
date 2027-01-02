use gpui_kit::{AsyncWindowContext, ClipboardItem, Entity, WeakEntity, Window};
use zql_core::{ConnectionProfile, Environment, ZqlError, ZqlResult};
use zql_ui_shell::{AppState, ConfirmationPrompt, ConfirmationResult};

/// Prompt the user via `AppState::open_confirmation` and await their typed confirmation response.
pub async fn request_confirmation(
    app_state: Entity<AppState>,
    prompt: ConfirmationPrompt,
    cx: &mut AsyncWindowContext,
) -> Option<ConfirmationResult> {
    let (tx, rx) = zql_ui_shell::confirmation_oneshot::channel();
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

/// Copy plain text to the clipboard across Desktop GPUI and Web GPUI (`gpui_platform_web`).
pub fn copy_text_to_clipboard(text: String, cx: &mut gpui_kit::App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}

#[cfg(test)]
mod tests {
    use zql_ui_shell::{ConfirmationPrompt, ConfirmationResult, PendingConfirmation};

    #[test]
    fn confirmation_oneshot_resolves_and_cancels_cleanly_without_tokio() {
        let (tx, mut rx) = zql_ui_shell::confirmation_oneshot::channel();
        let pending = PendingConfirmation::new(
            ConfirmationPrompt::Production {
                connection_name: "prod-db".into(),
                action_label: "Commit".into(),
                detail: None,
            },
            tx,
        );
        pending.resolve(Some(ConfirmationResult {
            typed_text: "prod-db".into(),
        }));
        let resolved = rx.try_recv().unwrap().flatten().unwrap();
        assert_eq!(resolved.typed_text, "prod-db");

        let (tx_cancel, mut rx_cancel) = zql_ui_shell::confirmation_oneshot::channel();
        let pending_cancel = PendingConfirmation::new(
            ConfirmationPrompt::Production {
                connection_name: "prod-db".into(),
                action_label: "Commit".into(),
                detail: None,
            },
            tx_cancel,
        );
        pending_cancel.resolve(None);
        assert!(rx_cancel.try_recv().unwrap().flatten().is_none());
    }
}
