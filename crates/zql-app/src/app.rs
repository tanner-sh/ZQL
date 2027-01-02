use crate::i18n::{self, AppMsg};
use crate::menus::{
    AboutZql, CheckUpdates, CloseWindow, HideApp, HideOtherApps, InstallZqlCli, MinimizeWindow,
    NewCommandWindow, OpenAuditMgmt, OpenBackupsMgmt, OpenConnectionsMgmt, OpenDataDir,
    OpenDataSearchMgmt, OpenDiagnosticsMgmt, OpenLogsDir, OpenMcpMgmt, OpenMigrationMgmt,
    OpenSchemaDiffMgmt, QuitApp, ShowAllApps, ZoomWindow, install_zql_cli_for,
    open_directory_in_os_for, parse_management_section, register_app_keybindings, sync_menus,
};
use crate::runtime::{DesktopRuntime, DesktopShutdownHandle};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, Styled as _, TaskExt as _, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowOptions, component::TitleBar, div, point, px, size,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Runtime;
use zql_client::{FilePickOptions, PickedFile, box_client_future};
use zql_client_local::{DesktopPlatformBridge, DesktopPlatformHooks, LocalWorkbenchClient};
use zql_core::i18n::Locale;
use zql_core::{ManagementSection, StatusKind, WorkspaceStatus, ZqlError, ZqlResult};
use zql_store::{AppHome, PreferencesStore, UserPreferences};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, SettingsSection, TRAFFIC_LIGHT_X, TRAFFIC_LIGHT_Y, ThemeMode,
    register_keybindings_with_overrides, sync_gpui_theme_with_source,
};
use zql_ui_workbench::{
    WorkbenchHostHooks, WorkbenchRootView, ZqlAssets, register_global_workbench_actions,
};

pub const WINDOW_DEFAULT_WIDTH: f32 = 1440.0;
pub const WINDOW_DEFAULT_HEIGHT: f32 = 920.0;
pub const WINDOW_MIN_WIDTH: f32 = 1040.0;
pub const WINDOW_MIN_HEIGHT: f32 = 700.0;

/// Parse an optional `WxH` window size override from `ZQL_WINDOW_SIZE` (e.g. `1080x760`).
pub fn parse_window_size_override(raw: &str) -> Option<(f32, f32)> {
    let trimmed = raw.trim();
    let (w_str, h_str) = trimmed
        .split_once('x')
        .or_else(|| trimmed.split_once('X'))?;
    let w = w_str.trim().parse::<f32>().ok()?;
    let h = h_str.trim().parse::<f32>().ok()?;
    if !w.is_finite() || !h.is_finite() || w < 640.0 || h < 480.0 || w > 7680.0 || h > 4320.0 {
        return None;
    }
    Some((w, h))
}

/// Determine whether automatic startup update check should run (P2-9):
/// must be enabled by user preference `auto_check_updates`, not in automated quit smoke mode,
/// and not in debug builds.
pub(crate) fn should_auto_check_updates_on_startup(
    auto_check_updates: bool,
    quit_after_ms: Option<u64>,
    is_debug: bool,
) -> bool {
    auto_check_updates && quit_after_ms.is_none() && !is_debug
}

/// Native desktop host hook bridge for [`WorkbenchRootView`]: handles OS menus, system tray,
/// local folder reveal, `zql` CLI symlink install, desktop auto-updates, and graceful shutdown.
struct DesktopHostHooks {
    home: AppHome,
    tokio_rt: Arc<Runtime>,
    shutdown_handle: DesktopShutdownHandle,
    root_weak: Arc<Mutex<Option<WeakEntity<WorkbenchRootView>>>>,
    tray_available: AtomicBool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tray_handle: Mutex<Option<crate::tray::TrayHandle>>,
    update_download_cancel: Mutex<Option<tokio_util::sync::CancellationToken>>,
}

impl DesktopHostHooks {
    fn new(
        home: AppHome,
        tokio_rt: Arc<Runtime>,
        shutdown_handle: DesktopShutdownHandle,
    ) -> Self {
        Self {
            home,
            tokio_rt,
            shutdown_handle,
            root_weak: Arc::new(Mutex::new(None)),
            tray_available: AtomicBool::new(false),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            tray_handle: Mutex::new(None),
            update_download_cancel: Mutex::new(None),
        }
    }

