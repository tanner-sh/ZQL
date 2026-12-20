use std::sync::Arc;
use zql_native_agent::oracle_backend::OracleAgentBackend;
use zql_native_agent::server::run_stdio_server;

#[tokio::main]
async fn main() {
    let backend = Arc::new(OracleAgentBackend::new());
    if let Err(err) = run_stdio_server(backend).await {
        eprintln!("[zql-agent-oracle] stdio server error: {err}");
        std::process::exit(1);
    }
}
