use std::sync::Arc;
use zql_native_agent::dm_backend::DmAgentBackend;
use zql_native_agent::server::run_stdio_server;

#[tokio::main]
async fn main() {
    let backend = Arc::new(DmAgentBackend::new());
    if let Err(err) = run_stdio_server(backend).await {
        eprintln!("[zql-agent-dm] stdio server error: {err}");
        std::process::exit(1);
    }
}
