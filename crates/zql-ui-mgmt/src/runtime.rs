use crate::i18n::settings::SettingsMsg;
use gpui_kit::{AsyncWindowContext, Entity, WeakEntity, Window};
use std::sync::Arc;
use zql_client::{PickedFile, PlatformBridge};
use zql_core::{ConnectionProfile, Environment, ZqlError, ZqlResult};
use zql_ui_shell::{AppState, ConfirmationPrompt, ConfirmationResult};

/// Read `(file_name, bytes)` from a [`PickedFile`] uniformly across Web (`Bytes`) and Desktop
/// (`LocalPath` via bounded [`PlatformBridge::read_file_bytes`], zero `std::fs` in UI crates).
pub async fn read_picked_file_bytes(
    platform: &Arc<dyn PlatformBridge>,
    picked: PickedFile,
    max_bytes: u64,
) -> ZqlResult<(String, Vec<u8>)> {
    match picked {
        PickedFile::Bytes { file_name, bytes } => {
            if (bytes.len() as u64) > max_bytes {
                return Err(ZqlError::bad_request(format!(
                    "File `{file_name}` exceeds maximum allowed size ({max_bytes} bytes)"
                )));
            }
            Ok((file_name, bytes))
        }
        PickedFile::LocalPath(path) => {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("upload.bin")
                .to_string();
            let bytes = platform.read_file_bytes(path, max_bytes).await?;
            Ok((file_name, bytes))
        }
    }
}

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
    let locale = app_state.read_with(cx, |s, _| s.locale());
    match request_confirmation(app_state, prompt, cx).await {
        Some(res) => Ok(Some(res.typed_text)),
        None => Err(ZqlError::bad_request(
            SettingsMsg::RuntimeProdCancelled.get(locale),
        )),
    }
}

pub fn update_weak<T: 'static>(
    weak: &WeakEntity<T>,
    cx: &mut AsyncWindowContext,
    f: impl FnOnce(&mut T, &mut Window, &mut gpui_kit::Context<T>),
) {
    let _ = weak.update_in(cx, f);
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::sync::Arc;
    use zql_client::WorkbenchClient;
    use zql_client_local::LocalWorkbenchClient;
    use zql_core::{ConnectionRequest, DbType, Environment};
    use zql_ops::AppServices;
    use zql_store::{AppHome, Store};

    fn test_client() -> (Arc<dyn WorkbenchClient>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("zql-ui-mgmt-rt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = Store::open_with_crypto(
            AppHome::new(&dir),
            Arc::new(zql_store::CryptoService::new("ui-mgmt-rt-test-key")),
        )
        .expect("open store");
        let services = AppServices::from_store(Arc::new(store));
        let client: Arc<dyn WorkbenchClient> = Arc::new(LocalWorkbenchClient::new(services));
        (client, dir)
    }

    #[test]
    fn connection_detail_reports_saved_password_without_decrypting_secret() {
        let (client, dir) = test_client();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async {
            let without_pw = client
                .connections()
                .create(ConnectionRequest {
                    name: "demo-sqlite".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "jdbc:sqlite::memory:".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: zql_core::DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                })
                .await
                .expect("create conn without password");
            let detail_without = client
                .connections()
                .get(without_pw.id)
                .await
                .expect("get detail without pw");
            assert!(!detail_without.has_saved_password);

            let with_pw = client
                .connections()
                .create(ConnectionRequest {
                    name: "demo-pg".into(),
                    db_type: DbType::PostgreSql,
                    jdbc_url: "jdbc:postgresql://127.0.0.1:5432/demo".into(),
                    username: "demo".into(),
                    password: Some("test-only-placeholder-pw".into()),
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: zql_core::DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                })
                .await
                .expect("create conn with password");
            let detail_with = client
                .connections()
                .get(with_pw.id)
                .await
                .expect("get detail with pw");
            assert!(detail_with.has_saved_password);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
