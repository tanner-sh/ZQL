//! 托盘菜单在原生主线程创建，事件交回 GPUI，退出仍经过工作台确认。
use crate::menus::{CheckUpdates, InstallZqlCli, OpenDataDir, OpenLogsDir, QuitApp};
use gpui_kit::{App, Window};
use std::sync::Arc;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

fn icon() -> Result<Icon, tray_icon::BadIcon> {
    let mut pixels = vec![0u8; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let dx = (x as f64 - 15.5) / 12.5;
            let edge = (1.0 - dx * dx).max(0.0).sqrt() * 4.5;
            let y_pos = y as f64;
            let rim = [7.0, 14.0, 21.0]
                .iter()
                .any(|base| (y_pos - base - edge).abs() < 1.15);
            if dx.abs() <= 1.0 && y_pos >= 7.0 - edge && y_pos <= 22.0 + edge && !rim {
                let i = 4 * (y * 32 + x);
                let color = if cfg!(target_os = "macos") {
                    [0, 0, 0, 255]
                } else {
                    [36, 139, 216, 255]
                };
                pixels[i..i + 4].copy_from_slice(&color);
            }
        }
    }
    Icon::from_rgba(pixels, 32, 32)
}

fn create(address: &str) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let item = |id: &str, label: &str| MenuItem::with_id(id, label, true, None);
    let status = format!("MCP · {address}/mcp");
    let menu = Menu::with_items(&[
        &item("show", "显示 ZQL"),
        &MenuItem::new(&status, false, None),
        &PredefinedMenuItem::separator(),
        &item("home", "打开数据目录"),
        &item("logs", "打开日志目录"),
        &item("cli", "安装 zql CLI"),
        &item("check", "检查更新…"),
        &PredefinedMenuItem::separator(),
        &item("quit", "退出 ZQL"),
    ])?;
    let builder = TrayIconBuilder::new();
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon()?);
    #[cfg(target_os = "windows")]
    let builder = builder.with_icon(icon()?);
    Ok(builder
        .with_tooltip(format!("ZQL · {status}"))
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(cfg!(target_os = "macos"))
        .build()?)
}

pub fn install(window: &Window, cx: &mut App, address: &str) -> bool {
    let tray = match create(address) {
        Ok(tray) => tray,
        Err(error) => {
            tracing::warn!("系统托盘创建失败：{error}");
            return false;
        }
    };
    let (send, mut events) = tokio::sync::mpsc::channel::<String>(32);
    let menu_send = send.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = menu_send.try_send(e.id.0);
    })));
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = send.try_send("show".to_string());
        }
    }));
    window
        .spawn(cx, async move |cx| {
            let _tray = tray;
            while let Some(id) = events.recv().await {
                if cx
                    .update(|window, cx| {
                        cx.activate(true);
                        window.activate_window();
                        match id.as_str() {
                            "quit" => window.dispatch_action(Box::new(QuitApp), cx),
                            "logs" => window.dispatch_action(Box::new(OpenLogsDir), cx),
                            "home" => window.dispatch_action(Box::new(OpenDataDir), cx),
                            "cli" => window.dispatch_action(Box::new(InstallZqlCli), cx),
                            "check" => window.dispatch_action(Box::new(CheckUpdates), cx),
                            _ => {}
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    true
}
