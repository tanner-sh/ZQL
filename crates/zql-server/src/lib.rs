//! Embedded Axum HTTP loopback server exposing `/mcp` (Streamable HTTP with all 20 tools)
//! and `/api/*` REST endpoints for `zql` CLI and desktop/web clients.

pub mod api;
pub mod auth;
pub mod lifecycle;
pub mod mcp;

pub use auth::{AuthMode, ServerMode, ServerState};
pub use lifecycle::{CliEndpointFile, EndpointFileGuard, SERVER_VERSION};
pub use mcp::mcp_tool_definitions;
pub use zql_core;
pub use zql_engine;
pub use zql_ops;
pub use zql_store;

use axum::Router;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_ops::AppServices;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tower_http::trace::TraceLayer;

/// Configuration options for `ZqlServer::start_with_config`.
#[derive(Clone, Debug)]
pub struct ZqlServerConfig {
    pub mode: ServerMode,
    pub auth_mode: AuthMode,
    pub write_cli_endpoint: bool,
}

impl Default for ZqlServerConfig {
    fn default() -> Self {
        Self {
            mode: ServerMode::Desktop,
            auth_mode: AuthMode::Disabled,
            write_cli_endpoint: true,
        }
    }
}

/// Build the unified Axum router combining `/api/*` and `/mcp`.
pub fn build_router(state: ServerState) -> Router {
    Router::new()
        .merge(api::api_router())
        .merge(mcp::mcp_router())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Running server handle providing bound port, base URL, and graceful shutdown + `cli-endpoint.json` cleanup.
pub struct ServerHandle {
    addr: SocketAddr,
    base_url: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: Option<JoinHandle<()>>,
    endpoint_guard: EndpointFileGuard,
}

impl ServerHandle {
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn endpoint_file_path(&self) -> Option<&Path> {
        self.endpoint_guard.path()
    }

    /// Gracefully stop the HTTP server and remove `<home>/runtime/cli-endpoint.json`.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.await;
        }
        self.endpoint_guard.cleanup();
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.endpoint_guard.cleanup();
    }
}

/// Embedded Axum HTTP + MCP server entrypoint.
pub struct ZqlServer;

/// Architecture alias matching `docs/ARCHITECTURE.md` §1.2.
pub type LocalHttpServer = ZqlServer;

impl ZqlServer {
    /// Start the embedded Desktop HTTP + MCP server bound to `bind_addr` (e.g. `127.0.0.1:15173` or `127.0.0.1:0`),
    /// writing `<home>/runtime/cli-endpoint.json` atomically on startup.
    pub async fn start(services: Arc<AppServices>, bind_addr: SocketAddr) -> ZqlResult<ServerHandle> {
        Self::start_with_config(services, bind_addr, ZqlServerConfig::default()).await
    }

    /// Start the HTTP + MCP server with explicit deployment/authentication mode.
    pub async fn start_with_config(
        services: Arc<AppServices>,
        bind_addr: SocketAddr,
        config: ZqlServerConfig,
    ) -> ZqlResult<ServerHandle> {
        let listener = TcpListener::bind(bind_addr).await.map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to bind HTTP server on {bind_addr}: {e}"),
            )
        })?;
        let local_addr = listener.local_addr().map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to read bound socket address: {e}"),
            )
        })?;

        let port = local_addr.port();
        let endpoint_guard = if config.write_cli_endpoint {
            let ep_path = services.store.home().cli_endpoint_path();
            EndpointFileGuard::write(ep_path, port)?
        } else {
            EndpointFileGuard::noop(port)
        };

        services.store.configure_alerts_from_env();
        let state = ServerState::new(services, config.mode, config.auth_mode);
        let router = build_router(state);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let join_handle = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            if let Err(err) = server.await {
                tracing::error!(target: "zql_server", "HTTP server exited with error: {err}");
            }
        });

        let base_url = format!("http://127.0.0.1:{port}");
        Ok(ServerHandle {
            addr: local_addr,
            base_url,
            shutdown_tx: Some(shutdown_tx),
            join_handle: Some(join_handle),
            endpoint_guard,
        })
    }
}
