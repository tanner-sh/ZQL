//! 跨端平台能力与 OS / 浏览器桥接契约（文件选择器、导出目标、剪贴板、本地语种探测等）。

use crate::{ClientFuture, MaybeSend, MaybeSync};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use zql_core::{AuthMode, UserPreferences, ZqlResult};

/// Static & runtime capability matrix distinguishing Desktop GPUI from Web GPUI (WASM).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilities {
    pub is_web: bool,
    pub auth_mode: AuthMode,
    /// Controls local path selectors, local JRE directory import, and default export directory settings.
    pub local_filesystem: bool,
    pub native_file_dialogs: bool,
    /// Controls "Reveal in Finder / Explorer" status bar actions.
    pub reveal_in_os: bool,
    /// Controls MCP panel "auto-write local IDE config" vs "copy config snippet".
    pub local_mcp_client_config: bool,
    /// Controls macOS traffic-light padding and native menus/tray integration.
    pub native_window_controls: bool,
    pub clipboard_async_read: bool,
}

impl PlatformCapabilities {
    pub const fn desktop() -> Self {
        Self {
            is_web: false,
            auth_mode: AuthMode::Disabled,
            local_filesystem: true,
            native_file_dialogs: true,
            reveal_in_os: true,
            local_mcp_client_config: true,
            native_window_controls: true,
            clipboard_async_read: false,
        }
    }

    pub const fn web(auth_mode: AuthMode) -> Self {
        Self {
            is_web: true,
            auth_mode,
            local_filesystem: false,
            native_file_dialogs: false,
            reveal_in_os: false,
            local_mcp_client_config: false,
            native_window_controls: false,
            clipboard_async_read: true,
        }
    }
}

/// File selection dialog options passed to [`PlatformBridge::pick_file`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePickOptions {
    pub title: String,
    /// Lowercase extensions without leading dots (e.g. `["sql", "csv"]`). Empty means all files.
    pub extensions: Vec<String>,
    pub multiple: bool,
    pub default_dir: Option<PathBuf>,
}

impl FilePickOptions {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn with_extensions<I, S>(mut self, exts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extensions = exts.into_iter().map(Into::into).collect();
        self
    }

    pub fn multiple(mut self, allow: bool) -> Self {
        self.multiple = allow;
        self
    }

    pub fn with_default_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.default_dir = dir;
        self
    }
}

/// Result returned by [`PlatformBridge::pick_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickedFile {
    /// Desktop path on local disk (avoids loading multi-GB SQL/backup files into RAM).
    LocalPath(PathBuf),
    /// Browser-picked file bytes read via the File API.
    Bytes { file_name: String, bytes: Vec<u8> },
}

impl From<PickedFile> for crate::FileSource {
    fn from(value: PickedFile) -> Self {
        match value {
            PickedFile::LocalPath(p) => Self::LocalPath(p),
            PickedFile::Bytes { file_name, bytes } => Self::Bytes { file_name, bytes },
        }
    }
}

/// Target destination for query/table exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportTarget {
    LocalFile(PathBuf),
    BrowserDownload { suggested_name: String },
}

/// Outcome returned by [`PlatformBridge::save_bytes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    SavedToPath(PathBuf),
    TriggeredBrowserDownload { file_name: String },
    Cancelled,
}

/// Platform-specific bridge implemented by Desktop (`DesktopPlatformBridge`) and Web (`WebPlatformBridge`).
pub trait PlatformBridge: MaybeSend + MaybeSync + 'static {
    fn capabilities(&self) -> PlatformCapabilities;

    /// System/browser preferred BCP-47 locale tags in priority order (e.g. `["zh-CN", "en-US"]`).
    fn system_locales(&self) -> Vec<String>;

    fn pick_file(&self, opts: FilePickOptions) -> ClientFuture<'static, ZqlResult<Option<PickedFile>>>;

    fn pick_directory(&self, title: &str) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>>;

    fn save_bytes(
        &self,
        suggested_name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> ClientFuture<'static, ZqlResult<SaveOutcome>>;

    fn choose_export_target(
        &self,
        suggested_name: &str,
    ) -> ClientFuture<'static, ZqlResult<Option<ExportTarget>>>;

    fn open_url(&self, url: &str);

    fn reveal_path(&self, path: &str);

    fn open_with_system(&self, path: &str);

    fn read_clipboard_text(&self) -> ClientFuture<'static, ZqlResult<Option<String>>>;

    fn write_clipboard_text(&self, text: String);

    /// Safely read up to `max_bytes` from a local regular file (desktop capability).
    /// Web and no-op hosts return HTTP 501 by default.
    fn read_file_bytes(
        &self,
        _path: PathBuf,
        _max_bytes: u64,
    ) -> ClientFuture<'static, ZqlResult<Vec<u8>>> {
        crate::box_client_future(async {
            Err(zql_core::ZqlError::new(
                501,
                zql_core::ErrorCode::BadRequest,
                crate::http::i18n::ClientMsg::LocalFileReadUnsupported.text(),
            ))
        })
    }

    /// Best-effort synchronous preferences flush hook invoked on desktop graceful exit.
    fn flush_preferences_sync(&self, _prefs: &UserPreferences) -> ZqlResult<()> {
        Ok(())
    }
}
