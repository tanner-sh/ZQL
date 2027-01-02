//! 宿主平台极薄回调协议：让共享工作台 [`crate::WorkbenchRootView`] 在桌面宿主与 Web 宿主间
//! 共享同一套编排逻辑，仅把 OS 原生菜单、系统托盘、本机数据/日志目录、CLI 链接、桌面自更新
//! 与进程退出收敛至极薄的宿主钩子。

use gpui_kit::{App, Entity, Window};
use zql_core::i18n::Locale;
use zql_ui_shell::AppState;

/// 桌面/Web 宿主注入到 [`crate::WorkbenchRootView`] 的平台钩子。
///
/// 默认实现全为无副作用空操作（供 Web 宿主与无头单元测试直接使用 [`NoopHostHooks`]）。
pub trait WorkbenchHostHooks: 'static {
    fn sync_native_menus(&self, _locale: Locale, _cx: &mut App) {}
    fn sync_tray_locale(&self, _locale: Locale) {}
    fn tray_available(&self) -> bool {
        false
    }
    fn on_open_data_dir(&self, _app_state: Entity<AppState>, _cx: &mut App) {}
    fn on_open_logs_dir(&self, _app_state: Entity<AppState>, _cx: &mut App) {}
    fn on_install_cli(&self, _app_state: Entity<AppState>, _cx: &mut App) {}
    fn on_check_updates(
        &self,
        _manual: bool,
        _app_state: Entity<AppState>,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
    fn on_download_update(
        &self,
        _app_state: Entity<AppState>,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
    fn on_cancel_update_download(&self) {}
    fn on_install_update(
        &self,
        _app_state: Entity<AppState>,
        _quit_reasons: Vec<String>,
        _cx: &mut App,
    ) {
    }
    fn on_request_hide_or_minimize(&self, _window: Option<&mut Window>, _cx: &mut App) -> bool {
        false
    }
    fn on_shutdown_confirmed(&self) {}
}

/// Web 端与测试环境使用的默认空实现宿主钩子。
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopHostHooks;

impl WorkbenchHostHooks for NoopHostHooks {}