    fn set_root(&self, weak: WeakEntity<WorkbenchRootView>) {
        *self.root_weak.lock().unwrap_or_else(|e| e.into_inner()) = Some(weak);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn set_tray(&self, handle: Option<crate::tray::TrayHandle>) {
        self.tray_available
            .store(handle.is_some(), Ordering::SeqCst);
        *self.tray_handle.lock().unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// 异步在系统文件管理器中打开目录（迁出 GPUI 主线程，防止 Linux/Windows 同步阻塞 UI，P2-2）。
    fn open_dir_in_os_async(
        &self,
        dir: PathBuf,
        source_msg: AppMsg,
        app_state: Entity<AppState>,
        cx: &mut App,
    ) {
        let locale = app_state.read(cx).locale();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |cx| {
            let outcome = rt
                .spawn_blocking(move || open_directory_in_os_for(&dir, locale))
                .await;
            let err_opt = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err),
                Err(join_err) => Some(i18n::format_task_error(join_err, locale)),
            };
            if let Some(err) = err_opt {
                app_state.update(cx, |s, cx| {
                    s.push_error(source_msg.get(locale), None, err, cx);
                });
            }
        })
        .detach();
    }

    fn install_cli_action(&self, app_state: Entity<AppState>, cx: &mut App) {
        let locale = app_state.read(cx).locale();
        match install_zql_cli_for(locale) {
            Ok(msg) => {
                app_state.update(cx, |s, cx| {
                    s.set_status(
                        WorkspaceStatus {
                            kind: StatusKind::Success,
                            text: msg,
                            detail: None,
                        },
                        cx,
                    );
                });
            }
            Err(err) => {
                app_state.update(cx, |s, cx| {
                    s.push_error(AppMsg::MenuInstallZqlCli.get(locale), None, err, cx);
                });
            }
        }
    }

    fn apply_macos_replace_and_quit(
        &self,
        app_state: Entity<AppState>,
        release: zql_ui_shell::UpdateReleaseInfo,
        installer_path: PathBuf,
        expected_sha256: String,
        cx: &mut App,
    ) {
        let locale = app_state.read(cx).locale();
        app_state.update(cx, |s, cx| {
            s.set_app_update(
                zql_ui_shell::AppUpdateState::Installing {
                    release: release.clone(),
                },
                cx,
            );
        });
        let rt = self.tokio_rt.clone();
        let shutdown_handle = self.shutdown_handle.clone();
        let root_weak = self.root_weak.clone();
        cx.spawn(async move |cx| {
            let result = rt
                .spawn_blocking(move || {
                    crate::updates::stage_and_spawn_macos_app_replace(
                        &installer_path,
                        &expected_sha256,
                        locale,
                    )
                })
                .await
                .unwrap_or_else(|_| Err(AppMsg::UpdateExtractFailed.get(locale).to_string()));
            cx.update(|cx| match result {
                Ok(()) => {
                    let weak_opt = root_weak.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(weak) = weak_opt {
                        let _ = weak.update(cx, |root, cx| root.prepare_for_confirmed_quit(cx));
                    } else {
                        app_state.read(cx).flush_sql_session();
                        shutdown_handle.shutdown();
                    }
                    cx.quit();
                }
                Err(err) => {
                    app_state.update(cx, |s, cx| {
                        s.set_app_update(
                            zql_ui_shell::AppUpdateState::Error {
                                message: err,
                                release: Some(release),
                            },
                            cx,
                        );
                    });
                }
            });
        })
        .detach();
    }
}

impl WorkbenchHostHooks for DesktopHostHooks {
    fn sync_native_menus(&self, locale: Locale, cx: &mut App) {
        sync_menus(locale, cx);
    }

    fn sync_tray_locale(&self, locale: Locale) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(ref tray) = *self.tray_handle.lock().unwrap_or_else(|e| e.into_inner()) {
            tray.set_locale(locale);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = locale;
    }

    fn tray_available(&self) -> bool {
        self.tray_available.load(Ordering::SeqCst)
    }

    fn on_open_data_dir(&self, app_state: Entity<AppState>, cx: &mut App) {
        self.open_dir_in_os_async(
            self.home.root().to_path_buf(),
            AppMsg::MenuOpenDataDir,
            app_state,
            cx,
        );
    }

    fn on_open_logs_dir(&self, app_state: Entity<AppState>, cx: &mut App) {
        self.open_dir_in_os_async(self.home.logs_dir(), AppMsg::MenuOpenLogsDir, app_state, cx);
    }

    fn on_install_cli(&self, app_state: Entity<AppState>, cx: &mut App) {
        self.install_cli_action(app_state, cx);
    }

    fn on_check_updates(
        &self,
        manual: bool,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let auto_check = if manual {
            true
        } else {
            app_state.read(cx).auto_check_updates
        };
        crate::updates::check_updates_into_state(
            app_state,
            self.tokio_rt.clone(),
            manual,
            auto_check,
            window,
            cx,
        );
    }

