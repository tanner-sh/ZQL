//! 独立 Web 部署服务端 `zql-web`：
//! - 默认以 `ServerMode::Web` + `AuthMode::Local` 启动 Web 工作台与 REST/MCP 服务；
//! - 支持 `--lang` / `ZQL_LANG` 帮助与输出三语（兜底 `en`）；
//! - 支持首次启动自动初始化本地管理员、启动僵尸任务恢复、30 秒周期调度循环与优雅停机；
//! - 提供 `zql-web crypto-key adopt` 离线主密钥接管子命令。

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use std::ffi::OsString;
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;
use zql_core::i18n::{Locale, set_default_locale};
use zql_core::{ZqlError, ZqlResult};
use zql_ops::AppServices;
use zql_server::i18n::web::{
    WebMsg, format_env_var_unreadable, format_invalid_listen_host,
    format_read_master_key_stdin_failed, format_serialize_adopt_report_failed,
    resolve_web_cli_locale,
};
use zql_server::{
    AuthMode, ServerMode, ZqlServer, ZqlServerConfig, ZqlServerOptions,
    bootstrap_initial_admin_from_env, spawn_web_scheduler,
};
use zql_store::{AppHome, adopt_master_key};

#[derive(Parser, Debug)]
#[command(
    name = "zql-web",
    version,
    about = "ZQL standalone Web server and offline key governance tool"
)]
struct Cli {
    /// Listen host address (defaults to ZQL_SERVER_HOST or 127.0.0.1)
    #[arg(long)]
    host: Option<String>,

    /// Listen port (defaults to ZQL_SERVER_PORT or 8080)
    #[arg(long)]
    port: Option<u16>,

    /// ZQL data directory (defaults to ZQL_HOME)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Custom static frontend directory (defaults to ZQL_WEB_STATIC_DIR)
    #[arg(long)]
    static_dir: Option<PathBuf>,

    /// Write cli-endpoint.json on startup (disabled by default in standalone Web mode)
    #[arg(long, default_value_t = false)]
    write_cli_endpoint: bool,

    /// Display language: zh-CN | zh-TW | en | system (defaults to ZQL_LANG, fallback en)
    #[arg(long, global = true, value_name = "LANG")]
    lang: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the standalone Web server (default command)
    Serve(ServeArgs),
    /// Offline master key operations
    CryptoKey {
        #[command(subcommand)]
        action: CryptoKeyAction,
    },
}

#[derive(Args, Debug)]
struct ServeArgs {
    /// Override listen host address
    #[arg(long)]
    host: Option<String>,
    /// Override listen port
    #[arg(long)]
    port: Option<u16>,
    /// Override ZQL data directory
    #[arg(long)]
    home: Option<PathBuf>,
    /// Override custom static frontend directory
    #[arg(long)]
    static_dir: Option<PathBuf>,
    /// Write cli-endpoint.json on startup
    #[arg(long)]
    write_cli_endpoint: bool,
}

#[derive(Subcommand, Debug)]
enum CryptoKeyAction {
    /// Adopt and verify an external master key, saving it to the local key file and system keychain
    Adopt(CryptoKeyAdoptArgs),
}

#[derive(Args, Debug)]
struct CryptoKeyAdoptArgs {
    /// Pass master key material directly (prefer --key-env or stdin in production)
    #[arg(long)]
    key: Option<String>,

    /// Read master key material from an environment variable (e.g. ZQL_MASTER_KEY)
    #[arg(long)]
    key_env: Option<String>,

    /// Target key file path (defaults to <ZQL_HOME>/secrets/zql-master.key)
    #[arg(long)]
    key_file: Option<PathBuf>,

    /// ZQL data directory (defaults to ZQL_HOME)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Skip decryption verification against existing database ciphertexts
    #[arg(long, default_value_t = false)]
    no_verify: bool,
}

