//! ZQL WebAssembly GPUI 薄宿主 Crate（`zql-web-app`）。
//!
//! 职责边界：
//! - 仅负责浏览器 `wasm32-unknown-unknown` 宿主装配：`WebPlatform` 单线程初始化（自动
//!   WebGPU / WebGL2 回退 + `CanvasFontFallback::EmojiAndCjk`）、注册静态预加载字体、
//!   注入同源 `HttpWorkbenchClient` + `WebPlatformBridge` + `ZqlAssets` + `NoopHostHooks`、
//!   打开单顶层全视口窗口承载共享 [`zql_ui_workbench::WorkbenchRootView`]，并同步最小只读、
//!   零凭据的 `window.__ZQL_WEB__` 诊断视图；
//! - 原生宿主目标下仅编译跨端纯 Rust 诊断辅助与词典模块，确保全仓 `cargo clippy --workspace
//!   --all-targets -- -D warnings` 与 `cargo test --workspace` 零告警全绿。

#![allow(clippy::result_large_err)]

pub mod i18n;
pub mod telemetry;

#[cfg(target_family = "wasm")]
mod entry;

#[cfg(target_family = "wasm")]
pub use entry::start_zql_web;

/// Default proportional UI font family registered from `assets/fonts/Inter-Regular.ttf`.
pub const WEB_UI_FONT_FAMILY: &str = "Inter";

/// Default monospace SQL/code font family registered from `assets/fonts/FiraMono-Medium.ttf`.
pub const WEB_MONO_FONT_FAMILY: &str = "Fira Mono";