    fn on_download_update(
        &self,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(prev) = self
            .update_download_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            prev.cancel();
        }
        let token = tokio_util::sync::CancellationToken::new();
        *self
            .update_download_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(token.clone());
        let updates_dir = self.home.root().join("updates");
        crate::updates::start_download_update(
            app_state,
            updates_dir,
            self.tokio_rt.clone(),
            token,
            window,
            cx,
        );
    }

    fn on_cancel_update_download(&self) {
        if let Some(token) = self
            .update_download_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            token.cancel();
        }
    }

    fn on_install_update(
        &self,
        app_state: Entity<AppState>,
        quit_reasons: Vec<String>,
        cx: &mut App,
    ) {
        let (locale, state_snapshot) = {
            let st = app_state.read(cx);
            (st.locale(), st.app_update.clone())
        };
        let zql_ui_shell::AppUpdateState::ReadyToInstall {
            release,
            installer_path,
            verified_sha256,
            can_auto_replace,
        } = state_snapshot
        else {
            return;
        };

        if !can_auto_replace {
            match crate::updates::open_downloaded_installer(&installer_path, locale) {
                Ok(()) => {
                    app_state.update(cx, |s, cx| {
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Success,
                                text: AppMsg::UpdateInstallerOpened.get(locale).to_string(),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
                Err(err) => {
                    app_state.update(cx, |s, cx| {
                        s.set_app_update(
                            zql_ui_shell::AppUpdateState::Error {
                                message: err,
                                release: Some(release),
                            },
                            cx,
                        );
                    });
                }
            }
            return;
        }

        let Some(expected_sha256) = verified_sha256 else {
            app_state.update(cx, |s, cx| {
                s.set_app_update(
                    zql_ui_shell::AppUpdateState::Error {
                        message: AppMsg::UpdateChecksumMissing.get(locale).to_string(),
                        release: Some(release),
                    },
                    cx,
                );
            });
            return;
        };

        if quit_reasons.is_empty() {
            self.apply_macos_replace_and_quit(
                app_state,
                release,
                installer_path,
                expected_sha256,
                cx,
            );
            return;
        }
        if app_state.read(cx).pending_confirmation.is_some() {
            return;
        }
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: AppMsg::UpdateInstallConfirmTitle.get(locale).to_string(),
            description: zql_ui_workbench::i18n::format_quit_confirm_description(
                &quit_reasons,
                locale,
            ),
            confirm_label: AppMsg::UpdateInstallConfirmAction.get(locale).to_string(),
            danger: true,
        };
        let (tx, rx) = zql_ui_shell::confirmation_oneshot::channel();
        app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));

        let rt = self.tokio_rt.clone();
        let shutdown_handle = self.shutdown_handle.clone();
        let root_weak = self.root_weak.clone();
        cx.spawn(async move |cx| {
            if let Ok(Some(_)) = rx.await {
                cx.update(|cx| {
                    let cur_locale = app_state.read(cx).locale();
                    app_state.update(cx, |s, cx| {
                        s.set_app_update(
                            zql_ui_shell::AppUpdateState::Installing {
                                release: release.clone(),
                            },
                            cx,
                        );
                    });
                    let rt2 = rt.clone();
                    let shutdown2 = shutdown_handle.clone();
                    let root_weak2 = root_weak.clone();
                    let app_state2 = app_state.clone();
                    let release2 = release.clone();
                    cx.spawn(async move |cx| {
                        let result = rt2
                            .spawn_blocking(move || {
                                crate::updates::stage_and_spawn_macos_app_replace(
                                    &installer_path,
                                    &expected_sha256,
                                    cur_locale,
                                )
                            })
                            .await
                            .unwrap_or_else(|_| {
                                Err(AppMsg::UpdateExtractFailed.get(cur_locale).to_string())
                            });
                        cx.update(|cx| match result {
                            Ok(()) => {
                                let weak_opt =
                                    root_weak2.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                if let Some(weak) = weak_opt {
                                    let _ = weak.update(cx, |root, cx| {
                                        root.prepare_for_confirmed_quit(cx);
                                    });
                                } else {
                                    app_state2.read(cx).flush_sql_session();
                                    shutdown2.shutdown();
                                }
                                cx.quit();
                            }
                            Err(err) => {
                                app_state2.update(cx, |s, cx| {
                                    s.set_app_update(
                                        zql_ui_shell::AppUpdateState::Error {
                                            message: err,
                                            release: Some(release2),
                                        },
                                        cx,
                                    );
                                });
                            }
                        });
                    })
                    .detach();
                });
            }
        })
        .detach();
    }

    fn on_request_hide_or_minimize(&self, window: Option<&mut Window>, cx: &mut App) -> bool {
        if !self.tray_available() {
            return false;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = window;
            cx.hide();
            true
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = cx;
            if let Some(w) = window {
                w.minimize_window();
                true
            } else {
                false
            }
        }
    }

    fn on_shutdown_confirmed(&self) {
        self.shutdown_handle.shutdown();
    }
}