fn localized_command(locale: Locale) -> clap::Command {
    Cli::command()
        .about(WebMsg::CliAbout.get(locale))
        .mut_arg("host", |a| a.help(WebMsg::ArgHostHelp.get(locale)))
        .mut_arg("port", |a| a.help(WebMsg::ArgPortHelp.get(locale)))
        .mut_arg("home", |a| a.help(WebMsg::ArgHomeHelp.get(locale)))
        .mut_arg("static_dir", |a| {
            a.help(WebMsg::ArgStaticDirHelp.get(locale))
        })
        .mut_arg("write_cli_endpoint", |a| {
            a.help(WebMsg::ArgWriteCliEndpointHelp.get(locale))
        })
        .mut_arg("lang", |a| a.help(WebMsg::ArgLangHelp.get(locale)))
        .mut_subcommand("serve", |c| {
            c.about(WebMsg::CmdServeAbout.get(locale))
                .mut_arg("host", |a| a.help(WebMsg::ServeArgHostHelp.get(locale)))
                .mut_arg("port", |a| a.help(WebMsg::ServeArgPortHelp.get(locale)))
                .mut_arg("home", |a| a.help(WebMsg::ServeArgHomeHelp.get(locale)))
                .mut_arg("static_dir", |a| {
                    a.help(WebMsg::ServeArgStaticDirHelp.get(locale))
                })
                .mut_arg("write_cli_endpoint", |a| {
                    a.help(WebMsg::ServeArgWriteCliEndpointHelp.get(locale))
                })
        })
        .mut_subcommand("crypto-key", |c| {
            c.about(WebMsg::CmdCryptoKeyAbout.get(locale))
                .mut_subcommand("adopt", |s| {
                    s.about(WebMsg::CmdCryptoKeyAdoptAbout.get(locale))
                        .mut_arg("key", |a| a.help(WebMsg::AdoptArgKeyHelp.get(locale)))
                        .mut_arg("key_env", |a| {
                            a.help(WebMsg::AdoptArgKeyEnvHelp.get(locale))
                        })
                        .mut_arg("key_file", |a| {
                            a.help(WebMsg::AdoptArgKeyFileHelp.get(locale))
                        })
                        .mut_arg("home", |a| a.help(WebMsg::AdoptArgHomeHelp.get(locale)))
                        .mut_arg("no_verify", |a| {
                            a.help(WebMsg::AdoptArgNoVerifyHelp.get(locale))
                        })
                })
        })
}

fn init_tracing() {
    let filter = EnvFilter::try_from_env("ZQL_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| {
            EnvFilter::new("info,zql_web=info,zql_server=info,zql_engine=info,zql_ops=info")
        });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

fn resolve_home(override_home: Option<PathBuf>) -> ZqlResult<AppHome> {
    match override_home {
        Some(dir) => Ok(AppHome::new(dir)),
        None => AppHome::resolve(),
    }
}

fn run_crypto_key_adopt(args: CryptoKeyAdoptArgs) -> ZqlResult<()> {
    let material = if let Some(k) = args.key {
        k
    } else if let Some(env_name) = args.key_env {
        std::env::var(&env_name)
            .map_err(|_| ZqlError::bad_request(format_env_var_unreadable(&env_name)))?
    } else {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| ZqlError::bad_request(format_read_master_key_stdin_failed(e)))?;
        buf
    };

    let trimmed = material.trim();
    if trimmed.is_empty() {
        return Err(ZqlError::bad_request(WebMsg::MasterKeyEmpty.text()));
    }

    let home = resolve_home(args.home)?;
    let report = adopt_master_key(&home, trimmed, args.key_file.as_deref(), !args.no_verify)?;
    let out = serde_json::to_string_pretty(&report)
        .map_err(|e| ZqlError::internal(format_serialize_adopt_report_failed(e)))?;
    println!("{out}");
    Ok(())
}

