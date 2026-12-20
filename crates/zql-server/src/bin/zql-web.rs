//! 独立 Web 部署服务端 `zql-web`：
//! - 默认以 `ServerMode::Web` + `AuthMode::Local` 启动 Web 工作台与 REST/MCP 服务；
//! - 支持首次启动自动初始化本地管理员、启动僵尸任务恢复、30 秒周期调度循环与优雅停机；
//! - 提供 `zql-web crypto-key adopt` 离线主密钥接管子命令。

use clap::{Args, Parser, Subcommand};
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;
use zql_core::{ZqlError, ZqlResult};
use zql_ops::AppServices;
use zql_server::{
    AuthMode, ServerMode, ZqlServer, ZqlServerConfig, ZqlServerOptions,
    bootstrap_initial_admin_from_env, spawn_web_scheduler,
};
use zql_store::{AppHome, adopt_master_key};

#[derive(Parser, Debug)]
#[command(
    name = "zql-web",
    version,
    about = "ZQL 独立 Web 服务端与离线密钥治理工具"
)]
struct Cli {
    /// 监听主机地址（默认读 ZQL_SERVER_HOST 或 127.0.0.1）
    #[arg(long)]
    host: Option<String>,

    /// 监听端口（默认读 ZQL_SERVER_PORT 或 8080）
    #[arg(long)]
    port: Option<u16>,

    /// ZQL 数据目录（默认读 ZQL_HOME）
    #[arg(long)]
    home: Option<PathBuf>,

    /// 自定义静态前端目录（默认读 ZQL_WEB_STATIC_DIR）
    #[arg(long)]
    static_dir: Option<PathBuf>,

    /// 启动时写入 cli-endpoint.json（独立 Web 模式默认关闭）
    #[arg(long, default_value_t = false)]
    write_cli_endpoint: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// 启动独立 Web 服务端（默认命令）
    Serve(ServeArgs),
    /// 主密钥离线运维命令
    CryptoKey {
        #[command(subcommand)]
        action: CryptoKeyAction,
    },
}

#[derive(Args, Debug)]
struct ServeArgs {
    /// 覆盖监听主机地址
    #[arg(long)]
    host: Option<String>,
    /// 覆盖监听端口
    #[arg(long)]
    port: Option<u16>,
    /// 覆盖 ZQL 数据目录
    #[arg(long)]
    home: Option<PathBuf>,
    /// 覆盖自定义静态前端目录
    #[arg(long)]
    static_dir: Option<PathBuf>,
    /// 启动时写入 cli-endpoint.json
    #[arg(long)]
    write_cli_endpoint: bool,
}

#[derive(Subcommand, Debug)]
enum CryptoKeyAction {
    /// 接管并验证外部主密钥，写入本地密钥文件与系统钥匙串
    Adopt(CryptoKeyAdoptArgs),
}

#[derive(Args, Debug)]
struct CryptoKeyAdoptArgs {
    /// 直接传入主密钥材料（生产环境建议优先使用 --key-env 或 stdin）
    #[arg(long)]
    key: Option<String>,

    /// 从指定环境变量读取主密钥材料（例如 ZQL_MASTER_KEY）
    #[arg(long)]
    key_env: Option<String>,

    /// 目标密钥文件路径（默认 <ZQL_HOME>/secrets/zql-master.key）
    #[arg(long)]
    key_file: Option<PathBuf>,

    /// 指定 ZQL 数据目录（默认读 ZQL_HOME）
    #[arg(long)]
    home: Option<PathBuf>,

    /// 跳过现有数据库密文解密验证
    #[arg(long, default_value_t = false)]
    no_verify: bool,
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
        std::env::var(&env_name).map_err(|_| {
            ZqlError::bad_request(format!("环境变量 `{env_name}` 未设置或不可读取。"))
        })?
    } else {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| ZqlError::bad_request(format!("从标准输入读取主密钥失败：{e}")))?;
        buf
    };

    let trimmed = material.trim();
    if trimmed.is_empty() {
        return Err(ZqlError::bad_request(
            "主密钥不能为空，请通过 --key、--key-env 或标准输入提供。",
        ));
    }

    let home = resolve_home(args.home)?;
    let report = adopt_master_key(&home, trimmed, args.key_file.as_deref(), !args.no_verify)?;
    let out = serde_json::to_string_pretty(&report)
        .map_err(|e| ZqlError::internal(format!("序列化主密钥接管结果失败：{e}")))?;
    println!("{out}");
    Ok(())
}

async fn run_serve(
    host: String,
    port: u16,
    home_override: Option<PathBuf>,
    static_dir: Option<PathBuf>,
    write_cli_endpoint: bool,
) -> ZqlResult<()> {
    let ip: IpAddr = host.trim().parse().map_err(|_| {
        ZqlError::bad_request(format!(
            "无效的监听地址「{host}」，请使用 IPv4/IPv6 地址（如 0.0.0.0 或 127.0.0.1）。"
        ))
    })?;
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
                    "启动恢复完成：已回收中断后台任务"
                );
            }
        }
        Err(err) => {
            tracing::error!(
                target: "zql_web",
                error = %err,
                "启动恢复中断任务失败"
            );
            return Err(err);
        }
    }

    // 3. 启动 30 秒周期后台调度循环
    let scheduler_cancel = CancellationToken::new();
    let scheduler_handle = spawn_web_scheduler(services.clone(), scheduler_cancel.clone());

    // 4. 启动独立 Web HTTP + MCP 服务（ServerMode::Web + AuthMode::Local）
    let options = ZqlServerOptions {
        config: ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            write_cli_endpoint,
        },
        static_dir,
        ..Default::default()
    };
    let server_handle = ZqlServer::start_with_options(services.clone(), bind_addr, options).await?;

    tracing::info!(
        target: "zql_web",
        addr = %server_handle.addr(),
        url = %server_handle.base_url(),
        home = %home.root().display(),
        "ZQL 独立 Web 服务端已启动"
    );

    // 5. 等待 SIGINT / SIGTERM 优雅停机
    wait_for_shutdown_signal().await;
    tracing::info!(target: "zql_web", "收到停机信号，正在优雅关闭调度器与 HTTP/SSE 服务...");

    scheduler_cancel.cancel();
    server_handle.shutdown().await;
    let _ = scheduler_handle.await;

    tracing::info!(target: "zql_web", "ZQL 独立 Web 服务端已安全退出");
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

    let cli = Cli::parse();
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
    let env_static_dir = || {
        std::env::var("ZQL_WEB_STATIC_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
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
                args.static_dir.or(cli.static_dir).or_else(env_static_dir),
                args.write_cli_endpoint || cli.write_cli_endpoint,
            )
            .await
        }
        None => {
            run_serve(
                cli.host.unwrap_or_else(env_host),
                cli.port.unwrap_or_else(env_port),
                cli.home,
                cli.static_dir.or_else(env_static_dir),
                cli.write_cli_endpoint,
            )
            .await
        }
    };

    if let Err(err) = result {
        eprintln!("[{}] {}", err.code.as_str(), err.message);
        std::process::exit(1);
    }
}