/// Thin native desktop wrapper around the shared [`WorkbenchRootView`]: mounts desktop-exclusive
/// OS menu actions (`zql_app::*`) without leaking any native-only action types into `zql-ui-workbench`.
struct DesktopWorkbenchHost {
    app_state: Entity<AppState>,
    workbench: Entity<WorkbenchRootView>,
    hooks: Arc<DesktopHostHooks>,
}

impl Focusable for DesktopWorkbenchHost {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.workbench.focus_handle(cx)
    }
}

impl DesktopWorkbenchHost {
    fn new(
        app_state: Entity<AppState>,
        workbench: Entity<WorkbenchRootView>,
        hooks: Arc<DesktopHostHooks>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Apply optional ZQL_OPEN_MGMT=<section> override (for automated visual checks)
        if let Ok(raw) = std::env::var("ZQL_OPEN_MGMT")
            && let Some(section) = parse_management_section(&raw)
        {
            app_state.update(cx, |s, cx| {
                s.open_management(section, cx);
                s.sync_management_sidebar();
            });
        }
        crate::visual_script::spawn_from_env(app_state.clone(), cx);

        Self {
            app_state,
            workbench,
            hooks,
        }
    }
}

impl Render for DesktopWorkbenchHost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("zql-desktop-host")
            .size_full()
            .on_action(cx.listener(|this, _: &NewCommandWindow, _, cx| {
                this.workbench
                    .update(cx, |wb, cx| wb.open_new_command_window_action(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.workbench
                    .update(cx, |wb, cx| wb.request_close_window_or_hide(Some(window), cx));
            }))
            .on_action(cx.listener(|_, _: &HideApp, _, cx| {
                cx.hide();
            }))
            .on_action(cx.listener(|_, _: &HideOtherApps, _, cx| {
                cx.hide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &ShowAllApps, _, cx| {
                cx.unhide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &ZoomWindow, window, _| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|this, _: &AboutZql, _, cx| {
                if this.workbench.read(cx).has_blocking_overlay(cx) {
                    return;
                }
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(Some(SettingsSection::About), cx);
                });
            }))
            .on_action(cx.listener(|this, _: &CheckUpdates, window, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(Some(SettingsSection::About), cx);
                });
                this.hooks
                    .on_check_updates(true, this.app_state.clone(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDataDir, _, cx| {
                this.hooks.on_open_data_dir(this.app_state.clone(), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenLogsDir, _, cx| {
                this.hooks.on_open_logs_dir(this.app_state.clone(), cx);
            }))
            .on_action(cx.listener(|this, _: &InstallZqlCli, _, cx| {
                this.hooks.on_install_cli(this.app_state.clone(), cx);
            }))
            .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                if this.workbench.update(cx, |wb, cx| wb.request_quit(cx)) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenConnectionsMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Connections, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenDataSearchMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::DataSearch, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenBackupsMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Backups, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenDiagnosticsMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Sessions, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSchemaDiffMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::SchemaDiff, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenMigrationMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::SchemaExport, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenMcpMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.open_management(ManagementSection::Mcp, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenAuditMgmt, _, cx| {
                if !this.workbench.read(cx).has_blocking_overlay(cx) {
                    this.app_state
                        .update(cx, |s, cx| s.open_management(ManagementSection::Audit, cx));
                }
            }))
            .child(self.workbench.clone())
    }
}

enum DesktopPlatformRequest {
    PickFile {
        opts: FilePickOptions,
        reply: tokio::sync::oneshot::Sender<ZqlResult<Option<PickedFile>>>,
    },
    PickDirectory {
        title: String,
        reply: tokio::sync::oneshot::Sender<ZqlResult<Option<PathBuf>>>,
    },
    ChooseSavePath {
        suggested_name: String,
        reply: tokio::sync::oneshot::Sender<ZqlResult<Option<PathBuf>>>,
    },
    ReadClipboard {
        reply: tokio::sync::oneshot::Sender<ZqlResult<Option<String>>>,
    },
    WriteClipboard(String),
}

fn desktop_fallback_export_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home {
        let downloads = home.join("Downloads");
        if downloads.is_dir() {
            return downloads;
        }
        return home;
    }
    std::env::temp_dir()
}

