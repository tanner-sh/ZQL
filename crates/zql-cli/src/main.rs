use zql_cli::run_from_args;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let code = run_from_args(std::env::args_os()).await;
    std::process::exit(code.as_i32());
}
