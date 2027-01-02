//! 跨端（原生桌面 + `wasm32-unknown-unknown`）统一客户端与平台能力契约层。
//!
//! 依赖方向严格保持无环：`zql-core` → `zql-dialects` → `zql-client` → `zql-ui-*`。
//! 不依赖 `tokio`、`rusqlite`、`reqwest` 或操作系统本地 I/O，保证 `wasm32-unknown-unknown`
//! 下零告警编译。

pub mod api;
pub mod dto;
pub mod http;
pub mod platform;
pub mod web_platform;

/// 跨端单调时钟原语（桌面复用 `std::time::Instant`，WASM 自动映射至 `performance.now()`）。
pub mod time {
    pub use std::time::Duration;
    pub use web_time::Instant;
}

use futures::Stream;
use std::future::Future;
use std::pin::Pin;

pub use api::{
    AdminApi, AuthApi, ConnectionsApi, EventStreamApi, MetadataApi, OpsApi, PreferencesApi, SqlApi,
    SystemApi, TableDataApi, WorkbenchClient,
};
pub use dto::*;
pub use platform::{
    ExportTarget, FilePickOptions, PickedFile, PlatformBridge, PlatformCapabilities, SaveOutcome,
};
pub use zql_core;
pub use zql_dialects;

#[cfg(not(target_family = "wasm"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_family = "wasm"))]
impl<T: Send + ?Sized> MaybeSend for T {}
#[cfg(target_family = "wasm")]
pub trait MaybeSend {}
#[cfg(target_family = "wasm")]
impl<T: ?Sized> MaybeSend for T {}

#[cfg(not(target_family = "wasm"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_family = "wasm"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
#[cfg(target_family = "wasm")]
pub trait MaybeSync {}
#[cfg(target_family = "wasm")]
impl<T: ?Sized> MaybeSync for T {}

#[cfg(not(target_family = "wasm"))]
pub type ClientFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
#[cfg(target_family = "wasm")]
pub type ClientFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

#[cfg(not(target_family = "wasm"))]
pub type ClientEventStream =
    Pin<Box<dyn Stream<Item = zql_core::BackendEvent> + Send + 'static>>;
#[cfg(target_family = "wasm")]
pub type ClientEventStream = Pin<Box<dyn Stream<Item = zql_core::BackendEvent> + 'static>>;

/// Box an async block into a [`ClientFuture`] matching the current target's `Send` requirement.
#[cfg(not(target_family = "wasm"))]
pub fn box_client_future<'a, F, T>(fut: F) -> ClientFuture<'a, T>
where
    F: Future<Output = T> + Send + 'a,
{
    Box::pin(fut)
}

/// Box an async block into a [`ClientFuture`] on `wasm32` where browser futures are `!Send`.
#[cfg(target_family = "wasm")]
pub fn box_client_future<'a, F, T>(fut: F) -> ClientFuture<'a, T>
where
    F: Future<Output = T> + 'a,
{
    Box::pin(fut)
}

/// Generate a cross-platform UUIDv4 identifier (works on native and `wasm32` via `uuid/js`).
pub fn new_execution_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Format the current UTC timestamp in RFC 3339 (usable on native and `wasm32`).
pub fn utc_now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::AuthMode;

    #[test]
    fn platform_capabilities_presets_and_monotonic_time() {
        let desktop = PlatformCapabilities::desktop();
        assert!(!desktop.is_web);
        assert_eq!(desktop.auth_mode, AuthMode::Disabled);
        assert!(desktop.local_filesystem);
        assert!(desktop.native_file_dialogs);
        assert!(desktop.reveal_in_os);
        assert!(desktop.local_mcp_client_config);
        assert!(desktop.native_window_controls);

        let web = PlatformCapabilities::web(AuthMode::Local);
        assert!(web.is_web);
        assert_eq!(web.auth_mode, AuthMode::Local);
        assert!(!web.local_filesystem);
        assert!(!web.reveal_in_os);
        assert!(!web.local_mcp_client_config);

        let start = time::Instant::now();
        let _elapsed = start.elapsed();
    }

    #[test]
    fn file_pick_options_and_dto_roundtrip() {
        let opts = FilePickOptions::new("Select SQL")
            .with_extensions(["sql", "txt"])
            .multiple(false);
        assert_eq!(opts.title, "Select SQL");
        assert_eq!(opts.extensions, vec!["sql".to_string(), "txt".to_string()]);
        assert!(!opts.multiple);

        let q = ObjectPageQuery {
            schema_name: Some("public".into()),
            object_type: Some("TABLE".into()),
            keyword: Some("ord".into()),
            page: 2,
            page_size: 50,
        };
        let encoded = serde_json::to_string(&q).unwrap();
        let decoded: ObjectPageQuery = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, q);
    }

    #[test]
    fn workbench_client_traits_are_dyn_compatible() {
        fn assert_dyn<T: ?Sized>() {}
        assert_dyn::<dyn WorkbenchClient>();
        assert_dyn::<dyn PlatformBridge>();
        assert_dyn::<dyn AuthApi>();
        assert_dyn::<dyn SystemApi>();
        assert_dyn::<dyn ConnectionsApi>();
        assert_dyn::<dyn MetadataApi>();
        assert_dyn::<dyn SqlApi>();
        assert_dyn::<dyn TableDataApi>();
        assert_dyn::<dyn OpsApi>();
        assert_dyn::<dyn AdminApi>();
        assert_dyn::<dyn PreferencesApi>();
        assert_dyn::<dyn EventStreamApi>();
    }
}
