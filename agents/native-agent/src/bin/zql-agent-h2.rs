use std::sync::Arc;
use zql_native_agent::h2_backend::H2AgentBackend;
use zql_native_agent::server::run_stdio_server;

#[tokio::main]
async fn main() {
    let backend = Arc::new(H2AgentBackend::new());
    if let Err(err) = run_stdio_server(backend).await {
        eprintln!("[zql-agent-h2] stdio server error: {err}");
        std::process::exit(1);
    }
}
