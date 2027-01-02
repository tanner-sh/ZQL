//! 桌面端 `PlatformBridge` 实现（`sys-locale`、`PreferencesStore` 同步刷盘、OS 打开/定位、可选原生窗口回调挂钩）。

use crate::i18n::{LocalClientMsg, format_file_read_failed, format_file_too_large};
use crate::runtime::run_blocking_on_tokio;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zql_client::{
    ClientFuture, ExportTarget, FilePickOptions, PickedFile, PlatformBridge, PlatformCapabilities,
    SaveOutcome, box_client_future,
};
use zql_core::{ErrorCode, UserPreferences, ZqlError, ZqlResult};
use zql_store::PreferencesStore;

pub type PickFileHook =
    Arc<dyn Fn(FilePickOptions) -> ClientFuture<'static, ZqlResult<Option<PickedFile>>> + Send + Sync>;
pub type PickDirHook =
    Arc<dyn Fn(String) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>> + Send + Sync>;
pub type SavePathHook =
    Arc<dyn Fn(String) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>> + Send + Sync>;
pub type ReadClipboardHook =
    Arc<dyn Fn() -> ClientFuture<'static, ZqlResult<Option<String>>> + Send + Sync>;
pub type WriteClipboardHook = Arc<dyn Fn(String) + Send + Sync>;

/// Optional desktop UI host hooks injected by `zql-app` (GPUI native dialogs & clipboard).
#[derive(Clone, Default)]
pub struct DesktopPlatformHooks {
    pub pick_file: Option<PickFileHook>,
    pub pick_directory: Option<PickDirHook>,
    pub choose_save_path: Option<SavePathHook>,
    pub read_clipboard: Option<ReadClipboardHook>,
    pub write_clipboard: Option<WriteClipboardHook>,
}

/// Native desktop implementation of [`PlatformBridge`].
#[derive(Clone)]
pub struct DesktopPlatformBridge {
    preferences_store: Option<PreferencesStore>,
    hooks: DesktopPlatformHooks,
}

impl Default for DesktopPlatformBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopPlatformBridge {
    pub fn new() -> Self {
        Self {
            preferences_store: None,
            hooks: DesktopPlatformHooks::default(),
        }
    }

    pub fn with_preferences_store(mut self, store: PreferencesStore) -> Self {
        self.preferences_store = Some(store);
        self
    }

    pub fn with_hooks(mut self, hooks: DesktopPlatformHooks) -> Self {
        self.hooks = hooks;
        self
    }

    fn launch_os_open(target: &str, reveal: bool) {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let mut cmd = std::process::Command::new("open");
            if reveal {
                cmd.arg("-R");
            }
            cmd.arg(trimmed);
            let _ = cmd.spawn();
        }
        #[cfg(target_os = "windows")]
        {
            let mut cmd = std::process::Command::new("explorer");
            if reveal {
                cmd.arg(format!("/select,{trimmed}"));
            } else {
                cmd.arg(trimmed);
            }
            let _ = cmd.spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let target_arg = if reveal {
                Path::new(trimmed)
                    .parent()
                    .and_then(|p| p.to_str())
                    .unwrap_or(trimmed)
            } else {
                trimmed
            };
            let _ = std::process::Command::new("xdg-open").arg(target_arg).spawn();
        }
    }
}

impl PlatformBridge for DesktopPlatformBridge {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::desktop()
    }

    fn system_locales(&self) -> Vec<String> {
        sys_locale::get_locales().collect()
    }

    fn pick_file(
        &self,
        opts: FilePickOptions,
    ) -> ClientFuture<'static, ZqlResult<Option<PickedFile>>> {
        if let Some(ref hook) = self.hooks.pick_file {
            hook(opts)
        } else {
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::InternalError,
                    LocalClientMsg::NativeDialogUnavailable.text(),
                ))
            })
        }
    }

    fn pick_directory(&self, title: &str) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>> {
        if let Some(ref hook) = self.hooks.pick_directory {
            hook(title.to_string())
        } else {
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::InternalError,
                    LocalClientMsg::NativeDialogUnavailable.text(),
                ))
            })
        }
    }

    fn save_bytes(
        &self,
        suggested_name: &str,
        _mime: &str,
        bytes: Vec<u8>,
    ) -> ClientFuture<'static, ZqlResult<SaveOutcome>> {
        let hook = self.hooks.choose_save_path.clone();
        let suggested = suggested_name.to_string();
        box_client_future(async move {
            let Some(hook) = hook else {
                return Err(ZqlError::new(
                    501,
                    ErrorCode::InternalError,
                    LocalClientMsg::NativeDialogUnavailable.text(),
                ));
            };
            let Some(dest) = hook(suggested).await? else {
                return Ok(SaveOutcome::Cancelled);
            };
            let dest_for_write = dest.clone();
            run_blocking_on_tokio(move || write_bytes_atomically(&dest_for_write, &bytes)).await?;
            Ok(SaveOutcome::SavedToPath(dest))
        })
    }

    fn choose_export_target(
        &self,
        suggested_name: &str,
    ) -> ClientFuture<'static, ZqlResult<Option<ExportTarget>>> {
        let hook = self.hooks.choose_save_path.clone();
        let suggested = suggested_name.to_string();
        box_client_future(async move {
            let Some(hook) = hook else {
                return Err(ZqlError::new(
                    501,
                    ErrorCode::InternalError,
                    LocalClientMsg::NativeDialogUnavailable.text(),
                ));
            };
            Ok(hook(suggested).await?.map(ExportTarget::LocalFile))
        })
    }

    fn open_url(&self, url: &str) {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return;
        }
        Self::launch_os_open(trimmed, false);
    }

    fn reveal_path(&self, path: &str) {
        if Path::new(path).exists() {
            Self::launch_os_open(path, true);
        }
    }

    fn open_with_system(&self, path: &str) {
        if Path::new(path).exists() {
            Self::launch_os_open(path, false);
        }
    }

    fn read_clipboard_text(&self) -> ClientFuture<'static, ZqlResult<Option<String>>> {
        if let Some(ref hook) = self.hooks.read_clipboard {
            hook()
        } else {
            box_client_future(async {
                Err(ZqlError::new(
                    501,
                    ErrorCode::InternalError,
                    LocalClientMsg::ClipboardUnavailable.text(),
                ))
            })
        }
    }

    fn write_clipboard_text(&self, text: String) {
        if let Some(ref hook) = self.hooks.write_clipboard {
            hook(text);
        }
    }

    fn read_file_bytes(
        &self,
        path: PathBuf,
        max_bytes: u64,
    ) -> ClientFuture<'static, ZqlResult<Vec<u8>>> {
        run_blocking_on_tokio(move || read_regular_file_bounded(&path, max_bytes))
    }

    fn flush_preferences_sync(&self, prefs: &UserPreferences) -> ZqlResult<()> {
        if let Some(ref store) = self.preferences_store {
            store.save(prefs)?;
        }
        Ok(())
    }
}

