use std::ffi::OsString;
use zql_native_agent::cli::{CliAction, resolve_cli, usage_text};
use zql_native_agent::server::run_stdio_server;

#[tokio::main]
async fn main() {
    let mut raw_args = std::env::args_os();
    let argv0 = raw_args
        .next()
        .map(|s: OsString| s.to_string_lossy().into_owned());
    let rest: Vec<String> = raw_args
        .map(|s: OsString| s.to_string_lossy().into_owned())
        .collect();

    let kind = match resolve_cli(argv0.as_deref(), &rest) {
        Ok(CliAction::Run(kind)) => kind,
        Ok(CliAction::Help) => {
            println!("{}", usage_text());
            return;
        }
        Ok(CliAction::Version) => {
            println!("zql-native-agent {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Err(msg) => {
            eprintln!("[zql-native-agent] {msg}\n\n{}", usage_text());
            std::process::exit(2);
        }
    };

    let backend = kind.build_backend();
    let label = backend.agent_name();
    if let Err(err) = run_stdio_server(backend).await {
        eprintln!("[{label}] stdio server error: {err}");
        std::process::exit(1);
    }
}