/// Wire GPUI's native file/directory/save dialogs and system clipboard into
/// [`DesktopPlatformHooks`] via a lock-free foreground dispatcher channel so every desktop UI
/// panel can safely invoke [`zql_client::PlatformBridge`] from either GPUI or Tokio tasks without
/// blocking or deadlocking the main UI thread.
pub(crate) fn install_desktop_platform_hooks(
    app_state_slot: Arc<Mutex<Option<WeakEntity<AppState>>>>,
    cx: &mut App,
) -> DesktopPlatformHooks {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<DesktopPlatformRequest>();

    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(req) = rx.recv().await {
            let slot = app_state_slot.clone();
            cx.update(|cx: &mut App| match req {
                DesktopPlatformRequest::PickFile { opts, reply } => {
                    let prompt = (!opts.title.trim().is_empty()).then(|| SharedString::from(opts.title));
                    let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: opts.multiple,
                        prompt,
                    });
                    cx.spawn(async move |_| {
                        let result = match prompt_rx.await {
                            Ok(Ok(Some(paths))) => {
                                Ok(paths.into_iter().next().map(PickedFile::LocalPath))
                            }
                            Ok(Ok(None)) | Err(_) => Ok(None),
                            Ok(Err(err)) => Err(ZqlError::internal(err.to_string())),
                        };
                        let _ = reply.send(result);
                    })
                    .detach();
                }
                DesktopPlatformRequest::PickDirectory { title, reply } => {
                    let prompt = (!title.trim().is_empty()).then(|| SharedString::from(title));
                    let prompt_rx = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt,
                    });
                    cx.spawn(async move |_| {
                        let result = match prompt_rx.await {
                            Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                            Ok(Ok(None)) | Err(_) => Ok(None),
                            Ok(Err(err)) => Err(ZqlError::internal(err.to_string())),
                        };
                        let _ = reply.send(result);
                    })
                    .detach();
                }
                DesktopPlatformRequest::ChooseSavePath {
                    suggested_name,
                    reply,
                } => {
                    let default_dir = slot
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .and_then(|weak| weak.read_with(cx, |s, _| s.default_export_dir()).ok())
                        .unwrap_or_else(desktop_fallback_export_dir);
                    let suggested =
                        (!suggested_name.trim().is_empty()).then_some(suggested_name.as_str());
                    let prompt_rx = cx.prompt_for_new_path(&default_dir, suggested);
                    cx.spawn(async move |_| {
                        let result = match prompt_rx.await {
                            Ok(Ok(path_opt)) => Ok(path_opt),
                            Err(_) => Ok(None),
                            Ok(Err(err)) => Err(ZqlError::internal(err.to_string())),
                        };
                        let _ = reply.send(result);
                    })
                    .detach();
                }
                DesktopPlatformRequest::ReadClipboard { reply } => {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    let _ = reply.send(Ok(text));
                }
                DesktopPlatformRequest::WriteClipboard(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            });
        }
    })
    .detach();

    let tx_pick_file = tx.clone();
    let tx_pick_dir = tx.clone();
    let tx_save_path = tx.clone();
    let tx_read_clip = tx.clone();
    let tx_write_clip = tx;

    DesktopPlatformHooks {
        pick_file: Some(Arc::new(move |opts: FilePickOptions| {
            let tx = tx_pick_file.clone();
            box_client_future(async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send(DesktopPlatformRequest::PickFile {
                    opts,
                    reply: reply_tx,
                })
                .map_err(|_| ZqlError::internal("Desktop platform dispatcher closed"))?;
                reply_rx
                    .await
                    .map_err(|_| ZqlError::internal("Desktop file dialog cancelled unexpectedly"))?
            })
        })),
        pick_directory: Some(Arc::new(move |title: String| {
            let tx = tx_pick_dir.clone();
            box_client_future(async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send(DesktopPlatformRequest::PickDirectory {
                    title,
                    reply: reply_tx,
                })
                .map_err(|_| ZqlError::internal("Desktop platform dispatcher closed"))?;
                reply_rx.await.map_err(|_| {
                    ZqlError::internal("Desktop directory dialog cancelled unexpectedly")
                })?
            })
        })),
        choose_save_path: Some(Arc::new(move |suggested_name: String| {
            let tx = tx_save_path.clone();
            box_client_future(async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send(DesktopPlatformRequest::ChooseSavePath {
                    suggested_name,
                    reply: reply_tx,
                })
                .map_err(|_| ZqlError::internal("Desktop platform dispatcher closed"))?;
                reply_rx
                    .await
                    .map_err(|_| ZqlError::internal("Desktop save dialog cancelled unexpectedly"))?
            })
        })),
        read_clipboard: Some(Arc::new(move || {
            let tx = tx_read_clip.clone();
            box_client_future(async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send(DesktopPlatformRequest::ReadClipboard { reply: reply_tx })
                    .map_err(|_| ZqlError::internal("Desktop platform dispatcher closed"))?;
                reply_rx
                    .await
                    .map_err(|_| ZqlError::internal("Desktop clipboard read failed"))?
            })
        })),
        write_clipboard: Some(Arc::new(move |text: String| {
            let _ = tx_write_clip.send(DesktopPlatformRequest::WriteClipboard(text));
        })),
    }
}