fn write_bytes_atomically(dest: &Path, bytes: &[u8]) -> ZqlResult<()> {
    use std::io::Write as _;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            ZqlError::internal(format!(
                "Failed to create directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("export");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp = match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match std::fs::rename(&tmp, dest) {
            Ok(()) => Ok(()),
            #[cfg(windows)]
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) && dest.exists() =>
            {
                std::fs::remove_file(dest)?;
                std::fs::rename(&tmp, dest)
            }
            Err(err) => Err(err),
        }
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(ZqlError::internal(format!(
            "Failed to save file {}: {e}",
            dest.display()
        )));
    }
    Ok(())
}

fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> ZqlResult<Vec<u8>> {
    // Inspect metadata before `File::open` so FIFOs/named pipes and directories cannot block open().
    let pre_meta = std::fs::metadata(path)
        .map_err(|e| ZqlError::bad_request(format_file_read_failed(e)))?;
    if !pre_meta.is_file() {
        return Err(ZqlError::bad_request(LocalClientMsg::FileNotRegular.text()));
    }
    if pre_meta.len() > max_bytes {
        return Err(ZqlError::bad_request(format_file_too_large(max_bytes)));
    }

    let file = std::fs::File::open(path)
        .map_err(|e| ZqlError::bad_request(format_file_read_failed(e)))?;
    let opened_meta = file
        .metadata()
        .map_err(|e| ZqlError::bad_request(format_file_read_failed(e)))?;
    if !opened_meta.is_file() {
        return Err(ZqlError::bad_request(LocalClientMsg::FileNotRegular.text()));
    }

    let cap = usize::try_from(opened_meta.len().min(max_bytes).min(1024 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ZqlError::bad_request(format_file_read_failed(e)))?;
    if buf.len() as u64 > max_bytes {
        return Err(ZqlError::bad_request(format_file_too_large(max_bytes)));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_read_file_bytes_enforces_regular_file_and_size_cap() {
        let dir = std::env::temp_dir().join(format!(
            "zql-platform-read-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("sample.csv");
        std::fs::write(&file_path, b"id,name\n1,alice\n").unwrap();

        let bridge = DesktopPlatformBridge::new();

        // Within cap succeeds
        let bytes = bridge.read_file_bytes(file_path.clone(), 64).await.unwrap();
        assert_eq!(bytes, b"id,name\n1,alice\n");

        // Exact cap succeeds
        let exact = bridge
            .read_file_bytes(file_path.clone(), bytes.len() as u64)
            .await
            .unwrap();
        assert_eq!(exact, bytes);

        // Over cap rejected with 400
        let too_big = bridge
            .read_file_bytes(file_path.clone(), 4)
            .await
            .unwrap_err();
        assert_eq!(too_big.status, 400);
        assert_eq!(too_big.code, ErrorCode::BadRequest);

        // Directory rejected as non-regular file
        let dir_err = bridge.read_file_bytes(dir.clone(), 1024).await.unwrap_err();
        assert_eq!(dir_err.status, 400);
        assert_eq!(dir_err.code, ErrorCode::BadRequest);

        // Missing file rejected with 400
        let missing_err = bridge
            .read_file_bytes(dir.join("does-not-exist.csv"), 1024)
            .await
            .unwrap_err();
        assert_eq!(missing_err.status, 400);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn desktop_save_bytes_preserves_multidot_name_overwrites_atomically_off_ui_thread() {
        let dir = std::env::temp_dir().join(format!(
            "zql-platform-save-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("backup.tar.gz");
        std::fs::write(&dest, b"OLD_PAYLOAD").unwrap();

        let dest_clone = dest.clone();
        let hooks = DesktopPlatformHooks {
            choose_save_path: Some(Arc::new(move |_suggested| {
                let target = dest_clone.clone();
                box_client_future(async move { Ok(Some(target)) })
            })),
            ..Default::default()
        };
        let bridge = DesktopPlatformBridge::new().with_hooks(hooks);

        let outcome = bridge
            .save_bytes("backup.tar.gz", "application/gzip", b"NEW_TAR_GZ".to_vec())
            .await
            .unwrap();
        assert_eq!(outcome, SaveOutcome::SavedToPath(dest.clone()));
        assert_eq!(std::fs::read(&dest).unwrap(), b"NEW_TAR_GZ");

        // Ensure no leftover `.tmp` or mangled `backup.tar.*` sibling files exist.
        let entries: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["backup.tar.gz".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
