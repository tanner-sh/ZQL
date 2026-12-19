use mdd_cli::run_from_args;

#[tokio::main]
#[allow(deprecated)]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let code = run_from_args(std::env::args_os()).await;
    std::process::exit(code.as_i32());
}