/// Launch the native GPUI desktop application bound to `runtime`.
pub fn run_desktop_app(runtime: DesktopRuntime, preloaded_prefs: Option<UserPreferences>) {
    // Enter the shared Tokio runtime on the GPUI main thread so local client operations
    // share the exact same runtime handle.
    let _rt_guard = runtime.tokio_rt.enter();

    let home = runtime.home.clone();
    let services = runtime.services.clone();
    let tokio_rt = runtime.tokio_rt.clone();
    let shutdown_handle = runtime.shutdown_handle();
    let prefs_path = runtime.home.preferences_path();
    let server_base_url = runtime.server_base_url.clone();

    let quit_after_ms = std::env::var("ZQL_QUIT_AFTER_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0);

    let theme_override = std::env::var("ZQL_THEME")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .and_then(|v| match v.as_str() {
            "light" => Some(ThemeMode::Light),
            "dark" => Some(ThemeMode::Dark),
            _ => None,
        });

    let window_size_override = std::env::var("ZQL_WINDOW_SIZE")
        .ok()
        .and_then(|v| parse_window_size_override(&v));

    gpui_kit::application()
        .with_assets(ZqlAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);

            let prefs_store = PreferencesStore::new(prefs_path.clone());
            let (loaded_prefs, prefs_load_ok) = match preloaded_prefs {
                Some(prefs) => (Some(prefs), true),
                None => match prefs_store.load() {
                    Ok(prefs) => (Some(prefs), true),
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            "preferences.json could not be loaded; keeping read-only fallback for this session"
                        );
                        (None, false)
                    }
                },
            };
            let shutdown_for_mcp = shutdown_handle.clone();
            let client = Arc::new(
                LocalWorkbenchClient::with_handle(services.clone(), tokio_rt.handle().clone())
                    .with_preferences_store(prefs_store.clone())
                    .with_on_mcp_disabled(Arc::new(move || {
                        shutdown_for_mcp.invalidate_mcp_sessions();
                    })),
            );
            let app_state_slot: Arc<Mutex<Option<WeakEntity<AppState>>>> =
                Arc::new(Mutex::new(None));
            let platform_hooks = install_desktop_platform_hooks(app_state_slot.clone(), cx);
            let platform = Arc::new(
                DesktopPlatformBridge::new()
                    .with_preferences_store(prefs_store)
                    .with_hooks(platform_hooks),
            );
            let mut initial_state = AppState::new_with_prefs_status(
                client,
                platform,
                loaded_prefs,
                true,
                prefs_load_ok,
            );
            if let Some(mode) = theme_override {
                initial_state.theme_mode = mode;
                initial_state.theme_follow_system = false;
            }
            // Display local CLI / MCP loopback URL in status bar trailing slot
            initial_state.trailing_status = Some(format!("MCP/CLI: {server_base_url}"));

            // Bind app-level and shell-level shortcuts BEFORE building OS menus so every
            // native NSMenuItem picks up its effective key equivalent (⌘Q, ⌘W, ⌘,, ⌘H, ⌘M…).
            let initial_locale = initial_state.locale();
            register_app_keybindings(cx);
            register_keybindings_with_overrides(&initial_state.custom_shortcuts, cx);
            sync_menus(initial_locale, cx);
            sync_gpui_theme_with_source(
                initial_state.theme_mode,
                initial_state.theme_follow_system,
                initial_state.editor_font_family.as_deref(),
                initial_state.editor_font_size,
                cx,
            );

            let app_state = cx.new(|cx| {
                initial_state.attach_preferences_autosave(cx);
                initial_state
            });
            *app_state_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(app_state.downgrade());
            let root_slot: Rc<RefCell<Option<WeakEntity<WorkbenchRootView>>>> =
                Rc::new(RefCell::new(None));

            // Shared cross-platform global workbench shortcut fallbacks
            register_global_workbench_actions(root_slot.clone(), cx);

            // Desktop-only OS window / hide / quit global fallbacks
            {
                let slot = root_slot.clone();
                cx.on_action(move |_: &CloseWindow, cx: &mut App| {
                    if let Some(weak) = slot.borrow().as_ref() {
                        if let Some(win) = cx.active_window() {
                            let _ = win.update(cx, |_, window, cx| {
                                let _ = weak.update(cx, |root, cx| {
                                    root.request_close_window_or_hide(Some(window), cx);
                                });
                            });
                        } else {
                            let _ = weak.update(cx, |root, cx| {
                                root.request_close_window_or_hide(None, cx);
                            });
                        }
                    }
                });
            }
            cx.on_action(move |_: &HideApp, cx: &mut App| {
                cx.hide();
            });
            cx.on_action(move |_: &HideOtherApps, cx: &mut App| {
                cx.hide_other_apps();
            });
            cx.on_action(move |_: &ShowAllApps, cx: &mut App| {
                cx.unhide_other_apps();
            });
            cx.on_action(move |_: &MinimizeWindow, cx: &mut App| {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, _| window.minimize_window());
                }
            });
            cx.on_action(move |_: &ZoomWindow, cx: &mut App| {
                if let Some(win) = cx.active_window() {
                    let _ = win.update(cx, |_, window, _| window.zoom_window());
                }
            });

            // Global Cmd/Ctrl+Q fallback routing through WorkbenchRootView's Quit Guard
            {
                let slot = root_slot.clone();
                let shutdown = shutdown_handle.clone();
                cx.on_action(move |_: &QuitApp, cx: &mut App| {
                    let allow = slot
                        .borrow()
                        .as_ref()
                        .and_then(|weak| weak.update(cx, |root, cx| root.request_quit(cx)).ok())
                        .unwrap_or_else(|| {
                            shutdown.shutdown();
                            true
                        });
                    if allow {
                        cx.quit();
                    } else {
                        // Ensure the quit-confirmation dialog is visible even if the window was hidden.
                        cx.activate(true);
                        if let Some(win) = cx.windows().into_iter().next() {
                            let _ = win.update(cx, |_, window, _| window.activate_window());
                        }
                    }
                });
            }

            let (win_w, win_h) =
                window_size_override.unwrap_or((WINDOW_DEFAULT_WIDTH, WINDOW_DEFAULT_HEIGHT));
            let min_w = WINDOW_MIN_WIDTH.min(win_w);
            let min_h = WINDOW_MIN_HEIGHT.min(win_h);
            let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_w), px(min_h))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ZQL".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(TRAFFIC_LIGHT_X), px(TRAFFIC_LIGHT_Y))),
                }),
                ..TitleBar::window_options()
            };

            let hooks = Arc::new(DesktopHostHooks::new(
                home.clone(),
                tokio_rt.clone(),
                shutdown_handle.clone(),
            ));
            let rt_for_win = tokio_rt.clone();
            let shutdown_for_win = shutdown_handle.clone();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let url_for_win = server_base_url.clone();
            let slot_for_win = root_slot.clone();

            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let hooks_dyn: Arc<dyn WorkbenchHostHooks> = hooks.clone();
                let workbench = cx.new(|cx| {
                    WorkbenchRootView::new(app_state.clone(), hooks_dyn, window, cx)
                });
                let root_weak = workbench.downgrade();
                *slot_for_win.borrow_mut() = Some(root_weak.clone());
                hooks.set_root(root_weak.clone());

                let host = cx.new(|cx| {
                    DesktopWorkbenchHost::new(
                        app_state.clone(),
                        workbench.clone(),
                        hooks.clone(),
                        cx,
                    )
                });

                let focus = host.read(cx).focus_handle(cx);
                window.focus(&focus, cx);

                let auto_check_updates = app_state.read(cx).auto_check_updates;
                let has_visual_script = std::env::var("ZQL_VISUAL_SCRIPT")
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty());
                if !has_visual_script
                    && should_auto_check_updates_on_startup(
                        auto_check_updates,
                        quit_after_ms,
                        cfg!(debug_assertions),
                    )
                {
                    crate::updates::check_updates_into_state(
                        app_state.clone(),
                        rt_for_win.clone(),
                        false,
                        auto_check_updates,
                        window,
                        cx,
                    );
                }

                // 将系统托盘图标 CPU 超采样光栅化与菜单注册延后至首窗口构建之后，不阻塞冷启动首帧呈现。
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if std::env::var("ZQL_TRAY").as_deref() != Ok("0") {
                    let app_state_tray = app_state.clone();
                    let url_for_tray = url_for_win.clone();
                    let hooks_for_tray = hooks.clone();
                    window.defer(cx, move |window, cx| {
                        let tray_locale = app_state_tray.read(cx).locale();
                        let tray_handle =
                            crate::tray::install(window, cx, &url_for_tray, tray_locale);
                        hooks_for_tray.set_tray(tray_handle);
                    });
                }

                let shutdown_for_close = shutdown_for_win.clone();
                window.on_window_should_close(cx, move |_window, cx| {
                    let tray_available = root_weak
                        .read_with(cx, |root, _| root.tray_available())
                        .unwrap_or(false);
                    if tray_available {
                        app_state.read(cx).flush_sql_session();
                        #[cfg(target_os = "macos")]
                        cx.hide();
                        #[cfg(not(target_os = "macos"))]
                        _window.minimize_window();
                        return false;
                    }
                    let should_close = root_weak
                        .update(cx, |root, cx| root.request_quit(cx))
                        .unwrap_or_else(|_| {
                            shutdown_for_close.shutdown();
                            true
                        });
                    if should_close {
                        cx.quit();
                    }
                    should_close
                });

                host
            })
            .detach_and_log_err(cx);

            // Optional automated smoke-test auto-quit timer (`ZQL_QUIT_AFTER_MS`)
            if let Some(ms) = quit_after_ms {
                let shutdown_for_timer = shutdown_handle.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(ms))
                        .await;
                    shutdown_for_timer.shutdown();
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }

            cx.activate(true);
        });

    runtime.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_window_size_override_accepts_valid_wxh() {
        assert_eq!(
            parse_window_size_override("1080x760"),
            Some((1080.0, 760.0))
        );
        assert_eq!(
            parse_window_size_override(" 1180X740 "),
            Some((1180.0, 740.0))
        );
        assert_eq!(
            parse_window_size_override("1440x920"),
            Some((1440.0, 920.0))
        );
    }

    #[test]
    fn parse_window_size_override_rejects_invalid_values() {
        assert_eq!(parse_window_size_override(""), None);
        assert_eq!(parse_window_size_override("1080"), None);
        assert_eq!(parse_window_size_override("300x200"), None);
        assert_eq!(parse_window_size_override("abcx760"), None);
        assert_eq!(parse_window_size_override("-1080x760"), None);
    }

    #[test]
    fn startup_update_check_respects_auto_check_updates_preference() {
        assert!(!should_auto_check_updates_on_startup(false, None, false));
        assert!(should_auto_check_updates_on_startup(true, None, false));
        assert!(!should_auto_check_updates_on_startup(
            true,
            Some(500),
            false
        ));
        assert!(!should_auto_check_updates_on_startup(true, None, true));
        assert!(!should_auto_check_updates_on_startup(
            false,
            Some(500),
            true
        ));
    }

    #[test]
    fn desktop_host_source_guards_enforce_nonblocking_os_open_and_startup_update_pref() {
        let app = include_str!("app.rs");
        let app_prod = &app[..app.find("#[cfg(test)]").unwrap_or(app.len())];
        let menus = include_str!("menus.rs");
        let menus_prod = &menus[..menus.find("#[cfg(test)]").unwrap_or(menus.len())];

        // P2-2: menus.rs uses non-blocking spawn (never .status()), desktop host uses async helper
        assert!(menus_prod.contains(".spawn()"));
        assert!(!menus_prod.contains(".status()"));
        assert!(app_prod.contains("open_dir_in_os_async"));

        // P2-9: startup update check respects auto_check_updates
        assert!(app_prod.contains("auto_check_updates"));

        // Shared workbench wiring, native dialog/clipboard hooks, and MCP session invalidation
        assert!(app_prod.contains("register_global_workbench_actions"));
        assert!(app_prod.contains("WorkbenchRootView::new"));
        assert!(app_prod.contains("install_desktop_platform_hooks"));
        assert!(app_prod.contains(".with_hooks(platform_hooks)"));
        assert!(app_prod.contains(".with_on_mcp_disabled("));
    }

    #[gpui_kit::test]
    async fn desktop_platform_hooks_wire_all_dialogs_and_clipboard_without_501(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use zql_client::PlatformBridge as _;

        let slot: Arc<Mutex<Option<WeakEntity<AppState>>>> = Arc::new(Mutex::new(None));
        let hooks = cx.update(|cx| install_desktop_platform_hooks(slot, cx));
        assert!(hooks.pick_file.is_some());
        assert!(hooks.pick_directory.is_some());
        assert!(hooks.choose_save_path.is_some());
        assert!(hooks.read_clipboard.is_some());
        assert!(hooks.write_clipboard.is_some());

        let bridge = DesktopPlatformBridge::new().with_hooks(hooks);
        bridge.write_clipboard_text("zql-desktop-clipboard-ok".into());
        let read_back = bridge
            .read_clipboard_text()
            .await
            .expect("clipboard hook must not return 501");
        assert_eq!(read_back.as_deref(), Some("zql-desktop-clipboard-ok"));
    }
}
