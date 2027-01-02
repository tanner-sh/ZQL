//! ZQL 跨端共享 GPUI 工作台根壳 Crate（同时零告警编译至桌面原生与 `wasm32-unknown-unknown`）。
//!
//! 职责边界：
//! - 组合 `zql-ui-shell`、`zql-ui-sql`、`zql-ui-table`、`zql-ui-mgmt` 四大业务 UI Crate；
//! - 提供跨端全离线矢量图标资产源 [`ZqlAssets`]、极薄宿主回调协议 [`WorkbenchHostHooks`]、
//!   跨端全局快捷键兜底 [`register_global_workbench_actions`]、Web 登录门控 [`LoginGateView`]
//!   以及核心工作台根视图 [`WorkbenchRootView`]；
//! - 绝不直接依赖 `tokio`、`zql-store`、`zql-engine`、`zql-ops` 或 `zql-server`，全部后端操作
//!   均通过 `zql-client::{WorkbenchClient, PlatformBridge}` 与宿主钩子解耦。

#![allow(clippy::result_large_err)]

pub mod assets;
pub mod global_shortcuts;
pub mod hooks;
pub mod i18n;
pub mod login_view;
pub mod workbench;

pub use assets::ZqlAssets;
pub use global_shortcuts::register_global_workbench_actions;
pub use hooks::{NoopHostHooks, WorkbenchHostHooks};
pub use login_view::LoginGateView;
pub use workbench::WorkbenchRootView;

pub use gpui_kit;
pub use zql_client;
pub use zql_core;
pub use zql_ui_mgmt;
pub use zql_ui_shell;
pub use zql_ui_sql;
pub use zql_ui_table;