async fn run_serve(
    host: String,
    port: u16,
    home_override: Option<PathBuf>,
    static_dir: Option<PathBuf>,
    write_cli_endpoint: bool,
    default_locale: Locale,
) -> ZqlResult<()> {
    let ip: IpAddr = host
        .trim()
        .parse()
        .map_err(|_| ZqlError::bad_request(format_invalid_listen_host(&host)))?;
    let bind_addr = SocketAddr::new(ip, port);

    let home = resolve_home(home_override)?;
    home.ensure_dirs()?;

    let services = AppServices::open(home.clone())?;

    // 1. 首次启动自动初始化首位本地管理员（当用户表为空且配置了 ZQL_ADMIN_PASSWORD）
    let _ = bootstrap_initial_admin_from_env(&services.store)?;

    // 2. 启动时自动回收异常重启僵尸任务并清理残留暂存文件
    match services.recover_interrupted_jobs() {
        Ok(report) => {
            if report.total_recovered > 0 {
                tracing::warn!(
                    target: "zql_web",
                    total_recovered = report.total_recovered,
                    "Startup recovery completed: reclaimed interrupted background jobs"
                );
            }
        }
        Err(err) => {
            tracing::error!(
                target: "zql_web",
                error = %err,
                "Failed to recover interrupted jobs on startup"
            );
            return Err(err);
        }
    }

    // 3. 启动 30 秒周期后台调度循环
    let scheduler_cancel = CancellationToken::new();
    let scheduler_handle = spawn_web_scheduler(services.clone(), scheduler_cancel.clone());

    // 4. 启动独立 Web HTTP + MCP 服务（ServerMode::Web + AuthMode::Local）
    let static_dir_label = static_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "embedded".to_string());
    let options = ZqlServerOptions {
        config: ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            write_cli_endpoint,
        },
        static_dir,
        default_locale: Some(default_locale),
        ..Default::default()
    };
    let server_handle = ZqlServer::start_with_options(services.clone(), bind_addr, options).await?;

    tracing::info!(
        target: "zql_web",
        addr = %server_handle.addr(),
        url = %server_handle.base_url(),
        home = %home.root().display(),
        static_dir = %static_dir_label,
        locale = %default_locale.code(),
        "ZQL standalone Web server started"
    );

    // 5. 等待 SIGINT / SIGTERM 优雅停机
    wait_for_shutdown_signal().await;
    tracing::info!(
        target: "zql_web",
        "Shutdown signal received; gracefully stopping scheduler and HTTP/SSE server..."
    );

    scheduler_cancel.cancel();
    server_handle.shutdown().await;
    let _ = scheduler_handle.await;

    tracing::info!(target: "zql_web", "ZQL standalone Web server exited cleanly");
    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main]
async fn main() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let raw_args: Vec<OsString> = std::env::args_os().collect();
    let locale = resolve_web_cli_locale(&raw_args);
    set_default_locale(locale);

    let matches = localized_command(locale).get_matches_from(&raw_args);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    init_tracing();

    let env_host = || {
        std::env::var("ZQL_SERVER_HOST")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "127.0.0.1".to_string())
    };
    let env_port = || {
        std::env::var("ZQL_SERVER_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(8080)
    };

    let result = match cli.command {
        Some(Commands::CryptoKey {
            action: CryptoKeyAction::Adopt(args),
        }) => {
            let mut merged = args;
            if merged.home.is_none() {
                merged.home = cli.home;
            }
            run_crypto_key_adopt(merged)
        }
        Some(Commands::Serve(args)) => {
            run_serve(
                args.host.or(cli.host).unwrap_or_else(env_host),
                args.port.or(cli.port).unwrap_or_else(env_port),
                args.home.or(cli.home),
                zql_server::web_static::resolve_static_dir(args.static_dir.or(cli.static_dir)),
                args.write_cli_endpoint || cli.write_cli_endpoint,
                locale,
            )
            .await
        }
        None => {
            run_serve(
                cli.host.unwrap_or_else(env_host),
                cli.port.unwrap_or_else(env_port),
                cli.home,
                zql_server::web_static::resolve_static_dir(cli.static_dir),
                cli.write_cli_endpoint,
                locale,
            )
            .await
        }
    };

    if let Err(err) = result {
        eprintln!("[{}] {}", err.code.as_str(), err.message);
        std::process::exit(1);
    }
}
