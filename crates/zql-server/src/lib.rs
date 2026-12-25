//! Embedded Axum HTTP loopback server and standalone `zql-web` server exposing
//! `/mcp` (Streamable HTTP with all 20 tools), `/api/*` REST endpoints, and static Web UI.

pub mod api;
pub mod auth;
pub mod i18n;
pub mod lifecycle;
pub mod mcp;
pub mod scheduler;
pub mod security;
pub mod web_static;

pub use auth::{AuthMode, ServerMode, ServerState};
pub use lifecycle::{CliEndpointFile, EndpointFileGuard, SERVER_VERSION};
pub use mcp::mcp_tool_definitions;
pub use scheduler::{
    WebScheduleSweep, bootstrap_initial_admin, bootstrap_initial_admin_from_env,
    spawn_web_scheduler, sweep_due_schedules,
};
pub use security::{
    LoginRateLimiter, RequestAuditContext, TrustedProxies, append_audit_with_context,
    build_cors_layer, current_audit_context,
};
pub use zql_core;
pub use zql_engine;
pub use zql_ops;
pub use zql_store;

use axum::{Router, middleware};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower_http::trace::TraceLayer;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_ops::AppServices;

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

/// Extended server options for standalone `zql-web` deployments and security customization.
#[derive(Clone)]
pub struct ZqlServerOptions {
    pub config: ZqlServerConfig,
    pub static_dir: Option<PathBuf>,
    pub cors_allowed_origins: Option<Vec<String>>,
    pub trusted_proxies: Option<TrustedProxies>,
    pub cookie_secure: Option<bool>,
    pub sse_max_duration: Option<Duration>,
    pub login_limiter: Option<Arc<LoginRateLimiter>>,
    pub default_locale: Option<zql_core::i18n::Locale>,
}

impl From<ZqlServerConfig> for ZqlServerOptions {
    fn from(config: ZqlServerConfig) -> Self {
        Self {
            config,
            static_dir: None,
            cors_allowed_origins: None,
            trusted_proxies: None,
            cookie_secure: None,
            sse_max_duration: None,
            login_limiter: None,
            default_locale: None,
        }
    }
}

impl Default for ZqlServerOptions {
    fn default() -> Self {
        Self::from(ZqlServerConfig::default())
    }
}

/// Build the unified Axum router combining `/api/*`, `/mcp`, security middleware, and optional Web UI.
pub fn build_router(state: ServerState) -> Router {
    let cors_origins = security::cors_origins_from_env();
    match build_router_with_cors(state.clone(), &cors_origins) {
        Ok(router) => router,
        Err(err) => {
            tracing::error!(
                target: "zql_server",
                error = %err,
                "Invalid CORS configuration; falling back to same-origin default policy"
            );
            build_router_with_cors(state, &[]).expect("same-origin default CORS is always valid")
        }
    }
}

/// Build the unified Axum router with explicit validated CORS origins.
pub fn build_router_with_cors(
    state: ServerState,
    cors_allowed_origins: &[String],
) -> ZqlResult<Router> {
    let cors = security::build_cors_layer(state.mode, state.auth_mode, cors_allowed_origins)?;

    let mut router = Router::new()
        .merge(api::api_router())
        .merge(mcp::mcp_router());

    if state.mode == ServerMode::Web {
        router = router.fallback(web_static::web_static_fallback);
    }

    Ok(router
        .layer(middleware::from_fn_with_state(
            state.clone(),
            i18n::locale_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security::audit_context_middleware,
        ))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state))
}

/// Running server handle providing bound port, base URL, and graceful shutdown + `cli-endpoint.json` cleanup.
pub struct ServerHandle {
    addr: SocketAddr,
    base_url: String,
    shutdown_token: CancellationToken,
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

    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown_token.clone()
    }

    /// Gracefully stop the HTTP server, close active SSE streams, and remove `cli-endpoint.json`.
    pub async fn shutdown(mut self) {
        self.shutdown_token.cancel();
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
        self.shutdown_token.cancel();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.endpoint_guard.cleanup();
    }
}

/// Embedded & standalone Axum HTTP + MCP server entrypoint.
pub struct ZqlServer;

/// Architecture alias matching `docs/architecture.md` §5.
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
        Self::start_with_options(services, bind_addr, ZqlServerOptions::from(config)).await
    }

    /// Start the HTTP + MCP server with full deployment, CORS, proxy, cookie, and static UI options.
    pub async fn start_with_options(
        services: Arc<AppServices>,
        bind_addr: SocketAddr,
        options: ZqlServerOptions,
    ) -> ZqlResult<ServerHandle> {
        let cors_origins = options
            .cors_allowed_origins
            .unwrap_or_else(security::cors_origins_from_env);
        let config = options.config;

        let mut state = ServerState::new(services.clone(), config.mode, config.auth_mode);
        if let Some(dir) = options.static_dir {
            state.static_dir = Some(dir);
        }
        if let Some(proxies) = options.trusted_proxies {
            state.trusted_proxies = Arc::new(proxies);
        }
        if let Some(secure) = options.cookie_secure {
            state.cookie_secure = secure;
        }
        if let Some(sse_dur) = options.sse_max_duration {
            state.sse_max_duration = sse_dur;
        }
        if let Some(limiter) = options.login_limiter {
            state.login_limiter = limiter;
        }
        if let Some(locale) = options.default_locale {
            state.default_locale = Some(locale);
        }

        // Validate CORS & build router before binding listener so bad config fails cleanly
        let router = build_router_with_cors(state.clone(), &cors_origins)?;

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

        let shutdown_token = state.shutdown_token.clone();
        let sessions_for_prune = state.sessions.clone();
        let prune_cancel = shutdown_token.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(300));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = prune_cancel.cancelled() => break,
                    _ = interval.tick() => {
                        let _ = sessions_for_prune.prune_expired();
                    }
                }
            }
        });

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let server_cancel = shutdown_token.clone();

        let join_handle = tokio::spawn(async move {
            let make_svc = router.into_make_service_with_connect_info::<SocketAddr>();
            let server = axum::serve(listener, make_svc).with_graceful_shutdown(async move {
                tokio::select! {
                    _ = shutdown_rx => {}
                    _ = server_cancel.cancelled() => {}
                }
            });
            if let Err(err) = server.await {
                tracing::error!(target: "zql_server", "HTTP server exited with error: {err}");
            }
        });

        let host_for_url = if local_addr.ip().is_unspecified() {
            "127.0.0.1".to_string()
        } else {
            local_addr.ip().to_string()
        };
        let base_url = if local_addr.is_ipv6() && !local_addr.ip().is_unspecified() {
            format!("http://[{host_for_url}]:{port}")
        } else {
            format!("http://{host_for_url}:{port}")
        };

        Ok(ServerHandle {
            addr: local_addr,
            base_url,
            shutdown_token,
            shutdown_tx: Some(shutdown_tx),
            join_handle: Some(join_handle),
            endpoint_guard,
        })
    }
}
