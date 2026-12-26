//! 托盘菜单在原生主线程创建，事件交回 GPUI，退出仍经过工作台确认。
use crate::i18n::{self, AppMsg};
use crate::menus::{CheckUpdates, InstallZqlCli, OpenDataDir, OpenLogsDir, QuitApp};
use gpui_kit::{App, Window};
use std::sync::Arc;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use zql_core::i18n::Locale;

const TRAY_ICON_SIZE: usize = 44;

enum TraySignal {
    MenuAction(String),
    RefreshLocale(Locale),
}

/// Thread-safe handle allowing `WorkbenchRootView` to request live tray menu & tooltip rebuilds
/// on the GPUI main thread whenever the UI language changes.
#[derive(Clone)]
pub struct TrayHandle {
    tx: tokio::sync::mpsc::UnboundedSender<TraySignal>,
}

impl TrayHandle {
    pub fn set_locale(&self, locale: Locale) {
        let _ = self.tx.send(TraySignal::RefreshLocale(locale));
    }
}

/// 射线法判断点 `(px, py)` 是否落在闭合多边形内。
fn point_in_polygon(px: f64, py: f64, poly: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersects = ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// 判断点是否落在圆角矩形内部。
fn point_in_rounded_rect(px: f64, py: f64, x: f64, y: f64, w: f64, h: f64, r: f64) -> bool {
    if px < x || px > x + w || py < y || py > y + h {
        return false;
    }
    if px < x + r && py < y + r {
        (px - (x + r)).hypot(py - (y + r)) <= r
    } else if px > x + w - r && py < y + r {
        (px - (x + w - r)).hypot(py - (y + r)) <= r
    } else if px < x + r && py > y + h - r {
        (px - (x + r)).hypot(py - (y + h - r)) <= r
    } else if px > x + w - r && py > y + h - r {
        (px - (x + w - r)).hypot(py - (y + h - r)) <= r
    } else {
        true
    }
}

/// 构建与 `assets/icons/zql-tray.svg` 一致的几何 Z 多边形顶点（归一化至 32×32 坐标系）。
fn build_z_badge_poly() -> [(f64, f64); 10] {
    let (x0, y0, x1, y1) = (18.7_f64, 18.3_f64, 26.3_f64, 25.9_f64);
    let rh = 1.85_f64;
    let width = x1 - x0;
    let dy_mid = (y1 - rh) - (y0 + rh);
    let target_perp = rh * 0.96;
    let (mut lo, mut hi) = (rh, width * 0.65);
    for _ in 0..40 {
        let mid = (lo + hi) * 0.5;
        let perp = mid * dy_mid / (width - mid).hypot(dy_mid);
        if perp < target_perp {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let hw = (lo + hi) * 0.5;
    [
        (x0, y0),
        (x1, y0),
        (x1, y0 + rh),
        (x0 + hw, y1 - rh),
        (x1, y1 - rh),
        (x1, y1),
        (x0, y1),
        (x0, y1 - rh),
        (x1 - hw, y0 + rh),
        (x0, y0 + rh),
    ]
}

/// 生成 44×44（2× Retina @ 22pt）4×4 超采样抗锯齿「三层数据库圆柱 + Z 徽章」托盘 RGBA。
///
/// 几何与 `assets/icons/zql-tray.svg` 完全同源：
/// - macOS：原生单色模板图（系统自动适配浅/深菜单栏）。
/// - Windows：品牌双色（钴蓝 `#2769D3` 数据库圆柱 + 曜石 `#10254D` 徽章底 + 镂空白色 `Z`）。
fn render_db_z_tray_rgba(is_macos_template: bool) -> Vec<u8> {
    let size = TRAY_ICON_SIZE;
    let scale = 32.0 / (size as f64);
    let z_poly = build_z_badge_poly();

    // 数据库圆柱参数（32×32 基准坐标）
    let (cx, rx, ry) = (13.5_f64, 9.5_f64, 3.3_f64);
    let bands = [
        (8.6_f64, 13.2_f64, 1.0_f64),
        (14.9, 19.5, 0.88),
        (21.2, 25.8, 0.78),
    ];
    // 右下角 Z 徽章及隔离槽参数
    let (bx, by, bw, bh, br) = (16.2_f64, 15.8_f64, 12.6_f64, 12.6_f64, 3.2_f64);
    let gap = 1.5_f64;

    let mut pixels = vec![0u8; size * size * 4];
    const SUB: usize = 4;
    let inv_samples = 1.0 / ((SUB * SUB) as f64);

    for py in 0..size {
        for px in 0..size {
            let mut db_alpha = 0.0_f64;
            let mut badge_hits = 0usize;
            let mut z_cut_hits = 0usize;

            for sy in 0..SUB {
                let uy = (py as f64 + (sy as f64 + 0.5) / (SUB as f64)) * scale;
                for sx in 0..SUB {
                    let ux = (px as f64 + (sx as f64 + 0.5) / (SUB as f64)) * scale;

                    // 1. 右下角 Z 徽章区域优先
                    if point_in_rounded_rect(ux, uy, bx, by, bw, bh, br) {
                        if point_in_polygon(ux, uy, &z_poly) {
                            z_cut_hits += 1;
                        } else {
                            badge_hits += 1;
                        }
                        continue;
                    }
                    // 2. 徽章外圈负空间隔离槽
                    if point_in_rounded_rect(
                        ux,
                        uy,
                        bx - gap,
                        by - gap,
                        bw + gap * 2.0,
                        bh + gap * 2.0,
                        br + 1.0,
                    ) {
                        continue;
                    }
                    // 3. 三层数据库圆柱（顶椭圆 + 三段弧带）
                    let dx = (ux - cx) / rx;
                    if dx.abs() <= 1.0 {
                        let dy_top = (uy - 7.4) / ry;
                        if dx * dx + dy_top * dy_top <= 1.0 {
                            db_alpha += 1.0;
                            continue;
                        }
                        let arc = (1.0 - dx * dx).max(0.0).sqrt() * ry;
                        for &(y_top, y_bot, opacity) in &bands {
                            if uy >= y_top + arc && uy <= y_bot + arc {
                                db_alpha += opacity;
                                break;
                            }
                        }
                    }
                }
            }

            let db_cov = db_alpha * inv_samples;
            let badge_cov = badge_hits as f64 * inv_samples;
            let z_cov = z_cut_hits as f64 * inv_samples;

            if db_cov <= 0.0 && badge_cov <= 0.0 && z_cov <= 0.0 {
                continue;
            }

            let i = 4 * (py * size + px);
            if is_macos_template {
                // macOS 模板图：Z 内部保持透明镂空，圆柱与徽章框用黑色 alpha 渲染
                let alpha = ((db_cov + badge_cov).clamp(0.0, 1.0) * 255.0).round() as u8;
                pixels[i..i + 4].copy_from_slice(&[0, 0, 0, alpha]);
            } else {
                // Windows 彩色托盘：圆柱 #2769D3，徽章底 #10254D，Z 字母 #FFFFFF
                let total = (db_cov + badge_cov + z_cov).clamp(0.0, 1.0);
                let r = (39.0 * db_cov + 16.0 * badge_cov + 255.0 * z_cov) / total;
                let g = (105.0 * db_cov + 37.0 * badge_cov + 255.0 * z_cov) / total;
                let b = (211.0 * db_cov + 77.0 * badge_cov + 255.0 * z_cov) / total;
                pixels[i..i + 4].copy_from_slice(&[
                    r.round() as u8,
                    g.round() as u8,
                    b.round() as u8,
                    (total * 255.0).round() as u8,
                ]);
            }
        }
    }

    pixels
}

fn icon() -> Result<Icon, tray_icon::BadIcon> {
    let pixels = render_db_z_tray_rgba(cfg!(target_os = "macos"));
    Icon::from_rgba(pixels, TRAY_ICON_SIZE as u32, TRAY_ICON_SIZE as u32)
}

#[allow(dead_code)]
fn tray_menu_labels(locale: Locale) -> [(&'static str, &'static str); 6] {
    [
        ("show", AppMsg::TrayShowZql.get(locale)),
        ("home", AppMsg::MenuOpenDataDir.get(locale)),
        ("logs", AppMsg::MenuOpenLogsDir.get(locale)),
        ("cli", AppMsg::MenuInstallZqlCli.get(locale)),
        ("check", AppMsg::MenuCheckUpdates.get(locale)),
        ("quit", AppMsg::MenuQuitZql.get(locale)),
    ]
}

#[allow(dead_code)]
fn build_menu(address: &str, locale: Locale) -> Result<Menu, Box<dyn std::error::Error>> {
    let item = |id: &str, label: &str| MenuItem::with_id(id, label, true, None);
    let status = i18n::format_tray_mcp_status(address, locale);
    let menu = Menu::with_items(&[
        &item("show", AppMsg::TrayShowZql.get(locale)),
        &MenuItem::new(&status, false, None),
        &PredefinedMenuItem::separator(),
        &item("home", AppMsg::MenuOpenDataDir.get(locale)),
        &item("logs", AppMsg::MenuOpenLogsDir.get(locale)),
        &item("cli", AppMsg::MenuInstallZqlCli.get(locale)),
        &item("check", AppMsg::MenuCheckUpdates.get(locale)),
        &PredefinedMenuItem::separator(),
        &item("quit", AppMsg::MenuQuitZql.get(locale)),
    ])?;
    Ok(menu)
}

#[allow(dead_code)]
fn apply_locale(tray: &TrayIcon, address: &str, locale: Locale) {
    match build_menu(address, locale) {
        Ok(menu) => tray.set_menu(Some(Box::new(menu))),
        Err(error) => {
            tracing::warn!(target: "zql_app", %error, "Failed to rebuild system tray menu");
        }
    }
    let tooltip = i18n::format_tray_tooltip(address, locale);
    if let Err(error) = tray.set_tooltip(Some(tooltip)) {
        tracing::warn!(target: "zql_app", %error, "Failed to update system tray tooltip");
    }
}

#[allow(dead_code)]
fn create(address: &str, locale: Locale) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = build_menu(address, locale)?;
    let builder = TrayIconBuilder::new();
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon()?);
    #[cfg(target_os = "windows")]
    let builder = builder.with_icon(icon()?);
    Ok(builder
        .with_tooltip(i18n::format_tray_tooltip(address, locale))
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(cfg!(target_os = "macos"))
        .build()?)
}

#[allow(dead_code)]
pub fn install(
    window: &Window,
    cx: &mut App,
    address: &str,
    initial_locale: Locale,
) -> Option<TrayHandle> {
    let tray = match create(address, initial_locale) {
        Ok(tray) => tray,
        Err(error) => {
            tracing::warn!(target: "zql_app", %error, "Failed to create system tray icon");
            return None;
        }
    };
    let (send, mut events) = tokio::sync::mpsc::unbounded_channel::<TraySignal>();
    let handle = TrayHandle { tx: send.clone() };
    let menu_send = send.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = menu_send.send(TraySignal::MenuAction(e.id.0));
    })));
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = send.send(TraySignal::MenuAction("show".to_string()));
        }
    }));
    let address = address.to_string();
    window
        .spawn(cx, async move |cx| {
            // `tray` stays owned on the GPUI foreground (main) thread for its entire lifetime,
            // so `set_menu` and `set_tooltip` always execute safely on the macOS/Windows UI thread.
            let tray = tray;
            while let Some(signal) = events.recv().await {
                match signal {
                    TraySignal::RefreshLocale(locale) => {
                        apply_locale(&tray, &address, locale);
                    }
                    TraySignal::MenuAction(id) => {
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
                }
            }
        })
        .detach();
    Some(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_z_tray_icon_renders_database_and_badge_cleanly() {
        let mac_rgba = render_db_z_tray_rgba(true);
        assert_eq!(mac_rgba.len(), TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4);
        // 四个外角保持完全透明
        assert_eq!(mac_rgba[3], 0);
        // 左上数据库顶盘中心应为不透明
        let db_top_x = (13.5 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        let db_top_y = (7.4 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        assert_eq!(
            mac_rgba[4 * (db_top_y * TRAY_ICON_SIZE + db_top_x) + 3],
            255
        );
        // 右下角 Z 徽章边框区域应为不透明，而 Z 中心斜梁在 macOS 模板模式下镂空为透明
        let badge_edge_x = (17.2 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        let badge_edge_y = (22.0 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        assert_eq!(
            mac_rgba[4 * (badge_edge_y * TRAY_ICON_SIZE + badge_edge_x) + 3],
            255
        );
        let z_center_x = (22.5 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        let z_center_y = (22.1 / 32.0 * TRAY_ICON_SIZE as f64) as usize;
        assert_eq!(
            mac_rgba[4 * (z_center_y * TRAY_ICON_SIZE + z_center_x) + 3],
            0
        );
        // Windows 彩色模式下 Z 中心应为纯白不透明
        let win_rgba = render_db_z_tray_rgba(false);
        let idx = 4 * (z_center_y * TRAY_ICON_SIZE + z_center_x);
        assert_eq!(&win_rgba[idx..idx + 4], &[255, 255, 255, 255]);
        assert!(icon().is_ok());
    }

    #[test]
    fn tray_menu_labels_and_tooltips_are_trilingual_and_english_is_cjk_free() {
        for &loc in Locale::ALL {
            let labels = tray_menu_labels(loc);
            assert_eq!(labels.len(), 6);
            for (id, label) in labels {
                assert!(!id.is_empty());
                assert!(!label.trim().is_empty());
                if loc == Locale::En {
                    assert!(
                        !zql_core::i18n::contains_cjk(label),
                        "English tray label for {id} contains CJK: {label:?}"
                    );
                }
            }
            let tooltip = i18n::format_tray_tooltip("http://127.0.0.1:15173", loc);
            assert!(tooltip.contains("ZQL"));
            assert!(tooltip.contains("/mcp"));
            if loc == Locale::En {
                assert!(!zql_core::i18n::contains_cjk(&tooltip), "{tooltip}");
            }
        }
        assert_ne!(
            i18n::format_tray_tooltip("http://127.0.0.1:15173", Locale::ZhCn),
            i18n::format_tray_tooltip("http://127.0.0.1:15173", Locale::En)
        );
    }
}
