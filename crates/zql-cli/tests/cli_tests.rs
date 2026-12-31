use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use clap::Parser;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;
use zql_cli::cli::{
    Cli, Command, ConnCommand, MetaCommand, ProfileCommand, ProfileSetArgs, ScriptCommand,
    ScriptEofArg, ScriptOnErrorArg, ScriptTxModeArg, SqlCommand, TxCommand,
};
use zql_cli::cli::{SqlExecArgs, SqlQueryArgs};
use zql_cli::client::{ApiClient, RequestOptions, map_error_response, minor_mismatch};
use zql_cli::commands::api::{
    parse_allowed_method, parse_typed_field_value, validate_relative_api_path,
};
use zql_cli::commands::auth::{
    handle_logout, handle_profile_rm, handle_profile_set, handle_profile_use,
};
use zql_cli::commands::meta::split_object_name;
use zql_cli::commands::sql::{handle_sql_exec, handle_sql_query};
use zql_cli::commands::{
    CommandContext, bind_sql_params, bind_sql_params_for_db, params_to_json_map, parse_sql_params,
    resolve_conn_and_target, resolve_conn_arg,
};
use zql_cli::config::desktop::{
    DesktopRuntimeEndpoint, DiscoveredDesktop, discover_desktop_from_file,
    resolve_desktop_home_with, resolve_desktop_runtime_file_with,
};
use zql_cli::config::instance::{
    TargetOptions, normalize_server_url, resolve_instance_with, same_server_url,
};
use zql_cli::config::profiles::{
    derive_profile_name, expand_header_value, load_profiles, parse_header_spec,
    resolve_profiles_path_with, save_profiles, validate_profile_name,
};
use zql_cli::errors::{CliError, ExitCode};
use zql_cli::format::{
    display_width, format_csv, format_error_output, format_key_value, format_table, format_tabular,
    resolve_output_format,
};
use zql_cli::repl::{
    ReplCommand, ReplState, is_readonly_sql_statement, parse_repl_command, save_history_secure,
    split_shell_args, sql_statement_complete,
};
use zql_cli::types::{
    CliExportFormat, ConnectionDto, InstanceSource, OutputFormat, ProfileBasicAuth, ProfileConfig,
    ProfilesFile, ResolvedInstance, SqlTransactionDto,
};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zql-cli-test-{prefix}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

// ===========================================================================
// 1. CLI Argument Parsing Tests (All Subcommands)
// ===========================================================================

#[test]
fn parse_root_and_repl_subcommand() {
    let bare = Cli::try_parse_from(["zql"]).unwrap();
    assert!(bare.command.is_none());
    assert_eq!(bare.timeout, 60);

    let repl = Cli::try_parse_from([
        "zql",
        "--profile",
        "staging",
        "--format",
        "table",
        "repl",
        "--connection",
        "pg-main",
        "--schema",
        "public",
    ])
    .unwrap();
    assert_eq!(repl.profile.as_deref(), Some("staging"));
    assert_eq!(repl.format.as_deref(), Some("table"));
    match repl.command {
        Some(Command::Repl(args)) => {
            assert_eq!(args.connection.as_deref(), Some("pg-main"));
            assert_eq!(args.schema.as_deref(), Some("public"));
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn parse_status_login_logout_profile() {
    let status = Cli::try_parse_from(["zql", "status", "--format", "json"]).unwrap();
    assert!(matches!(status.command, Some(Command::Status)));
    assert_eq!(status.format.as_deref(), Some("json"));

    let login = Cli::try_parse_from([
        "zql",
        "login",
        "--server",
        "https://db.example.com",
        "--profile",
        "corp",
        "--token-stdin",
    ])
    .unwrap();
    assert_eq!(login.server.as_deref(), Some("https://db.example.com"));
    assert_eq!(login.profile.as_deref(), Some("corp"));
    match login.command {
        Some(Command::Login(args)) => assert!(args.token_stdin),
        other => panic!("unexpected: {other:?}"),
    }

    let logout = Cli::try_parse_from(["zql", "logout", "--profile", "corp"]).unwrap();
    assert!(matches!(logout.command, Some(Command::Logout)));
    assert_eq!(logout.profile.as_deref(), Some("corp"));

    let prof_ls = Cli::try_parse_from(["zql", "profile", "ls"]).unwrap();
    assert!(matches!(
        prof_ls.command,
        Some(Command::Profile {
            action: ProfileCommand::Ls
        })
    ));

    let prof_use = Cli::try_parse_from(["zql", "profile", "use", "local"]).unwrap();
    match prof_use.command {
        Some(Command::Profile {
            action: ProfileCommand::Use { name },
        }) => assert_eq!(name, "local"),
        other => panic!("unexpected: {other:?}"),
    }

    let prof_rm = Cli::try_parse_from(["zql", "profile", "rm", "old"]).unwrap();
    match prof_rm.command {
        Some(Command::Profile {
            action: ProfileCommand::Rm { name },
        }) => assert_eq!(name, "old"),
        other => panic!("unexpected: {other:?}"),
    }

    let prof_set = Cli::try_parse_from([
        "zql",
        "profile",
        "set",
        "corp",
        "--url",
        "https://corp.internal",
        "--header",
        "X-Api-Key=env:GW_KEY",
        "--header",
        "X-Tenant=acme",
        "--ca",
        "/etc/ca.pem",
        "--cert",
        "/etc/client.pem",
        "--key",
        "/etc/client.key",
        "--basic-user",
        "gwuser",
        "--basic-pass-env",
        "GW_PASS",
    ])
    .unwrap();
    match prof_set.command {
        Some(Command::Profile {
            action: ProfileCommand::Set(args),
        }) => {
            assert_eq!(args.name, "corp");
            assert_eq!(args.url.as_deref(), Some("https://corp.internal"));
            assert_eq!(args.headers, vec!["X-Api-Key=env:GW_KEY", "X-Tenant=acme"]);
            assert_eq!(args.ca.as_deref(), Some("/etc/ca.pem"));
            assert_eq!(args.cert.as_deref(), Some("/etc/client.pem"));
            assert_eq!(args.key.as_deref(), Some("/etc/client.key"));
            assert_eq!(args.basic_user.as_deref(), Some("gwuser"));
            assert_eq!(args.basic_pass_env.as_deref(), Some("GW_PASS"));
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn parse_conn_subcommands() {
    assert!(matches!(
        Cli::try_parse_from(["zql", "conn", "ls"]).unwrap().command,
        Some(Command::Conn {
            action: ConnCommand::Ls
        })
    ));
    match Cli::try_parse_from(["zql", "conn", "info", "prod-pg"])
        .unwrap()
        .command
    {
        Some(Command::Conn {
            action: ConnCommand::Info { conn },
        }) => assert_eq!(conn, "prod-pg"),
        other => panic!("unexpected: {other:?}"),
    }
    match Cli::try_parse_from(["zql", "conn", "test", "42"])
        .unwrap()
        .command
    {
        Some(Command::Conn {
            action: ConnCommand::Test { conn },
        }) => assert_eq!(conn, "42"),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn parse_sql_query_exec_explain_tx_script() {
    // sql query with --connection, --param, --page, --size, --confirm-prod
    let q = Cli::try_parse_from([
        "zql",
        "sql",
        "query",
        "--connection",
        "prod-pg",
        "--schema",
        "analytics",
        "-c",
        "SELECT * FROM orders WHERE status = :status AND id > :min_id",
        "--param",
        "status=paid",
        "--param",
        "min_id=100",
        "--page",
        "2",
        "--size",
        "50",
        "--confirm-prod",
        "prod-pg",
    ])
    .unwrap();
    match q.command {
        Some(Command::Sql {
            action: SqlCommand::Query(args),
        }) => {
            assert_eq!(args.connection.as_deref(), Some("prod-pg"));
            assert_eq!(args.schema.as_deref(), Some("analytics"));
            assert_eq!(args.params, vec!["status=paid", "min_id=100"]);
            assert_eq!(args.page, Some(2));
            assert_eq!(args.size, Some(50));
            assert_eq!(args.confirm_prod.as_deref(), Some("prod-pg"));
        }
        other => panic!("unexpected: {other:?}"),
    }

    // sql exec with positional conn, --confirm-unscoped, --confirm-production alias
    let ex = Cli::try_parse_from([
        "zql",
        "sql",
        "exec",
        "dev-mysql",
        "-c",
        "DELETE FROM temp_cache",
        "--confirm-unscoped",
        "--confirm-production",
        "dev-mysql",
    ])
    .unwrap();
    match ex.command {
        Some(Command::Sql {
            action: SqlCommand::Exec(args),
        }) => {
            assert_eq!(args.conn.as_deref(), Some("dev-mysql"));
            assert!(args.confirm_unscoped);
            assert_eq!(args.confirm_prod.as_deref(), Some("dev-mysql"));
        }
        other => panic!("unexpected: {other:?}"),
    }

    // sql explain
    let exp = Cli::try_parse_from([
        "zql", "sql", "explain", "dev-pg", "-c", "SELECT 1", "--schema", "public",
    ])
    .unwrap();
    assert!(matches!(
        exp.command,
        Some(Command::Sql {
            action: SqlCommand::Explain(_)
        })
    ));

    // sql tx begin/status/exec/commit/rollback
    let tx_b = Cli::try_parse_from([
        "zql",
        "sql",
        "tx",
        "begin",
        "--connection",
        "dev-pg",
        "--schema",
        "public",
    ])
    .unwrap();
    assert!(matches!(
        tx_b.command,
        Some(Command::Sql {
            action: SqlCommand::Tx {
                action: TxCommand::Begin { .. }
            }
        })
    ));
    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "tx", "status", "dev-pg"])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Tx {
                action: TxCommand::Status { .. }
            }
        })
    ));
    let tx_id = "11111111-2222-3333-4444-555555555555";
    assert!(matches!(
        Cli::try_parse_from([
            "zql",
            "sql",
            "tx",
            "exec",
            tx_id,
            "-c",
            "INSERT INTO t VALUES (1)",
            "--confirm-unscoped"
        ])
        .unwrap()
        .command,
        Some(Command::Sql {
            action: SqlCommand::Tx {
                action: TxCommand::Exec { .. }
            }
        })
    ));
    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "tx", "commit", tx_id])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Tx {
                action: TxCommand::Commit { .. }
            }
        })
    ));
    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "tx", "rollback", tx_id])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Tx {
                action: TxCommand::Rollback { .. }
            }
        })
    ));

    // sql script submit/status/cancel
    let sc = Cli::try_parse_from([
        "zql",
        "sql",
        "script",
        "submit",
        "--connection",
        "dev-pg",
        "-f",
        "migration.sql",
        "--wait",
        "--on-error",
        "continue",
        "--tx-mode",
        "script",
        "--end-of-file",
        "commit",
    ])
    .unwrap();
    match sc.command {
        Some(Command::Sql {
            action:
                SqlCommand::Script {
                    action: ScriptCommand::Submit(args),
                },
        }) => {
            assert_eq!(args.connection.as_deref(), Some("dev-pg"));
            assert_eq!(args.file.as_deref(), Some("migration.sql"));
            assert!(args.wait);
            assert_eq!(args.on_error, Some(ScriptOnErrorArg::Continue));
            assert_eq!(args.tx_mode, Some(ScriptTxModeArg::Script));
            assert_eq!(args.end_of_file, Some(ScriptEofArg::Commit));
        }
        other => panic!("unexpected: {other:?}"),
    }
    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "script", "status", "99", "--wait"])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Script {
                action: ScriptCommand::Status { id, wait: true, .. }
            }
        }) if id == "99"
    ));
    assert!(matches!(
        Cli::try_parse_from(["zql", "sql", "script", "cancel", "99"])
            .unwrap()
            .command,
        Some(Command::Sql {
            action: SqlCommand::Script {
                action: ScriptCommand::Cancel { id }
            }
        }) if id == "99"
    ));
}

#[test]
fn parse_meta_export_and_api_subcommands() {
    assert!(matches!(
        Cli::try_parse_from(["zql", "meta", "namespaces", "dev-pg"])
            .unwrap()
            .command,
        Some(Command::Meta {
            action: MetaCommand::Namespaces { .. }
        })
    ));
    assert!(matches!(
        Cli::try_parse_from([
            "zql",
            "meta",
            "objects",
            "--connection",
            "dev-pg",
            "--schema",
            "public",
            "--type",
            "table",
            "--keyword",
            "user",
            "--page",
            "0",
            "--size",
            "25"
        ])
        .unwrap()
        .command,
        Some(Command::Meta {
            action: MetaCommand::Objects { .. }
        })
    ));
    // Describe supports both `<conn> <object>` and `--connection <conn> <object>`
    match Cli::try_parse_from(["zql", "meta", "describe", "dev-pg", "public.users"])
        .unwrap()
        .command
    {
        Some(Command::Meta {
            action:
                MetaCommand::Describe {
                    first,
                    second,
                    connection,
                    ..
                },
        }) => {
            let (conn, obj) =
                resolve_conn_and_target(&first, second.as_deref(), connection.as_deref(), "object")
                    .unwrap();
            assert_eq!(conn, "dev-pg");
            assert_eq!(obj, "public.users");
        }
        other => panic!("unexpected: {other:?}"),
    }
    match Cli::try_parse_from([
        "zql",
        "meta",
        "ddl",
        "--connection",
        "dev-pg",
        "orders",
        "--schema",
        "shop",
    ])
    .unwrap()
    .command
    {
        Some(Command::Meta {
            action:
                MetaCommand::Ddl {
                    first,
                    second,
                    connection,
                    schema,
                },
        }) => {
            let (conn, obj) =
                resolve_conn_and_target(&first, second.as_deref(), connection.as_deref(), "object")
                    .unwrap();
            assert_eq!(conn, "dev-pg");
            assert_eq!(obj, "orders");
            assert_eq!(schema.as_deref(), Some("shop"));
        }
        other => panic!("unexpected: {other:?}"),
    }
    assert!(matches!(
        Cli::try_parse_from(["zql", "meta", "search", "dev-pg", "order", "--limit", "10"])
            .unwrap()
            .command,
        Some(Command::Meta {
            action: MetaCommand::Search {
                limit: Some(10),
                ..
            }
        })
    ));

    // Export all 6 formats
    for fmt in ["csv", "json", "sql", "xml", "markdown", "md", "xlsx"] {
        assert!(CliExportFormat::parse(fmt).is_ok());
    }
    assert!(CliExportFormat::parse("parquet").is_err());

    let exp = Cli::try_parse_from([
        "zql",
        "export",
        "dev-pg",
        "--table",
        "public.users",
        "--format",
        "xlsx",
        "--out",
        "users.xlsx",
        "--bom",
    ])
    .unwrap();
    assert_eq!(exp.format.as_deref(), Some("xlsx"));
    match exp.command {
        Some(Command::Export(args)) => {
            assert_eq!(args.conn.as_deref(), Some("dev-pg"));
            assert_eq!(args.table.as_deref(), Some("public.users"));
            assert_eq!(args.out.as_deref(), Some("users.xlsx"));
            assert!(args.bom);
        }
        other => panic!("unexpected: {other:?}"),
    }

    // Raw API escape hatch
    let api = Cli::try_parse_from([
        "zql",
        "api",
        "POST",
        "/api/sql/query",
        "--data",
        r#"{"connectionId":1}"#,
        "--header",
        "X-Trace: env:TRACE_ID",
    ])
    .unwrap();
    match api.command {
        Some(Command::Api(args)) => {
            assert_eq!(args.method, "POST");
            assert_eq!(args.path, "/api/sql/query");
            assert_eq!(args.data.as_deref(), Some(r#"{"connectionId":1}"#));
            assert_eq!(args.headers, vec!["X-Trace: env:TRACE_ID"]);
        }
        other => panic!("unexpected: {other:?}"),
    }
}

// ===========================================================================
// 2. Endpoint Discovery & Profile Resolution Tests
// ===========================================================================

#[test]
fn desktop_home_and_endpoint_discovery() {
    let mut env = HashMap::new();
    env.insert("HOME".into(), "/Users/alice".into());

    assert_eq!(
        resolve_desktop_home_with("macos", &env, None),
        PathBuf::from("/Users/alice/Library/Application Support/ZQL")
    );
    assert_eq!(
        resolve_desktop_runtime_file_with("macos", &env, None),
        PathBuf::from("/Users/alice/Library/Application Support/ZQL/runtime/cli-endpoint.json")
    );
    assert_eq!(
        resolve_desktop_home_with("linux", &env, None),
        PathBuf::from("/Users/alice/.local/share/zql")
    );
    let win_local = HashMap::from([(
        "LOCALAPPDATA".into(),
        r"C:\Users\alice\AppData\Local".into(),
    )]);
    assert_eq!(
        resolve_desktop_home_with("windows", &win_local, None),
        PathBuf::from(r"C:\Users\alice\AppData\Local").join("ZQL")
    );
    let win_fallback = HashMap::from([("USERPROFILE".into(), r"C:\Users\alice".into())]);
    assert_eq!(
        resolve_desktop_home_with("windows", &win_fallback, None),
        PathBuf::from(r"C:\Users\alice").join("ZQL")
    );

    env.insert("ZQL_HOME".into(), "/custom/desktop-home".into());
    assert_eq!(
        resolve_desktop_runtime_file_with("macos", &env, None),
        PathBuf::from("/custom/desktop-home/runtime/cli-endpoint.json")
    );

    // Live vs dead PID discovery from actual file
    let dir = temp_dir("desktop");
    let ep_file = dir.join("cli-endpoint.json");
    let ep = DesktopRuntimeEndpoint {
        pid: 4242,
        port: 15173,
        version: Some("1.0.3".into()),
        started_at: Some("2026-12-19T15:35:00.000Z".into()),
    };
    fs::write(&ep_file, serde_json::to_string(&ep).unwrap()).unwrap();

    let found = discover_desktop_from_file(&ep_file, |pid| pid == 4242).unwrap();
    assert_eq!(found.url, "http://127.0.0.1:15173");
    assert_eq!(found.port, 15173);
    assert_eq!(found.version.as_deref(), Some("1.0.3"));

    assert!(discover_desktop_from_file(&ep_file, |_| false).is_none());

    // Port 0 rejected
    fs::write(&ep_file, r#"{"pid":100,"port":0}"#).unwrap();
    assert!(discover_desktop_from_file(&ep_file, |_| true).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn profile_persistence_and_commands_roundtrip() {
    let dir = temp_dir("profiles");
    let path = dir.join("profiles.json");

    // Empty when missing
    let empty = load_profiles(&path).unwrap();
    assert!(empty.profiles.is_empty());
    assert!(empty.default_profile.is_none());

    // Create via `profile set --url`
    let set_args = ProfileSetArgs {
        name: "team".into(),
        url: Some("https://team.example.com/".into()),
        token: Some("zql_pat_secret123".into()),
        token_stdin: false,
        headers: vec!["X-Gateway=env:GW_SECRET".into(), "X-Team: core".into()],
        clear_headers: false,
        ca: Some("/tmp/ca.pem".into()),
        cert: Some("/tmp/client.pem".into()),
        key: Some("/tmp/client.key".into()),
        basic_user: Some("proxy".into()),
        basic_pass_env: Some("PROXY_PASS".into()),
        clear_basic_auth: false,
    };
    handle_profile_set(&set_args, &path, true).unwrap();
    handle_profile_use("team", &path, true).unwrap();

    let loaded = load_profiles(&path).unwrap();
    assert_eq!(loaded.default_profile.as_deref(), Some("team"));
    let team = loaded.profiles.get("team").unwrap();
    assert_eq!(team.url, "https://team.example.com");
    assert_eq!(team.token.as_deref(), Some("zql_pat_secret123"));
    assert_eq!(
        team.headers
            .as_ref()
            .unwrap()
            .get("X-Gateway")
            .map(String::as_str),
        Some("env:GW_SECRET")
    );
    assert_eq!(
        team.headers
            .as_ref()
            .unwrap()
            .get("X-Team")
            .map(String::as_str),
        Some("core")
    );
    assert_eq!(
        team.basic_auth,
        Some(ProfileBasicAuth {
            username: "proxy".into(),
            password_env: "PROXY_PASS".into()
        })
    );

    // Logout clears token but keeps profile
    handle_logout(Some("team"), &path, true).unwrap();
    let after_logout = load_profiles(&path).unwrap();
    assert!(after_logout.profiles["team"].token.is_none());

    // `profile use local` resets default_profile
    handle_profile_use("local", &path, true).unwrap();
    assert!(load_profiles(&path).unwrap().default_profile.is_none());

    // `profile rm` deletes profile
    handle_profile_rm("team", &path, true).unwrap();
    assert!(load_profiles(&path).unwrap().profiles.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn instance_resolution_priority_and_security_guards() {
    let mut profiles = ProfilesFile {
        default_profile: Some("prod".into()),
        profiles: BTreeMap::new(),
    };
    profiles.profiles.insert(
        "prod".into(),
        ProfileConfig {
            url: "https://prod.example.com".into(),
            token: Some("zql_pat_prod".into()),
            headers: Some(BTreeMap::from([("X-Env".into(), "prod".into())])),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            auth_mode: Some("LOCAL".into()),
        },
    );

    let desktop_stub = || {
        Some(DiscoveredDesktop {
            url: "http://127.0.0.1:15173".into(),
            pid: 999,
            port: 15173,
            version: Some("1.0.3".into()),
            endpoint_file: PathBuf::from("/tmp/cli-endpoint.json"),
        })
    };

    // Conflict: --profile + --server
    let err = resolve_instance_with(
        &TargetOptions {
            profile: Some("prod".into()),
            server: Some("https://other.example.com".into()),
        },
        &HashMap::new(),
        None,
        Some(&profiles),
        desktop_stub,
    )
    .unwrap_err();
    assert_eq!(err.code, "CONFLICTING_TARGET");
    assert_eq!(err.exit_code, ExitCode::UsageError);

    // Token without server rejected
    let env_only_tok = HashMap::from([("ZQL_TOKEN".into(), "zql_pat_x".into())]);
    let err = resolve_instance_with(
        &TargetOptions::default(),
        &env_only_tok,
        None,
        Some(&profiles),
        desktop_stub,
    )
    .unwrap_err();
    assert_eq!(err.code, "TOKEN_WITHOUT_SERVER");

    // --server + mismatched ZQL_SERVER with ZQL_TOKEN rejected
    let env_mismatch = HashMap::from([
        ("ZQL_SERVER".into(), "https://a.example.com".into()),
        ("ZQL_TOKEN".into(), "zql_pat_x".into()),
    ]);
    let err = resolve_instance_with(
        &TargetOptions {
            profile: None,
            server: Some("https://b.example.com".into()),
        },
        &env_mismatch,
        None,
        Some(&profiles),
        desktop_stub,
    )
    .unwrap_err();
    assert_eq!(err.code, "TOKEN_SERVER_MISMATCH");

    // Default profile wins over Desktop discovery
    let res = resolve_instance_with(
        &TargetOptions::default(),
        &HashMap::new(),
        None,
        Some(&profiles),
        desktop_stub,
    )
    .unwrap();
    assert_eq!(res.source, InstanceSource::Profile);
    assert_eq!(res.label, "prod");
    assert_eq!(res.token.as_deref(), Some("zql_pat_prod"));

    // Falls back to Desktop when no default profile
    let empty_profiles = ProfilesFile::default();
    let res = resolve_instance_with(
        &TargetOptions::default(),
        &HashMap::new(),
        None,
        Some(&empty_profiles),
        desktop_stub,
    )
    .unwrap();
    assert_eq!(res.source, InstanceSource::Desktop);
    assert_eq!(res.url, "http://127.0.0.1:15173");

    // No desktop and no profile => DESKTOP_NOT_RUNNING (exit 5)
    let err = resolve_instance_with(
        &TargetOptions::default(),
        &HashMap::new(),
        None,
        Some(&empty_profiles),
        || None,
    )
    .unwrap_err();
    assert_eq!(err.code, "DESKTOP_NOT_RUNNING");
    assert_eq!(err.exit_code, ExitCode::Unreachable);
}

#[test]
fn profiles_path_and_url_helpers() {
    let env = HashMap::from([("HOME".into(), "/Users/bob".into())]);
    assert_eq!(
        resolve_profiles_path_with(&env, None),
        PathBuf::from("/Users/bob/.config/zql/profiles.json")
    );
    let env_xdg = HashMap::from([("XDG_CONFIG_HOME".into(), "/opt/cfg".into())]);
    assert_eq!(
        resolve_profiles_path_with(&env_xdg, None),
        PathBuf::from("/opt/cfg/zql/profiles.json")
    );
    let env_override = HashMap::from([("ZQL_CONFIG".into(), "/tmp/custom.json".into())]);
    assert_eq!(
        resolve_profiles_path_with(&env_override, None),
        PathBuf::from("/tmp/custom.json")
    );

    assert_eq!(
        normalize_server_url("https://db.example.com///").unwrap(),
        "https://db.example.com"
    );
    assert!(normalize_server_url("ftp://db.example.com").is_err());
    assert!(same_server_url(
        "https://db.example.com/",
        "https://db.example.com"
    ));
    assert_eq!(
        derive_profile_name("https://db-prod.corp.local:8443"),
        "db-prod.corp.local"
    );
    assert!(validate_profile_name("valid_name-1.0").is_ok());
    assert!(validate_profile_name("bad name/!").is_err());
    assert!(minor_mismatch("1.0.3", "1.1.0"));
    assert!(!minor_mismatch("1.0.3", "1.0.9"));
}

// ===========================================================================
// 3. Header `env:VAR` Expansion & ApiClient Header Construction Tests
// ===========================================================================

#[test]
fn env_var_header_expansion_and_client_headers() {
    let env = HashMap::from([
        ("GW_TOKEN".into(), "s3cr3t-gw".into()),
        ("BASIC_PW".into(), "hunter2".into()),
        ("REQ_HDR".into(), "trace-999".into()),
    ]);

    assert_eq!(
        expand_header_value("env:GW_TOKEN", &env).unwrap(),
        "s3cr3t-gw"
    );
    let missing_err = expand_header_value("env:UNSET_VAR", &env).unwrap_err();
    assert_eq!(missing_err.code, "MISSING_ENV_VAR");
    assert_eq!(
        expand_header_value("env:", &env).unwrap_err().code,
        "INVALID_ENV_VAR"
    );
    assert_eq!(
        expand_header_value("literal-val", &env).unwrap(),
        "literal-val"
    );

    assert_eq!(
        parse_header_spec("X-Auth=env:GW_TOKEN").unwrap(),
        ("X-Auth".into(), "env:GW_TOKEN".into())
    );
    assert_eq!(
        parse_header_spec("X-Auth: env:GW_TOKEN").unwrap(),
        ("X-Auth".into(), "env:GW_TOKEN".into())
    );
    assert!(parse_header_spec("InvalidNoDelimiter").is_err());

    // Instance with BOTH basic_auth and PAT:
    // - Probe request (include_auth = false): Basic Auth preserved for gateway, PAT NOT sent
    // - Authenticated request (include_auth = true): explicit CONFLICTING_AUTH_HEADERS error (never silently drops Basic Auth)
    let conflict_instance = ResolvedInstance {
        label: "corp".into(),
        url: "https://corp.example.com".into(),
        token: Some("zql_pat_abc".into()),
        headers: BTreeMap::from([("X-Gateway".into(), "env:GW_TOKEN".into())]),
        basic_auth: Some(ProfileBasicAuth {
            username: "alice".into(),
            password_env: "BASIC_PW".into(),
        }),
        ca_file: None,
        cert_file: None,
        key_file: None,
        source: InstanceSource::Profile,
    };
    let conflict_client = ApiClient::new(
        conflict_instance,
        Duration::from_secs(10),
        true,
        env.clone(),
    )
    .unwrap();

    let probe_hdrs = conflict_client
        .build_headers(&RequestOptions {
            method: Method::GET,
            include_auth: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(probe_hdrs.get("x-gateway").unwrap(), "s3cr3t-gw");
    assert_eq!(
        probe_hdrs.get("authorization").unwrap(),
        &format!("Basic {}", BASE64.encode("alice:hunter2"))
    );

    let conflict_err = conflict_client
        .build_headers(&RequestOptions::post())
        .unwrap_err();
    assert_eq!(conflict_err.code, "CONFLICTING_AUTH_HEADERS");

    // Missing basic_auth password_env must fail explicitly rather than sending empty password
    let missing_pw_client = ApiClient::new(
        ResolvedInstance {
            label: "corp".into(),
            url: "https://corp.example.com".into(),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: Some(ProfileBasicAuth {
                username: "alice".into(),
                password_env: "UNSET_BASIC_PW".into(),
            }),
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(10),
        true,
        env.clone(),
    )
    .unwrap();
    let missing_pw_err = missing_pw_client
        .build_headers(&RequestOptions::get())
        .unwrap_err();
    assert_eq!(missing_pw_err.code, "MISSING_ENV_VAR");

    // Authenticated PAT-only request with production confirmation & per-request env header
    let pat_client = ApiClient::new(
        ResolvedInstance {
            label: "corp".into(),
            url: "https://corp.example.com".into(),
            token: Some("zql_pat_abc".into()),
            headers: BTreeMap::from([("X-Gateway".into(), "env:GW_TOKEN".into())]),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(10),
        true,
        env,
    )
    .unwrap();
    let mut auth_opts = RequestOptions::post();
    auth_opts.production_confirmation = Some("prod db".into());
    auth_opts
        .headers
        .insert("X-Trace".into(), "env:REQ_HDR".into());
    let auth_hdrs = pat_client.build_headers(&auth_opts).unwrap();
    assert_eq!(
        auth_hdrs.get("authorization").unwrap(),
        "Bearer zql_pat_abc"
    );
    assert_eq!(auth_hdrs.get("x-zql-client").unwrap(), "cli");
    assert!(auth_hdrs.contains_key("x-zql-client-host"));
    assert!(
        auth_hdrs
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("zql-cli/")
    );
    assert_eq!(auth_hdrs.get("x-trace").unwrap(), "trace-999");
    assert_eq!(
        auth_hdrs.get("x-production-confirmation").unwrap(),
        "prod%20db"
    );
}

// ===========================================================================
// 4. Output Formatters & Error Mapping Tests
// ===========================================================================

#[test]
fn output_formatters_table_json_ndjson_csv_and_errors() {
    assert_eq!(resolve_output_format(None, true), OutputFormat::Table);
    assert_eq!(resolve_output_format(None, false), OutputFormat::Json);
    assert_eq!(
        resolve_output_format(Some(OutputFormat::Csv), true),
        OutputFormat::Csv
    );

    // CJK width calculation
    assert_eq!(display_width("hello"), 5);
    assert_eq!(display_width("用户表"), 6);
    assert_eq!(display_width("id编号"), 6);

    let headers = vec!["id".into(), "name".into(), "name".into()];
    let rows = vec![
        vec![json!(1), json!("Alice"), json!(null)],
        vec![json!(2), json!("张三, \"VIP\""), json!("line1\nline2")],
    ];

    // Table with Unicode box borders
    let tbl = format_table(&headers, &rows);
    assert!(tbl.starts_with('┌'));
    assert!(tbl.contains("│ id │ name"));
    assert!(tbl.contains("NULL"));
    assert!(tbl.contains("line1 line2"));
    assert!(tbl.ends_with('┘'));

    // JSON with duplicate column header deduplication (`name`, `name_2`)
    let js = format_tabular(OutputFormat::Json, &headers, &rows, None);
    let parsed: Value = serde_json::from_str(&js).unwrap();
    assert_eq!(parsed[0]["name"], json!("Alice"));
    assert_eq!(parsed[0]["name_2"], Value::Null);

    // NDJSON: one compact JSON object per line
    let nd = format_tabular(OutputFormat::Ndjson, &headers, &rows, None);
    let lines: Vec<&str> = nd.lines().collect();
    assert_eq!(lines.len(), 2);
    let line2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(line2["id"], json!(2));

    // CSV: RFC 4180 quoting
    let csv_out = format_csv(&headers, &rows);
    assert!(csv_out.contains("\"张三, \"\"VIP\"\"\""));

    // KeyValue formatting
    let kv = format_key_value(
        OutputFormat::Table,
        &[
            ("Target".into(), json!("local")),
            ("Mode".into(), json!("desktop")),
        ],
        None,
    );
    assert!(kv.contains("Target  local"));
    assert!(kv.contains("Mode    desktop"));

    // Error formatting
    let err = CliError::auth("INVALID_ACCESS_TOKEN", "Token expired");
    assert_eq!(
        format_error_output(&err, OutputFormat::Table),
        "[INVALID_ACCESS_TOKEN] Token expired"
    );
    let err_json: Value =
        serde_json::from_str(&format_error_output(&err, OutputFormat::Json)).unwrap();
    assert_eq!(err_json["ok"], json!(false));
    assert_eq!(err_json["code"], json!("INVALID_ACCESS_TOKEN"));

    // HTTP error response mapping
    let mapped_auth = map_error_response(
        StatusCode::UNAUTHORIZED,
        br#"{"code":"AUTH_REQUIRED","message":"Login required"}"#,
    );
    assert_eq!(mapped_auth.exit_code, ExitCode::AuthError);
    assert_eq!(mapped_auth.code, "AUTH_REQUIRED");

    let mapped_prod = map_error_response(
        StatusCode::CONFLICT,
        br#"{"code":"PRODUCTION_CONFIRMATION_REQUIRED","message":"Prod guard","confirmationText":"prod-db"}"#,
    );
    assert_eq!(mapped_prod.code, "PRODUCTION_CONFIRMATION_REQUIRED");
    assert!(mapped_prod.message.contains("--confirm-prod prod-db"));

    let mapped_unscoped = map_error_response(
        StatusCode::CONFLICT,
        br#"{"code":"UNSCOPED_MUTATION_CONFIRMATION_REQUIRED","message":"No WHERE clause"}"#,
    );
    assert_eq!(mapped_unscoped.exit_code, ExitCode::UsageError);
    assert!(mapped_unscoped.message.contains("--confirm-unscoped"));
}

// ===========================================================================
// 5. SQL Parameter Binding, API Validation & Connection Resolution Helpers
// ===========================================================================

#[test]
fn sql_param_binding_and_api_validation() {
    let params = parse_sql_params(&[
        "status=active".into(),
        "min_id=42".into(),
        "note=O'Reilly".into(),
        "flag=true".into(),
        "empty=null".into(),
    ])
    .unwrap();

    let sql = "SELECT id::text, ':status' AS lit -- :min_id\nFROM users /* :note */ WHERE status = :status AND id > :min_id AND note = :note AND active = :flag AND deleted_at IS :empty";
    let bound = bind_sql_params(sql, &params);
    assert!(bound.contains("id::text"));
    assert!(bound.contains("':status' AS lit"));
    assert!(bound.contains("-- :min_id"));
    assert!(bound.contains("/* :note */"));
    assert!(bound.contains("status = 'active'"));
    assert!(bound.contains("id > 42"));
    assert!(bound.contains("note = 'O''Reilly'"));
    assert!(bound.contains("active = TRUE"));
    assert!(bound.contains("deleted_at IS NULL"));

    // API validation
    assert!(validate_relative_api_path("/api/connections").is_ok());
    assert!(validate_relative_api_path("https://evil.com/api/connections").is_err());
    assert!(validate_relative_api_path("//evil.com/api/connections").is_err());
    assert!(validate_relative_api_path("/health").is_err());
    assert_eq!(parse_allowed_method("post").unwrap(), Method::POST);
    assert!(parse_allowed_method("TRACE").is_err());

    assert_eq!(parse_typed_field_value("true"), json!(true));
    assert_eq!(parse_typed_field_value("null"), Value::Null);
    assert_eq!(parse_typed_field_value("42"), json!(42));
    assert_eq!(parse_typed_field_value(r#"{"a":1}"#), json!({"a": 1}));
    assert_eq!(parse_typed_field_value("hello"), json!("hello"));

    // Connection helpers & object splitting
    assert_eq!(resolve_conn_arg(Some("db1"), None).unwrap(), "db1");
    assert_eq!(resolve_conn_arg(None, Some("db1")).unwrap(), "db1");
    assert!(resolve_conn_arg(Some("db1"), Some("db2")).is_err());
    assert!(resolve_conn_arg(None, None).is_err());
    assert_eq!(
        split_object_name("public.users", None),
        (Some("public".into()), "users".into())
    );
    assert_eq!(
        split_object_name("users", Some("sales")),
        (Some("sales".into()), "users".into())
    );
}

// ===========================================================================
// 6. REPL Meta-Command Parsing, Multi-Line SQL & Prompt Tests
// ===========================================================================

#[test]
fn repl_meta_commands_multiline_sql_and_prompt() {
    assert_eq!(parse_repl_command("").unwrap(), ReplCommand::Empty);
    assert_eq!(parse_repl_command("\\q").unwrap(), ReplCommand::Quit);
    assert_eq!(parse_repl_command("exit").unwrap(), ReplCommand::Quit);
    assert_eq!(parse_repl_command("\\help").unwrap(), ReplCommand::Help);
    assert_eq!(parse_repl_command("\\status").unwrap(), ReplCommand::Status);
    assert_eq!(parse_repl_command("\\conn").unwrap(), ReplCommand::ConnLs);
    assert_eq!(
        parse_repl_command("\\conn ls").unwrap(),
        ReplCommand::ConnLs
    );
    assert_eq!(
        parse_repl_command("\\conn prod-pg").unwrap(),
        ReplCommand::ConnUse("prod-pg".into())
    );
    assert_eq!(
        parse_repl_command("\\conn use \"my db\"").unwrap(),
        ReplCommand::ConnUse("my db".into())
    );
    assert_eq!(
        parse_repl_command("\\conn info").unwrap(),
        ReplCommand::ConnInfo(None)
    );
    assert_eq!(
        parse_repl_command("\\conn test 5").unwrap(),
        ReplCommand::ConnTest(Some("5".into()))
    );
    assert_eq!(
        parse_repl_command("\\schema").unwrap(),
        ReplCommand::SchemaShow
    );
    assert_eq!(
        parse_repl_command("\\schema ls").unwrap(),
        ReplCommand::SchemaList
    );
    assert_eq!(
        parse_repl_command("\\schema public").unwrap(),
        ReplCommand::SchemaSet("public".into())
    );
    assert_eq!(
        parse_repl_command("\\schema clear").unwrap(),
        ReplCommand::SchemaClear
    );
    assert_eq!(
        parse_repl_command("\\tables public user").unwrap(),
        ReplCommand::Tables {
            schema: Some("public".into()),
            keyword: Some("user".into())
        }
    );
    assert_eq!(
        parse_repl_command("\\describe users").unwrap(),
        ReplCommand::Describe("users".into())
    );
    assert_eq!(
        parse_repl_command("\\d public.users").unwrap(),
        ReplCommand::Describe("public.users".into())
    );
    assert_eq!(
        parse_repl_command("\\ddl users").unwrap(),
        ReplCommand::Ddl("users".into())
    );
    assert_eq!(
        parse_repl_command("\\search order").unwrap(),
        ReplCommand::Search("order".into())
    );
    assert_eq!(
        parse_repl_command("\\format").unwrap(),
        ReplCommand::FormatShow
    );
    assert_eq!(
        parse_repl_command("\\format ndjson").unwrap(),
        ReplCommand::FormatSet(OutputFormat::Ndjson)
    );
    assert_eq!(
        parse_repl_command("\\tx begin").unwrap(),
        ReplCommand::TxBegin
    );
    assert_eq!(parse_repl_command("\\tx").unwrap(), ReplCommand::TxStatus);
    assert_eq!(
        parse_repl_command("\\tx commit").unwrap(),
        ReplCommand::TxCommit
    );
    assert_eq!(
        parse_repl_command("\\tx rollback").unwrap(),
        ReplCommand::TxRollback
    );
    assert_eq!(
        parse_repl_command("sql query SELECT 1;").unwrap(),
        ReplCommand::SqlQuery("SELECT 1".into())
    );
    assert_eq!(
        parse_repl_command("SELECT * FROM users").unwrap(),
        ReplCommand::RawSql("SELECT * FROM users".into())
    );
    assert!(parse_repl_command("\\nonexistent").is_err());

    // Shell arg splitting
    assert_eq!(
        split_shell_args("\\conn use 'prod db' \"arg 2\""),
        vec!["\\conn", "use", "prod db", "arg 2"]
    );

    // Multi-line SQL completion detection
    assert!(!sql_statement_complete("SELECT 1"));
    assert!(sql_statement_complete("SELECT 1;"));
    assert!(sql_statement_complete("SELECT 1; -- trailing comment"));
    assert!(!sql_statement_complete("SELECT 'a;b'"));
    assert!(sql_statement_complete("SELECT 'a;b';"));
    assert!(!sql_statement_complete("SELECT /* comment ; */ 1"));
    assert!(sql_statement_complete("SELECT /* comment */ 1;"));
    assert!(!sql_statement_complete("SELECT 'unterminated;"));

    assert!(is_readonly_sql_statement("  SELECT * FROM t"));
    assert!(is_readonly_sql_statement(
        "WITH cte AS (SELECT 1) SELECT * FROM cte"
    ));
    assert!(!is_readonly_sql_statement("DELETE FROM t WHERE id = 1"));

    // Prompt rendering reflects connection, schema, transaction, and multi-line buffer
    let mut state = ReplState::new("local", OutputFormat::Table);
    assert_eq!(state.prompt(), "zql [local]> ");
    state.connection = Some(ConnectionDto {
        id: 1,
        name: "prod-pg".into(),
        db_type: "postgresql".into(),
        environment: "prod".into(),
        jdbc_url: "jdbc:postgresql://localhost/app".into(),
        username: None,
        readonly: false,
        default_schema: Some("public".into()),
        description: None,
    });
    assert_eq!(state.prompt(), "zql [local:prod-pg]> ");
    state.schema = Some("public".into());
    assert_eq!(state.prompt(), "zql [local:prod-pg/public]> ");
    state.active_tx = Some(SqlTransactionDto {
        id: "11111111-2222-3333-4444-555555555555".into(),
        connection_id: 1,
        schema_name: Some("public".into()),
        started_at: String::new(),
        last_used_at: String::new(),
        statement_count: 0,
        idle_timeout_seconds: 300,
    });
    assert_eq!(state.prompt(), "zql [local:prod-pg/public [TX]]> ");
    state.buffer.push_str("SELECT *\n");
    assert_eq!(state.prompt(), "   ...> ");
}

// ===========================================================================
// 7. End-to-End Local HTTP Mock Test (probe_system_info + PAT + env:VAR header)
// ===========================================================================

#[tokio::test]
async fn api_client_probes_and_sends_expanded_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("");
            let (status, body) = if first_line.starts_with("GET /api/system/info ") {
                // Probe must NOT send Bearer PAT!
                assert!(
                    !req.to_ascii_lowercase().contains("bearer zql_pat_live"),
                    "PAT leaked during system info probe: {req}"
                );
                assert!(
                    req.to_ascii_lowercase().contains("x-gw: secret-gw-val"),
                    "Expected expanded env header on probe: {req}"
                );
                (
                    "200 OK",
                    r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"LOCAL"}"#,
                )
            } else if first_line.starts_with("GET /api/connections ") {
                assert!(
                    req.to_ascii_lowercase()
                        .contains("authorization: bearer zql_pat_live"),
                    "Missing PAT header on authenticated request: {req}"
                );
                (
                    "200 OK",
                    r#"[{"id":1,"name":"dev-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"}]"#,
                )
            } else {
                (
                    "404 Not Found",
                    r#"{"code":"NOT_FOUND","message":"unknown"}"#,
                )
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let env = HashMap::from([("GW_SECRET".into(), "secret-gw-val".into())]);
    let instance = ResolvedInstance {
        label: "mock".into(),
        url: format!("http://{addr}"),
        token: Some("zql_pat_live".into()),
        headers: BTreeMap::from([("X-Gw".into(), "env:GW_SECRET".into())]),
        basic_auth: None,
        ca_file: None,
        cert_file: None,
        key_file: None,
        source: InstanceSource::Profile,
    };

    let client = ApiClient::new(instance, Duration::from_secs(5), true, env).unwrap();
    let conns: Vec<ConnectionDto> = client
        .request_json("/api/connections", &RequestOptions::get())
        .await
        .unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].name, "dev-pg");

    server_task.await.unwrap();
}

#[test]
fn profiles_save_load_preserves_unicode_and_mtls_fields() {
    let dir = temp_dir("mtls");
    let path = dir.join("profiles.json");
    let mut file = ProfilesFile {
        default_profile: Some("secure".into()),
        profiles: BTreeMap::new(),
    };
    file.profiles.insert(
        "secure".into(),
        ProfileConfig {
            url: "https://secure.internal:8443".into(),
            token: Some("zql_pat_xyz".into()),
            headers: Some(BTreeMap::from([("X-Org".into(), "研发部".into())])),
            basic_auth: Some(ProfileBasicAuth {
                username: "svc".into(),
                password_env: "SVC_PASS".into(),
            }),
            ca_file: Some("/etc/ssl/custom-ca.pem".into()),
            cert_file: Some("/etc/ssl/client.crt".into()),
            key_file: Some("/etc/ssl/client.key".into()),
            auth_mode: Some("OIDC".into()),
        },
    );

    save_profiles(&path, &file).unwrap();
    let reloaded = load_profiles(&path).unwrap();
    assert_eq!(reloaded, file);

    let _ = fs::remove_dir_all(&dir);
}

// ===========================================================================
// 8. Regression Tests: BUG-20, BUG-29, BUG-30
// ===========================================================================

#[test]
fn bug20_param_json_map_and_backslash_safe_fallback_binding() {
    let attack = r"a\' OR 1=1 -- ";
    let params = parse_sql_params(&[
        format!("name={attack}"),
        "count=42".into(),
        "price=19.95".into(),
        "active=true".into(),
        "empty=null".into(),
    ])
    .unwrap();

    // 1. Structured JSON params preserve raw values with accurate CellValue types
    let json_map = params_to_json_map(&params);
    assert_eq!(json_map["name"], json!(attack));
    assert_eq!(json_map["count"], json!(42));
    assert_eq!(json_map["price"], json!(19.95));
    assert_eq!(json_map["active"], json!(true));
    assert_eq!(json_map["empty"], Value::Null);

    // 2. Client fallback binding escapes both `\` and `'` for MySQL/MariaDB/ClickHouse/default
    let sql = "SELECT * FROM users WHERE name = :name";
    let mysql_bound = bind_sql_params_for_db(sql, &params, Some("mysql"));
    assert_eq!(
        mysql_bound,
        r"SELECT * FROM users WHERE name = 'a\\'' OR 1=1 -- '"
    );
    let ch_bound = bind_sql_params_for_db(sql, &params, Some("clickhouse"));
    assert_eq!(ch_bound, mysql_bound);
    let default_bound = bind_sql_params(sql, &params);
    assert_eq!(default_bound, mysql_bound);

    // 3. Fallback scanner skips $$...$$, MySQL \', backticks, and [...]
    let complex = r"SELECT $$:name$$, 'it\'s :name', `:name`, [:name] FROM t WHERE name = :name";
    let bound_complex = bind_sql_params(complex, &params);
    assert!(bound_complex.starts_with(
        r"SELECT $$:name$$, 'it\'s :name', `:name`, [:name] FROM t WHERE name = 'a\\''"
    ));
}

#[tokio::test]
async fn bug20_sql_query_and_exec_forward_structured_params_to_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        // 1: /api/system/info, 2: /api/connections (query), 3: /api/sql/query,
        // 4: /api/connections (exec), 5: /api/sql/execute
        for _ in 0..5 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("");
            let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");

            let (status, resp_body) = if first_line.starts_with("GET /api/system/info ") {
                (
                    "200 OK",
                    r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"LOCAL"}"#,
                )
            } else if first_line.starts_with("GET /api/connections ") {
                (
                    "200 OK",
                    r#"[{"id":7,"name":"dev-mysql","dbType":"mysql","environment":"dev","jdbcUrl":"jdbc:mysql://localhost/shop"}]"#,
                )
            } else if first_line.starts_with("POST /api/sql/query ")
                || first_line.starts_with("POST /api/sql/execute ")
            {
                let payload: Value = serde_json::from_str(body_str).unwrap();
                if first_line.starts_with("POST /api/sql/query ") {
                    assert_eq!(payload["page"], 1);
                    assert!(payload.get("offset").is_none());
                    assert!(payload.get("pageSize").is_none());
                }
                // Raw SQL keeps `:name` placeholder intact; attack string is passed in structured `params`
                assert!(
                    payload["sql"].as_str().unwrap().contains(":name"),
                    "SQL should not interpolate param client-side: {payload}"
                );
                assert_eq!(payload["params"]["name"], json!(r"a\' OR 1=1 -- "));
                assert_eq!(payload["params"]["limit"], json!(10));
                (
                    "200 OK",
                    r#"{"columns":[],"rows":[],"affectedRows":0,"elapsedMs":1,"resultSet":false}"#,
                )
            } else {
                (
                    "404 Not Found",
                    r#"{"code":"NOT_FOUND","message":"unknown"}"#,
                )
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let instance = ResolvedInstance {
        label: "mock".into(),
        url: format!("http://{addr}"),
        token: Some("zql_pat_live".into()),
        headers: BTreeMap::new(),
        basic_auth: None,
        ca_file: None,
        cert_file: None,
        key_file: None,
        source: InstanceSource::Profile,
    };
    let client = ApiClient::new(instance, Duration::from_secs(5), true, HashMap::new()).unwrap();
    let ctx = CommandContext {
        client,
        format: OutputFormat::Json,
        quiet: true,
        profiles_path: PathBuf::from("/tmp/unused-profiles.json"),
        env: HashMap::new(),
    };

    handle_sql_query(
        &ctx,
        &SqlQueryArgs {
            conn: Some("dev-mysql".into()),
            connection: None,
            sql: Some("SELECT * FROM users WHERE name = :name LIMIT :limit".into()),
            file: None,
            schema: None,
            params: vec![r"name=a\' OR 1=1 -- ".into(), "limit=10".into()],
            max_rows: None,
            page: Some(1),
            size: None,
            confirm_unscoped: false,
            confirm_prod: None,
        },
    )
    .await
    .unwrap();

    handle_sql_exec(
        &ctx,
        &SqlExecArgs {
            conn: Some("dev-mysql".into()),
            connection: None,
            sql: Some("UPDATE users SET note = :name WHERE id = :limit".into()),
            file: None,
            schema: None,
            params: vec![r"name=a\' OR 1=1 -- ".into(), "limit=10".into()],
            delimiter: None,
            max_rows: None,
            page: None,
            size: None,
            confirm_unscoped: false,
            allow_large_script: false,
            confirm_prod: None,
        },
    )
    .await
    .unwrap();

    server_task.await.unwrap();
}

#[test]
fn bug29_api_path_traversal_and_history_permissions() {
    // Path traversal rejection (raw, percent-encoded, backslash, whitespace/control chars)
    for bad in [
        "/api/../mcp",
        "/api/connections/../../mcp",
        "/api/%2e%2e/mcp",
        "/api/%2E%2E%2Fmcp",
        "/api/foo/..",
        r"/api/foo\..\mcp",
        "/api/connections\r\nX-Injected: 1",
    ] {
        let err = validate_relative_api_path(bad).unwrap_err();
        assert_eq!(err.code, "INVALID_API_PATH", "expected rejection for {bad}");
    }
    // Query params containing `..` remain valid
    assert!(validate_relative_api_path("/api/connections?filter=a..b").is_ok());

    // History file saved with 0600 permissions on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("history-perms");
        let nested = dir.join("cfg");
        let hist_path = nested.join("history.txt");
        let mut editor = rustyline::DefaultEditor::new().unwrap();
        let _ = editor.add_history_entry("SELECT 1;");
        save_history_secure(&mut editor, &hist_path);
        let file_mode = fs::metadata(&hist_path).unwrap().permissions().mode() & 0o777;
        let dir_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            file_mode, 0o600,
            "history.txt must be 0600, got {file_mode:o}"
        );
        assert_eq!(dir_mode, 0o700, "config dir must be 0700, got {dir_mode:o}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn bug30_repl_statement_complete_and_readonly_detection() {
    // Dollar-quoted strings, MySQL \', and backtick identifiers
    assert!(!sql_statement_complete(
        "CREATE FUNCTION f() RETURNS INT AS $$\nBEGIN\n  RETURN 1;"
    ));
    assert!(sql_statement_complete(
        "CREATE FUNCTION f() RETURNS INT AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;"
    ));
    assert!(!sql_statement_complete("SELECT $tag$中文 ; 未闭合"));
    assert!(sql_statement_complete("SELECT $tag$中文 ; 已闭合$tag$;"));
    assert!(!sql_statement_complete(r"SELECT 'it\'s ; incomplete"));
    assert!(sql_statement_complete(r"SELECT 'it\'s ; complete';"));
    assert!(sql_statement_complete(r"SELECT 'trailing\\';"));
    assert!(!sql_statement_complete("SELECT `col;name` FROM t"));
    assert!(sql_statement_complete("SELECT `col;name` FROM t;"));

    // Leading comments still recognized as read-only SELECT
    assert!(is_readonly_sql_statement("-- leading comment\nSELECT 1"));
    assert!(is_readonly_sql_statement(
        "/* block comment */\n-- line\nSELECT * FROM users"
    ));
    assert!(is_readonly_sql_statement(
        "SELECT REPLACE(name, 'a', 'b') FROM users"
    ));
    assert!(is_readonly_sql_statement("EXPLAIN SELECT * FROM users"));
    assert!(is_readonly_sql_statement(
        "EXPLAIN (ANALYZE false) DELETE FROM users"
    ));

    // Data-modifying CTE, EXPLAIN ANALYZE DML, FOR UPDATE, and multi-statement writes rejected
    assert!(!is_readonly_sql_statement(
        "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d"
    ));
    assert!(!is_readonly_sql_statement(
        "WITH u AS (UPDATE users SET status = 'X' RETURNING *) SELECT * FROM u"
    ));
    assert!(!is_readonly_sql_statement(
        "WITH ins AS (INSERT INTO logs VALUES (1) RETURNING *) SELECT * FROM ins"
    ));
    assert!(!is_readonly_sql_statement(
        "EXPLAIN ANALYZE DELETE FROM users"
    ));
    assert!(!is_readonly_sql_statement(
        "EXPLAIN (ANALYZE, BUFFERS) UPDATE users SET a = 1"
    ));
    assert!(!is_readonly_sql_statement("SELECT 1; DELETE FROM users"));
    assert!(!is_readonly_sql_statement("SELECT * FROM users FOR UPDATE"));
}

#[test]
fn f05_object_detail_dto_accepts_both_object_type_and_legacy_type_fields() {
    let payload = serde_json::json!({
        "schemaName": "public",
        "name": "users",
        "objectType": "TABLE",
        "type": "TABLE",
        "columns": [
            { "name": "id", "typeName": "integer", "nullable": false, "primaryKey": true }
        ],
        "indexes": [],
        "primaryKeys": ["id"]
    });
    let dto: zql_cli::types::ObjectDetailDto = serde_json::from_value(payload).unwrap();
    assert_eq!(dto.name, "users");
    assert_eq!(dto.object_type, "TABLE");
    assert_eq!(dto.columns.len(), 1);

    // Fallback when only legacy `type` is present
    let legacy: zql_cli::types::ObjectDetailDto =
        serde_json::from_value(serde_json::json!({ "name": "v1", "type": "VIEW" })).unwrap();
    assert_eq!(legacy.object_type, "VIEW");

    // MetadataObjectItemDto tolerates both `type` and `objectType`
    let item: zql_cli::types::MetadataObjectItemDto = serde_json::from_value(serde_json::json!({
        "name": "users",
        "type": "TABLE",
        "objectType": "TABLE"
    }))
    .unwrap();
    assert_eq!(item.r#type, "TABLE");
}

#[test]
fn f09_sql_result_dto_preserves_explain_insights_and_omits_for_query() {
    let explain_json = serde_json::json!({
        "columns": [{ "key": "QUERY PLAN", "label": "QUERY PLAN" }],
        "rows": [["Index Scan using users_pkey on users"]],
        "affectedRows": 0,
        "elapsedMs": 2,
        "insights": [
            { "severity": "info", "title": "主键索引命中", "detail": "使用 users_pkey" }
        ]
    });
    let explain: zql_cli::types::SqlResultDto = serde_json::from_value(explain_json).unwrap();
    let insights = explain
        .insights
        .as_ref()
        .expect("explain insights must be preserved");
    assert_eq!(insights.len(), 1);
    assert_eq!(insights[0].title, "主键索引命中");
    let serialized = serde_json::to_value(&explain).unwrap();
    assert!(serialized.get("insights").is_some());

    // Normal query without insights must not emit an `insights` key
    let query_json = serde_json::json!({
        "columns": [{ "key": "id", "label": "id" }],
        "rows": [[1]],
        "affectedRows": 0,
        "elapsedMs": 1
    });
    let query: zql_cli::types::SqlResultDto = serde_json::from_value(query_json).unwrap();
    assert!(query.insights.is_none());
    let q_serialized = serde_json::to_value(&query).unwrap();
    assert!(q_serialized.get("insights").is_none());
}

#[tokio::test]
async fn cli_ctrl_c_and_timeout_send_server_cancel_and_preserve_exit_codes() {
    use std::sync::{Arc, Mutex};
    use zql_cli::commands::sql::request_json_with_cancel_signal;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancelled_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let paths_srv = cancelled_paths.clone();

    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let paths = paths_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");

                if path == "/api/system/info" {
                    let body = r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if path.starts_with("/api/sql/executions/") && path.ends_with("/cancel") {
                    paths.lock().unwrap().push(path.to_string());
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else {
                    // Simulate slow query that blocks until cancelled or timed out
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
    });

    let instance = ResolvedInstance {
        label: "test-server".into(),
        url: format!("http://{addr}"),
        source: InstanceSource::Flag,
        token: None,
        headers: BTreeMap::new(),
        basic_auth: None,
        ca_file: None,
        cert_file: None,
        key_file: None,
    };

    // 1. Simulated Ctrl-C cancels in-flight query -> sends POST /api/sql/executions/exec-ctrlc/cancel and exits 130
    let client = ApiClient::new(
        instance.clone(),
        Duration::from_secs(30),
        true,
        HashMap::new(),
    )
    .unwrap();
    let mut opts = RequestOptions::post();
    opts.json_body =
        Some(json!({"connectionId": 1, "sql": "SELECT 1", "executionId": "exec-ctrlc"}));
    let ctrl_c_err = request_json_with_cancel_signal::<Value, _>(
        &client,
        "/api/sql/query",
        &opts,
        "exec-ctrlc",
        async { tokio::time::sleep(Duration::from_millis(60)).await },
    )
    .await
    .unwrap_err();
    assert_eq!(ctrl_c_err.exit_code, ExitCode::Interrupted);
    assert_eq!(ctrl_c_err.exit_code.as_i32(), 130);
    assert!(
        cancelled_paths
            .lock()
            .unwrap()
            .iter()
            .any(|p| p == "/api/sql/executions/exec-ctrlc/cancel"),
        "expected server cancel for exec-ctrlc, got {:?}",
        cancelled_paths.lock().unwrap()
    );

    // 2. Timeout cancels in-flight query -> sends POST /api/sql/executions/exec-timeout/cancel and exits 5
    let short_client =
        ApiClient::new(instance, Duration::from_millis(120), true, HashMap::new()).unwrap();
    let mut opts2 = RequestOptions::post();
    opts2.json_body =
        Some(json!({"connectionId": 1, "sql": "SELECT 1", "executionId": "exec-timeout"}));
    let timeout_err = request_json_with_cancel_signal::<Value, _>(
        &short_client,
        "/api/sql/explain",
        &opts2,
        "exec-timeout",
        std::future::pending::<()>(),
    )
    .await
    .unwrap_err();
    assert_eq!(timeout_err.exit_code, ExitCode::Unreachable);
    assert_eq!(timeout_err.code, "REQUEST_TIMEOUT");
    assert!(
        cancelled_paths
            .lock()
            .unwrap()
            .iter()
            .any(|p| p == "/api/sql/executions/exec-timeout/cancel"),
        "expected server cancel for exec-timeout, got {:?}",
        cancelled_paths.lock().unwrap()
    );

    server_task.abort();
}

// ===========================================================================
// 9. Trilingual i18n, `--lang` Priority, `X-Zql-Lang` Headers & Guard Tests
// ===========================================================================

#[test]
fn i18n_cli_lang_flag_and_localized_command() {
    use zql_cli::cli::localized_command;
    use zql_core::i18n::{Locale, contains_cjk};

    let parsed = Cli::try_parse_from(["zql", "--lang", "zh-TW", "status"]).unwrap();
    assert_eq!(parsed.lang.as_deref(), Some("zh-TW"));
    assert!(matches!(parsed.command, Some(Command::Status)));

    let trailing = Cli::try_parse_from(["zql", "conn", "ls", "--lang", "en"]).unwrap();
    assert_eq!(trailing.lang.as_deref(), Some("en"));
    assert!(matches!(
        trailing.command,
        Some(Command::Conn {
            action: ConnCommand::Ls
        })
    ));

    for &loc in Locale::ALL {
        let mut cmd = localized_command(loc);
        let help = cmd.render_help().to_string();
        // Machine contract: subcommands and flags remain strictly English
        for token in [
            "--lang",
            "repl",
            "status",
            "login",
            "logout",
            "profile",
            "conn",
            "sql",
            "meta",
            "export",
            "diff",
            "snapshot",
            "completions",
            "api",
        ] {
            assert!(
                help.contains(token),
                "missing CLI token {token} in {loc} help"
            );
        }
        match loc {
            Locale::ZhCn => {
                assert!(help.contains("命令行工具"), "expected zh-CN help: {help}");
                assert!(
                    help.contains("显示语言"),
                    "expected zh-CN --lang help: {help}"
                );
            }
            Locale::ZhTw => {
                assert!(help.contains("命令列工具"), "expected zh-TW help: {help}");
                assert!(
                    help.contains("資料庫連線"),
                    "expected zh-TW terminology: {help}"
                );
                assert!(
                    help.contains("顯示語言"),
                    "expected zh-TW --lang help: {help}"
                );
            }
            Locale::En => {
                assert!(
                    !contains_cjk(&help),
                    "English help must not contain CJK characters: {help}"
                );
                assert!(
                    help.contains("Display language"),
                    "expected en --lang help: {help}"
                );
            }
        }
    }
}

#[test]
fn i18n_locale_resolution_priority_and_validation() {
    use std::ffi::OsString;
    use zql_cli::i18n::{prescan_locale_for_clap, resolve_cli_locale_with};
    use zql_core::i18n::{Locale, contains_cjk, with_locale};

    let empty_env = HashMap::new();
    let zh_tw_env = HashMap::from([("ZQL_LANG".into(), "zh-TW".into())]);
    let zh_cn_env = HashMap::from([("ZQL_LANG".into(), "zh_CN.UTF-8".into())]);
    let bad_env = HashMap::from([("ZQL_LANG".into(), "ja-JP".into())]);
    let blank_env = HashMap::from([("ZQL_LANG".into(), "   ".into())]);

    // 1. --lang wins over ZQL_LANG and system locales
    assert_eq!(
        resolve_cli_locale_with(Some("en"), &zh_tw_env, ["zh-CN"]).unwrap(),
        Locale::En
    );
    assert_eq!(
        resolve_cli_locale_with(Some("zh-Hant"), &empty_env, ["en-US"]).unwrap(),
        Locale::ZhTw
    );
    assert_eq!(
        resolve_cli_locale_with(Some("zh-HK"), &empty_env, ["en-US"]).unwrap(),
        Locale::ZhTw
    );
    assert_eq!(
        resolve_cli_locale_with(Some("zh_CN.UTF-8"), &empty_env, ["en-US"]).unwrap(),
        Locale::ZhCn
    );
    assert_eq!(
        resolve_cli_locale_with(Some("en-GB"), &bad_env, ["zh-CN"]).unwrap(),
        Locale::En
    );

    // 2. --lang system overrides ZQL_LANG and resolves from OS locales (non-zh/en -> En)
    assert_eq!(
        resolve_cli_locale_with(Some("system"), &zh_tw_env, ["zh-CN"]).unwrap(),
        Locale::ZhCn
    );
    assert_eq!(
        resolve_cli_locale_with(Some("auto"), &zh_tw_env, ["ja-JP", "de-DE"]).unwrap(),
        Locale::En
    );

    // 3. ZQL_LANG wins over system locales; blank ZQL_LANG falls through
    assert_eq!(
        resolve_cli_locale_with(None, &zh_tw_env, ["en-US"]).unwrap(),
        Locale::ZhTw
    );
    assert_eq!(
        resolve_cli_locale_with(None, &zh_cn_env, ["en-US"]).unwrap(),
        Locale::ZhCn
    );
    assert_eq!(
        resolve_cli_locale_with(None, &blank_env, ["zh-Hant-TW"]).unwrap(),
        Locale::ZhTw
    );

    // 4. System fallback: non-Chinese/English or empty OS locale defaults to English
    assert_eq!(
        resolve_cli_locale_with(None, &empty_env, ["ja-JP", "fr-FR"]).unwrap(),
        Locale::En
    );
    assert_eq!(
        resolve_cli_locale_with(None, &empty_env, std::iter::empty::<&str>()).unwrap(),
        Locale::En
    );
    assert_eq!(
        resolve_cli_locale_with(None, &empty_env, ["C", "zh_TW.UTF-8"]).unwrap(),
        Locale::ZhTw
    );

    // 5. Invalid --lang or invalid ZQL_LANG returns explicit UsageError in active locale
    for &loc in Locale::ALL {
        with_locale(loc, || {
            let flag_err =
                resolve_cli_locale_with(Some("invalid"), &empty_env, ["en-US"]).unwrap_err();
            assert_eq!(flag_err.code, "INVALID_LOCALE");
            assert_eq!(flag_err.exit_code, ExitCode::UsageError);
            if loc == Locale::En {
                assert!(!contains_cjk(&flag_err.message), "{}", flag_err.message);
            }

            let env_err = resolve_cli_locale_with(None, &bad_env, ["en-US"]).unwrap_err();
            assert_eq!(env_err.code, "INVALID_LOCALE");
            assert_eq!(env_err.exit_code, ExitCode::UsageError);
            if loc == Locale::En {
                assert!(!contains_cjk(&env_err.message), "{}", env_err.message);
            }
        });
    }

    // 6. Clap pre-scanner respects `--lang`, `--lang=`, `--` terminator, and ZQL_LANG fallback
    let args = |items: &[&str]| -> Vec<OsString> { items.iter().map(OsString::from).collect() };
    assert_eq!(
        prescan_locale_for_clap(
            &args(&["zql", "--lang", "zh-TW", "--help"]),
            &empty_env,
            ["en"]
        ),
        Locale::ZhTw
    );
    assert_eq!(
        prescan_locale_for_clap(
            &args(&["zql", "--lang=zh-CN", "--help"]),
            &empty_env,
            ["en"]
        ),
        Locale::ZhCn
    );
    assert_eq!(
        prescan_locale_for_clap(
            &args(&["zql", "--", "--lang", "zh-CN"]),
            &empty_env,
            ["en-US"]
        ),
        Locale::En
    );
    assert_eq!(
        prescan_locale_for_clap(
            &args(&["zql", "--lang", "invalid", "--help"]),
            &zh_tw_env,
            ["en"]
        ),
        Locale::ZhTw
    );
}

#[test]
fn i18n_api_client_headers_carry_x_zql_lang_and_accept_language() {
    use zql_core::i18n::{Locale, with_locale};

    let instance = ResolvedInstance {
        label: "mock".into(),
        url: "https://db.example.com".into(),
        token: Some("zql_pat_langtest".into()),
        headers: BTreeMap::new(),
        basic_auth: None,
        ca_file: None,
        cert_file: None,
        key_file: None,
        source: InstanceSource::Profile,
    };

    for &loc in Locale::ALL {
        let client = ApiClient::new_with_locale(
            instance.clone(),
            Duration::from_secs(10),
            true,
            HashMap::new(),
            loc,
        )
        .unwrap();
        assert_eq!(client.locale, loc);

        for opts in [
            RequestOptions {
                method: Method::GET,
                include_auth: false,
                ..Default::default()
            },
            RequestOptions::get(),
            RequestOptions::post(),
        ] {
            let hdrs = client.build_headers(&opts).unwrap();
            assert_eq!(
                hdrs.get("x-zql-lang").and_then(|v| v.to_str().ok()),
                Some(loc.code()),
                "X-Zql-Lang mismatch for {loc}"
            );
            assert_eq!(
                hdrs.get("accept-language").and_then(|v| v.to_str().ok()),
                Some(loc.code()),
                "Accept-Language mismatch for {loc}"
            );
        }

        // ApiClient::new captures thread-local locale automatically
        let scoped_client = with_locale(loc, || {
            ApiClient::new(
                instance.clone(),
                Duration::from_secs(10),
                true,
                HashMap::new(),
            )
            .unwrap()
        });
        assert_eq!(scoped_client.locale, loc);
        let hdrs = scoped_client.build_headers(&RequestOptions::get()).unwrap();
        assert_eq!(hdrs.get("x-zql-lang").unwrap(), loc.code());
        assert_eq!(hdrs.get("accept-language").unwrap(), loc.code());
    }
}

#[tokio::test]
async fn i18n_e2e_wire_requests_carry_lang_headers_and_avoid_mixed_language_errors() {
    use zql_core::i18n::{Locale, contains_cjk};

    for &loc in Locale::ALL {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_code = loc.code().to_string();

        let server_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let req_low = req.to_ascii_lowercase();
                let code_low = expected_code.to_ascii_lowercase();

                assert!(
                    req_low.contains(&format!("x-zql-lang: {code_low}")),
                    "missing X-Zql-Lang: {expected_code} in request:\n{req}"
                );
                assert!(
                    req_low.contains(&format!("accept-language: {code_low}")),
                    "missing Accept-Language: {expected_code} in request:\n{req}"
                );

                let first_line = req.lines().next().unwrap_or("");
                let (status, body) = if first_line.starts_with("GET /api/system/info ") {
                    (
                        "200 OK",
                        r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"LOCAL"}"#
                            .to_string(),
                    )
                } else {
                    let server_msg = match loc {
                        Locale::ZhCn => {
                            "当前连接「prod-db」属于生产环境，请输入完整连接名确认后再执行。"
                        }
                        Locale::ZhTw => {
                            "目前連線「prod-db」屬於正式環境，請輸入完整連線名稱確認後再執行。"
                        }
                        Locale::En => {
                            "Connection \"prod-db\" is a production environment; enter the exact connection name to confirm before executing."
                        }
                    };
                    (
                        "409 Conflict",
                        json!({
                            "code": "PRODUCTION_CONFIRMATION_REQUIRED",
                            "message": server_msg,
                            "confirmationText": "prod-db"
                        })
                        .to_string(),
                    )
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let instance = ResolvedInstance {
            label: "mock".into(),
            url: format!("http://{addr}"),
            token: Some("zql_pat_live".into()),
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        };
        let client =
            ApiClient::new_with_locale(instance, Duration::from_secs(5), true, HashMap::new(), loc)
                .unwrap();

        let err = client
            .request_json::<Value>("/api/sql/execute", &RequestOptions::post())
            .await
            .unwrap_err();
        assert_eq!(err.code, "PRODUCTION_CONFIRMATION_REQUIRED");
        assert!(err.message.contains("--confirm-prod prod-db"));
        match loc {
            Locale::ZhCn => {
                assert!(err.message.contains("生产环境"), "{}", err.message);
                assert!(
                    err.message.contains("请添加 --confirm-prod prod-db"),
                    "{}",
                    err.message
                );
                assert!(
                    !err.message.contains("Re-run with"),
                    "mixed language: {}",
                    err.message
                );
            }
            Locale::ZhTw => {
                assert!(err.message.contains("正式環境"), "{}", err.message);
                assert!(
                    err.message.contains("請加上 --confirm-prod prod-db"),
                    "{}",
                    err.message
                );
                assert!(
                    !err.message.contains("Re-run with"),
                    "mixed language: {}",
                    err.message
                );
            }
            Locale::En => {
                assert!(
                    err.message.contains("Re-run with --confirm-prod prod-db"),
                    "{}",
                    err.message
                );
                assert!(
                    !contains_cjk(&err.message),
                    "CJK leaked into English: {}",
                    err.message
                );
            }
        }

        server_task.await.unwrap();
    }
}

#[test]
fn i18n_map_error_response_all_hints_strictly_same_language() {
    use zql_core::i18n::{Locale, contains_cjk, with_locale};

    for &loc in Locale::ALL {
        with_locale(loc, || {
            // 1. UNSCOPED_MUTATION_CONFIRMATION_REQUIRED
            let unscoped_msg = match loc {
                Locale::ZhCn => {
                    "检测到 1 条不含顶层 WHERE 条件的 UPDATE/DELETE 语句，请确认后再执行。"
                }
                Locale::ZhTw => {
                    "偵測到 1 條不含頂層 WHERE 條件的 UPDATE/DELETE 陳述式，請確認後再執行。"
                }
                Locale::En => {
                    "Detected 1 UPDATE/DELETE statement without a top-level WHERE clause; confirm before executing."
                }
            };
            let unscoped = map_error_response(
                StatusCode::CONFLICT,
                json!({
                    "code": "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED",
                    "message": unscoped_msg
                })
                .to_string()
                .as_bytes(),
            );
            assert_eq!(unscoped.exit_code, ExitCode::UsageError);
            assert!(unscoped.message.contains("--confirm-unscoped"));

            // 2. PRODUCTION_CONFIRMATION_REQUIRED
            let prod_msg = match loc {
                Locale::ZhCn => "当前连接「prod-db」属于生产环境，请输入完整连接名确认后再执行。",
                Locale::ZhTw => "目前連線「prod-db」屬於正式環境，請輸入完整連線名稱確認後再執行。",
                Locale::En => {
                    "Connection \"prod-db\" is a production environment; enter the exact connection name to confirm before executing."
                }
            };
            let prod = map_error_response(
                StatusCode::CONFLICT,
                json!({
                    "code": "PRODUCTION_CONFIRMATION_REQUIRED",
                    "message": prod_msg,
                    "confirmationText": "prod-db"
                })
                .to_string()
                .as_bytes(),
            );
            assert_eq!(prod.exit_code, ExitCode::ExecutionFailed);
            assert!(prod.message.contains("--confirm-prod prod-db"));

            // 3. SCRIPT_DELIMITER_DETECTED
            let delim_msg = match loc {
                Locale::ZhCn => "检测到脚本分隔符。",
                Locale::ZhTw => "偵測到指令碼分隔符號。",
                Locale::En => "Detected script delimiter.",
            };
            let delim = map_error_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "SCRIPT_DELIMITER_DETECTED", "message": delim_msg })
                    .to_string()
                    .as_bytes(),
            );
            assert_eq!(delim.exit_code, ExitCode::UsageError);
            assert!(delim.message.contains("--delimiter"));

            // 4. LARGE_SCRIPT_CONFIRMATION_REQUIRED
            let large_msg = match loc {
                Locale::ZhCn => "脚本较大，需要确认。",
                Locale::ZhTw => "指令碼較大，需要確認。",
                Locale::En => "Large script requires confirmation.",
            };
            let large = map_error_response(
                StatusCode::CONFLICT,
                json!({ "code": "LARGE_SCRIPT_CONFIRMATION_REQUIRED", "message": large_msg })
                    .to_string()
                    .as_bytes(),
            );
            assert_eq!(large.exit_code, ExitCode::UsageError);
            assert!(large.message.contains("--allow-large-script"));
            assert!(large.message.contains("zql sql script submit"));

            // 5. SQL_EXPORT_TARGET_REQUIRED
            let export_msg = match loc {
                Locale::ZhCn => "导出为 SQL 时必须指定目标表名。",
                Locale::ZhTw => "匯出為 SQL 時必須指定目標資料表名稱。",
                Locale::En => "A target table name is required when exporting as SQL.",
            };
            let export_err = map_error_response(
                StatusCode::BAD_REQUEST,
                json!({ "code": "SQL_EXPORT_TARGET_REQUIRED", "message": export_msg })
                    .to_string()
                    .as_bytes(),
            );
            assert_eq!(export_err.exit_code, ExitCode::UsageError);
            assert!(export_err.message.contains("--target-table <table>"));

            // 6. Empty body HTTP 500 fallback
            let empty_err = map_error_response(StatusCode::INTERNAL_SERVER_ERROR, b"");
            assert_eq!(empty_err.code, "HTTP_500");

            for err in [&unscoped, &prod, &delim, &large, &export_err, &empty_err] {
                match loc {
                    Locale::ZhCn => {
                        assert!(!err.message.contains("Re-run with"), "{}", err.message);
                        assert!(!err.message.contains("Specify "), "{}", err.message);
                        assert!(!err.message.contains("Request failed"), "{}", err.message);
                    }
                    Locale::ZhTw => {
                        assert!(!err.message.contains("Re-run with"), "{}", err.message);
                        assert!(!err.message.contains("Specify "), "{}", err.message);
                        assert!(!err.message.contains("Request failed"), "{}", err.message);
                    }
                    Locale::En => {
                        assert!(
                            !contains_cjk(&err.message),
                            "English error leaked CJK: {}",
                            err.message
                        );
                    }
                }
            }

            // Spot-check zh-TW Taiwan technical vocabulary
            if loc == Locale::ZhTw {
                assert!(delim.message.contains("指令碼"), "{}", delim.message);
                assert!(
                    export_err.message.contains("資料表"),
                    "{}",
                    export_err.message
                );
                assert!(
                    export_err.message.contains("匯出"),
                    "{}",
                    export_err.message
                );
            }
        });
    }
}

#[test]
fn i18n_dictionary_integrity_and_trilingual_repl_and_cli_errors() {
    use zql_cli::i18n::{CliMsg, format_repl_help};
    use zql_core::i18n::{Locale, assert_messages_valid, contains_cjk, with_locale};

    // Exhaustive dictionary completeness & zero-CJK-in-English guard
    assert_messages_valid(CliMsg::ALL, CliMsg::get);

    for &loc in Locale::ALL {
        with_locale(loc, || {
            let help = format_repl_help(loc);
            // REPL meta-command names stay strictly English
            for cmd in [
                "\\conn",
                "\\schema",
                "\\tables",
                "\\describe",
                "\\d",
                "\\ddl",
                "\\search",
                "\\format",
                "\\tx",
                "\\status",
                "sql query|exec|explain",
                "\\q | exit",
            ] {
                assert!(
                    help.contains(cmd),
                    "missing REPL meta-command {cmd} in {loc}"
                );
            }

            let e_repl = parse_repl_command("\\bogus").unwrap_err();
            assert_eq!(e_repl.code, "UNKNOWN_COMMAND");
            let e_fmt = OutputFormat::parse("yaml").unwrap_err();
            assert_eq!(e_fmt.code, "INVALID_FORMAT");
            let e_exp = CliExportFormat::parse("parquet").unwrap_err();
            assert_eq!(e_exp.code, "INVALID_EXPORT_FORMAT");
            let e_inst = resolve_instance_with(
                &TargetOptions::default(),
                &HashMap::new(),
                None,
                Some(&ProfilesFile::default()),
                || None,
            )
            .unwrap_err();
            assert_eq!(e_inst.code, "DESKTOP_NOT_RUNNING");
            let e_hdr = expand_header_value("env:MISSING_TEST_VAR", &HashMap::new()).unwrap_err();
            assert_eq!(e_hdr.code, "MISSING_ENV_VAR");
            let e_api = validate_relative_api_path("/health").unwrap_err();
            assert_eq!(e_api.code, "INVALID_API_PATH");

            match loc {
                Locale::ZhCn => {
                    assert!(help.contains("交互式 REPL 命令"), "{help}");
                    assert!(e_inst.message.contains("桌面端"), "{}", e_inst.message);
                }
                Locale::ZhTw => {
                    assert!(help.contains("互動式 REPL 命令"), "{help}");
                    assert!(help.contains("資料表"), "{help}");
                    assert!(help.contains("互動式交易"), "{help}");
                    assert!(e_inst.message.contains("桌面版"), "{}", e_inst.message);
                }
                Locale::En => {
                    assert!(!contains_cjk(&help), "CJK leaked in en REPL help: {help}");
                    for e in [&e_repl, &e_fmt, &e_exp, &e_inst, &e_hdr, &e_api] {
                        assert!(
                            !contains_cjk(&e.message),
                            "CJK leaked in en error [{}]: {}",
                            e.code,
                            e.message
                        );
                    }
                }
            }
        });
    }
}

#[test]
fn i18n_binary_subprocess_lang_priority_and_invalid_locale_exit_code() {
    use std::process::Command as ProcessCommand;
    use zql_core::i18n::contains_cjk;

    let bin = env!("CARGO_BIN_EXE_zql");

    // 1. --lang zh-CN --help
    let out_cn = ProcessCommand::new(bin)
        .args(["--lang", "zh-CN", "--help"])
        .env_remove("ZQL_LANG")
        .output()
        .unwrap();
    assert!(out_cn.status.success());
    let help_cn = String::from_utf8_lossy(&out_cn.stdout);
    assert!(help_cn.contains("命令行工具"), "{help_cn}");

    // 2. ZQL_LANG=zh-TW --help
    let out_tw = ProcessCommand::new(bin)
        .args(["--help"])
        .env("ZQL_LANG", "zh-TW")
        .output()
        .unwrap();
    assert!(out_tw.status.success());
    let help_tw = String::from_utf8_lossy(&out_tw.stdout);
    assert!(help_tw.contains("命令列工具"), "{help_tw}");
    assert!(help_tw.contains("資料庫連線"), "{help_tw}");

    // 3. --lang en overrides ZQL_LANG=zh-TW
    let out_en = ProcessCommand::new(bin)
        .args(["--lang", "en", "--help"])
        .env("ZQL_LANG", "zh-TW")
        .output()
        .unwrap();
    assert!(out_en.status.success());
    let help_en = String::from_utf8_lossy(&out_en.stdout);
    assert!(help_en.contains("ZQL companion CLI"), "{help_en}");
    assert!(
        !contains_cjk(&help_en),
        "CJK leaked in en --help: {help_en}"
    );

    // 4. Invalid --lang returns ExitCode::UsageError (2) with [INVALID_LOCALE]
    let out_bad = ProcessCommand::new(bin)
        .args(["--lang", "xx-INVALID", "status"])
        .env("ZQL_LANG", "en")
        .output()
        .unwrap();
    assert_eq!(out_bad.status.code(), Some(ExitCode::UsageError.as_i32()));
    let stderr = String::from_utf8_lossy(&out_bad.stderr);
    assert!(
        stderr.contains("INVALID_LOCALE"),
        "unexpected stderr: {stderr}"
    );
}

// ===========================================================================
// 10. Loopback Fast-Path, Lazy Desktop Probe & Numeric Connection ID Resolution
// ===========================================================================

#[test]
fn loopback_http_url_detection_only_matches_plain_http_loopback() {
    use zql_cli::client::is_loopback_http_url;

    for yes in [
        "http://127.0.0.1:15173",
        "http://127.0.0.2:8080",
        "http://localhost:15173",
        "http://LOCALHOST:15173",
        "http://[::1]:15173",
    ] {
        let u = reqwest::Url::parse(yes).unwrap();
        assert!(is_loopback_http_url(&u), "expected loopback HTTP for {yes}");
    }

    for no in [
        "https://127.0.0.1:8443",
        "https://localhost:8443",
        "https://[::1]:8443",
        "http://db.internal:15173",
        "http://192.168.1.10:15173",
    ] {
        let u = reqwest::Url::parse(no).unwrap();
        assert!(
            !is_loopback_http_url(&u),
            "expected non-loopback/TLS for {no}"
        );
    }
}

#[tokio::test]
async fn desktop_client_skips_upfront_probe_and_resolves_numeric_id_directly() {
    use std::sync::{Arc, Mutex};
    use zql_cli::commands::resolve_connection;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_srv = seen_paths.clone();

    let server_task = tokio::spawn(async move {
        // Expect 2 requests total:
        // 1) GET /api/connections/7 (direct ID lookup, no upfront /api/system/info!)
        // 2) GET /api/connections/999 -> 404 (triggers lazy fallback probe /api/system/info -> 3rd req)
        for _ in 0..3 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("");
            let path = first_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_string();
            seen_srv.lock().unwrap().push(path.clone());

            let (status, body) = match path.as_str() {
                "/api/connections/7" => {
                    assert!(
                        req.to_ascii_lowercase().contains("x-user: admin"),
                        "desktop direct request must include x-user: admin: {req}"
                    );
                    (
                        "200 OK",
                        r#"{"id":7,"name":"local-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"}"#,
                    )
                }
                "/api/connections/999" => (
                    "404 Not Found",
                    r#"{"code":"CONNECTION_NOT_FOUND","message":"not found"}"#,
                ),
                "/api/system/info" => (
                    "200 OK",
                    r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"desktop","authMode":"DISABLED"}"#,
                ),
                _ => (
                    "404 Not Found",
                    r#"{"code":"NOT_FOUND","message":"unknown"}"#,
                ),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let instance = ResolvedInstance {
        label: "local".into(),
        url: format!("http://{addr}"),
        token: None,
        headers: BTreeMap::new(),
        basic_auth: None,
        ca_file: None,
        cert_file: None,
        key_file: None,
        source: InstanceSource::Desktop,
    };

    let client = ApiClient::new(instance, Duration::from_secs(5), true, HashMap::new()).unwrap();
    let conn = resolve_connection(&client, "7").await.unwrap();
    assert_eq!(conn.id, 7);
    assert_eq!(conn.name, "local-pg");
    assert_eq!(
        *seen_paths.lock().unwrap(),
        vec!["/api/connections/7".to_string()],
        "desktop numeric lookup should take 1 RTT without /api/system/info or /api/connections list"
    );

    let err = resolve_connection(&client, "999").await.unwrap_err();
    assert_eq!(err.code, "CONNECTION_NOT_FOUND");
    assert_eq!(
        *seen_paths.lock().unwrap(),
        vec![
            "/api/connections/7".to_string(),
            "/api/connections/999".to_string(),
            "/api/system/info".to_string(),
        ]
    );

    server_task.await.unwrap();
}

// ===========================================================================
// 11. Wave 2A Security, Reliability & Regression Tests
// ===========================================================================

#[test]
fn p2_2_insecure_http_warning_profile_url_hygiene_and_token_stdin() {
    use zql_cli::commands::auth::handle_profile_set_with_reader;
    use zql_cli::config::instance::{is_insecure_remote_http_url, is_loopback_host};

    // 1. Loopback vs non-loopback HTTP detection
    assert!(is_loopback_host("localhost"));
    assert!(is_loopback_host("LOCALHOST."));
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("127.0.0.2"));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("::1"));
    assert!(is_loopback_host("[::ffff:127.0.0.1]"));
    assert!(!is_loopback_host("db.internal"));
    assert!(!is_loopback_host("10.0.0.5"));
    assert!(!is_loopback_host("0.0.0.0"));

    assert!(!is_insecure_remote_http_url("http://127.0.0.1:15173"));
    assert!(!is_insecure_remote_http_url("http://localhost:8080"));
    assert!(!is_insecure_remote_http_url("http://[::1]:8080"));
    assert!(!is_insecure_remote_http_url("https://remote.example.com"));
    assert!(is_insecure_remote_http_url(
        "http://remote.example.com:8080"
    ));
    assert!(is_insecure_remote_http_url("http://10.0.0.5:8080"));

    // 2. Embedded credentials in server URL rejected
    let embed_err = normalize_server_url("https://user:secret@remote.example.com").unwrap_err();
    assert_eq!(embed_err.code, "INVALID_SERVER_URL");

    // 3. ApiClient warning predicate triggers only for non-loopback http:// with PAT or Basic Auth
    let remote_pat_client = ApiClient::new(
        ResolvedInstance {
            label: "remote".into(),
            url: "http://remote.example.com:8080".into(),
            token: Some("zql_pat_demo123".into()),
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
    )
    .unwrap();
    assert!(
        remote_pat_client
            .insecure_http_credential_warning(&RequestOptions::get())
            .is_some()
    );
    // Probe without PAT or Basic Auth does not warn
    assert!(
        remote_pat_client
            .insecure_http_credential_warning(&RequestOptions {
                method: Method::GET,
                include_auth: false,
                ..Default::default()
            })
            .is_none()
    );

    let remote_basic_client = ApiClient::new(
        ResolvedInstance {
            label: "remote-gw".into(),
            url: "http://192.168.1.50:8080".into(),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: Some(ProfileBasicAuth {
                username: "gw".into(),
                password_env: "GW_PW".into(),
            }),
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(5),
        true,
        HashMap::from([("GW_PW".into(), "secret".into())]),
    )
    .unwrap();
    assert!(
        remote_basic_client
            .insecure_http_credential_warning(&RequestOptions::get())
            .is_some()
    );

    let local_pat_client = ApiClient::new(
        ResolvedInstance {
            label: "local".into(),
            url: "http://127.0.0.1:15173".into(),
            token: Some("zql_pat_demo123".into()),
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
    )
    .unwrap();
    assert!(
        local_pat_client
            .insecure_http_credential_warning(&RequestOptions::get())
            .is_none()
    );

    // 4. Strict header validation (never silently drop malformed PAT or Basic Auth username)
    let bad_pat_client = ApiClient::new(
        ResolvedInstance {
            label: "bad".into(),
            url: "https://remote.example.com".into(),
            token: Some("zql_pat_abc\r\nX-Inject: 1".into()),
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
    )
    .unwrap();
    assert_eq!(
        bad_pat_client
            .build_headers(&RequestOptions::get())
            .unwrap_err()
            .code,
        "INVALID_TOKEN_FORMAT"
    );

    let bad_basic_client = ApiClient::new(
        ResolvedInstance {
            label: "bad-basic".into(),
            url: "https://remote.example.com".into(),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: Some(ProfileBasicAuth {
                username: "bad:user".into(),
                password_env: "GW_PW".into(),
            }),
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Profile,
        },
        Duration::from_secs(5),
        true,
        HashMap::from([("GW_PW".into(), "secret".into())]),
    )
    .unwrap();
    assert_eq!(
        bad_basic_client
            .build_headers(&RequestOptions::get())
            .unwrap_err()
            .code,
        "INVALID_BASIC_AUTH"
    );

    // 5. CLI parsing for `profile set --token-stdin`
    let parsed = Cli::try_parse_from([
        "zql",
        "profile",
        "set",
        "corp",
        "--url",
        "https://corp.example.com",
        "--token-stdin",
    ])
    .unwrap();
    match parsed.command {
        Some(Command::Profile {
            action: ProfileCommand::Set(args),
        }) => {
            assert!(args.token_stdin);
            assert!(args.token.is_none());
        }
        other => panic!("unexpected command: {other:?}"),
    }

    // 6. `profile set --token-stdin` & URL change credential hygiene
    let dir = temp_dir("p2-2-hygiene");
    let path = dir.join("profiles.json");
    let ca_path = dir.join("ca.pem").to_string_lossy().into_owned();

    // Create profile using --token-stdin
    let create_args = ProfileSetArgs {
        name: "corp".into(),
        url: Some("https://host-a.example.com".into()),
        token: None,
        token_stdin: true,
        headers: vec!["X-Gw=env:GW_KEY".into()],
        clear_headers: false,
        ca: Some(ca_path.clone()),
        cert: None,
        key: None,
        basic_user: Some("gwuser".into()),
        basic_pass_env: Some("GW_PASS".into()),
        clear_basic_auth: false,
    };
    handle_profile_set_with_reader(
        &create_args,
        &path,
        true,
        "zql_pat_from_stdin_123\n".as_bytes(),
    )
    .unwrap();
    let cfg = load_profiles(&path).unwrap();
    assert_eq!(
        cfg.profiles["corp"].token.as_deref(),
        Some("zql_pat_from_stdin_123")
    );
    assert!(cfg.profiles["corp"].headers.is_some());
    assert!(cfg.profiles["corp"].basic_auth.is_some());

    // Conflict: both --token and --token-stdin rejected
    let conflict_args = ProfileSetArgs {
        name: "corp".into(),
        url: None,
        token: Some("zql_pat_inline".into()),
        token_stdin: true,
        headers: vec![],
        clear_headers: false,
        ca: None,
        cert: None,
        key: None,
        basic_user: None,
        basic_pass_env: None,
        clear_basic_auth: false,
    };
    assert_eq!(
        handle_profile_set_with_reader(&conflict_args, &path, true, "zql_pat_stdin".as_bytes())
            .unwrap_err()
            .code,
        "CONFLICTING_TOKEN_INPUT"
    );

    // Same canonical URL preserves credentials
    let same_url_args = ProfileSetArgs {
        name: "corp".into(),
        url: Some("https://host-a.example.com///".into()),
        token: None,
        token_stdin: false,
        headers: vec![],
        clear_headers: false,
        ca: None,
        cert: None,
        key: None,
        basic_user: None,
        basic_pass_env: None,
        clear_basic_auth: false,
    };
    handle_profile_set(&same_url_args, &path, true).unwrap();
    let same_cfg = load_profiles(&path).unwrap();
    assert_eq!(
        same_cfg.profiles["corp"].token.as_deref(),
        Some("zql_pat_from_stdin_123")
    );
    assert!(same_cfg.profiles["corp"].headers.is_some());
    assert!(same_cfg.profiles["corp"].basic_auth.is_some());

    // Changing URL to a different host clears old token, headers, basic_auth (while keeping CA)
    let change_url_args = ProfileSetArgs {
        name: "corp".into(),
        url: Some("https://host-b.example.com".into()),
        token: None,
        token_stdin: false,
        headers: vec![],
        clear_headers: false,
        ca: None,
        cert: None,
        key: None,
        basic_user: None,
        basic_pass_env: None,
        clear_basic_auth: false,
    };
    handle_profile_set(&change_url_args, &path, true).unwrap();
    let changed_cfg = load_profiles(&path).unwrap();
    let corp = &changed_cfg.profiles["corp"];
    assert_eq!(corp.url, "https://host-b.example.com");
    assert!(
        corp.token.is_none(),
        "old PAT must be cleared on URL change"
    );
    assert!(
        corp.headers.is_none(),
        "old headers must be cleared on URL change"
    );
    assert!(
        corp.basic_auth.is_none(),
        "old Basic Auth must be cleared on URL change"
    );
    assert_eq!(corp.ca_file.as_deref(), Some(ca_path.as_str()));

    // Changing URL while explicitly re-setting new credentials keeps ONLY the new credentials
    let change_and_reset_args = ProfileSetArgs {
        name: "corp".into(),
        url: Some("https://host-c.example.com".into()),
        token: None,
        token_stdin: true,
        headers: vec!["X-New=env:NEW_GW".into()],
        clear_headers: false,
        ca: None,
        cert: None,
        key: None,
        basic_user: None,
        basic_pass_env: None,
        clear_basic_auth: false,
    };
    handle_profile_set_with_reader(
        &change_and_reset_args,
        &path,
        true,
        "zql_pat_host_c\n".as_bytes(),
    )
    .unwrap();
    let host_c = &load_profiles(&path).unwrap().profiles["corp"];
    assert_eq!(host_c.url, "https://host-c.example.com");
    assert_eq!(host_c.token.as_deref(), Some("zql_pat_host_c"));
    assert_eq!(
        host_c
            .headers
            .as_ref()
            .unwrap()
            .get("X-New")
            .map(String::as_str),
        Some("env:NEW_GW")
    );
    assert!(!host_c.headers.as_ref().unwrap().contains_key("X-Gw"));

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p2_3_jdbc_url_password_redaction_unit_and_subprocess() {
    use std::process::Command as ProcessCommand;
    use zql_cli::commands::conn::sanitize_jdbc_url;

    let cases = [
        (
            "jdbc:postgresql://alice:s3cr3t@db.internal:5432/prod",
            "jdbc:postgresql://alice:******@db.internal:5432/prod",
        ),
        (
            "postgresql://alice:p@ss:w0rd@db.internal:5432/prod?sslmode=require",
            "postgresql://alice:******@db.internal:5432/prod?sslmode=require",
        ),
        (
            "jdbc:mysql://localhost:3306/app?user=root&password=MyP@ss&useSSL=false",
            "jdbc:mysql://localhost:3306/app?user=root&password=******&useSSL=false",
        ),
        (
            "jdbc:sqlserver://host:1433;databaseName=app;user=sa;password=S3cr3t!;encrypt=true",
            "jdbc:sqlserver://host:1433;databaseName=app;user=sa;password=******;encrypt=true",
        ),
        (
            "jdbc:sqlserver://host:1433;PWD={my;semi;pass};encrypt=true",
            "jdbc:sqlserver://host:1433;PWD=******;encrypt=true",
        ),
        (
            "jdbc:oracle:thin:scott/tiger@//host:1521/orcl",
            "jdbc:oracle:thin:scott/******@//host:1521/orcl",
        ),
        (
            "jdbc:oracle:thin:scott/p@ss@host:1521:xe",
            "jdbc:oracle:thin:scott/******@host:1521:xe",
        ),
        (
            "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=h)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=s)(PASSWORD=topsecret)))",
            "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=h)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=s)(PASSWORD=******)))",
        ),
        (
            "jdbc:oracle:thin:scott/tiger@(DESCRIPTION=(CONNECT_DATA=(PASSWORD=inner)))",
            "jdbc:oracle:thin:scott/******@(DESCRIPTION=(CONNECT_DATA=(PASSWORD=******)))",
        ),
        (
            "jdbc:postgresql://localhost:5432/app?trustStorePassword=jksPass&sslmode=verify-full",
            "jdbc:postgresql://localhost:5432/app?trustStorePassword=******&sslmode=verify-full",
        ),
        (
            "jdbc:postgresql://alice:密码@123@host:5432/db?password=foo;bar&ssl=true",
            "jdbc:postgresql://alice:******@host:5432/db?password=******&ssl=true",
        ),
        (
            "jdbc:mysql://host:3306/db?useSSL=false;password=mixedSemi",
            "jdbc:mysql://host:3306/db?useSSL=false;password=******",
        ),
        ("jdbc:sqlite:/tmp/demo.db", "jdbc:sqlite:/tmp/demo.db"),
        (
            "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
            "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
        ),
        (
            "jdbc:mysql://alice@localhost:3306/demo",
            "jdbc:mysql://alice@localhost:3306/demo",
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(sanitize_jdbc_url(raw), expected, "failed for {raw}");
    }

    // End-to-end subprocess check for both `conn ls --format json` and `conn info --format table`
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let (status, body) = if first.starts_with("GET /api/system/info ") {
                    (
                        "200 OK",
                        r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#,
                    )
                } else if first.starts_with("GET /api/connections ") {
                    (
                        "200 OK",
                        r#"[{"id":1,"name":"pg-secret","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://alice:SuperSecretPG@db.internal:5432/app?password=QuerySecret99","readonly":false}]"#,
                    )
                } else if first.starts_with("GET /api/connections/1/server-info ") {
                    ("200 OK", r#"{"product":"PostgreSQL","version":"16.1"}"#)
                } else {
                    (
                        "404 Not Found",
                        r#"{"code":"NOT_FOUND","message":"not found"}"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let bin = env!("CARGO_BIN_EXE_zql");
    let server_url = format!("http://{addr}");

    let ls_out = tokio::task::spawn_blocking({
        let server_url = server_url.clone();
        move || {
            ProcessCommand::new(bin)
                .args(["--server", &server_url, "--format", "json", "conn", "ls"])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(
        ls_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ls_out.stderr)
    );
    let ls_stdout = String::from_utf8_lossy(&ls_out.stdout);
    assert!(
        !ls_stdout.contains("SuperSecretPG"),
        "leaked authority password: {ls_stdout}"
    );
    assert!(
        !ls_stdout.contains("QuerySecret99"),
        "leaked query password: {ls_stdout}"
    );
    assert!(
        ls_stdout.contains("alice:******@db.internal:5432/app?password=******"),
        "{ls_stdout}"
    );

    let info_out = tokio::task::spawn_blocking(move || {
        ProcessCommand::new(bin)
            .args([
                "--server",
                &server_url,
                "--format",
                "table",
                "conn",
                "info",
                "pg-secret",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        info_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&info_out.stderr)
    );
    let info_stdout = String::from_utf8_lossy(&info_out.stdout);
    assert!(
        !info_stdout.contains("SuperSecretPG"),
        "leaked authority password: {info_stdout}"
    );
    assert!(
        !info_stdout.contains("QuerySecret99"),
        "leaked query password: {info_stdout}"
    );
    assert!(
        info_stdout.contains("alice:******@db.internal:5432/app?password=******"),
        "{info_stdout}"
    );

    server_task.abort();
}

#[tokio::test]
async fn p2_6_dialect_codes_and_tx_exec_real_dialect_passthrough() {
    use std::sync::{Arc, Mutex};
    use zql_cli::commands::sql::handle_tx_command;

    let params =
        parse_sql_params(&[r"path=C:\data\file.txt".into(), "who=O'Brien".into()]).unwrap();
    let sql = "INSERT INTO docs(dir, path, who) VALUES ('C:\\', :path, :who)";

    // Exact DbType::code() values (`dm`, `oceanbase-oracle`, `postgresql`, `sqlite`, `sqlserver`, `oracle`, `h2`)
    // must NOT double backslashes AND must not treat `\'` inside standard SQL literals as quote escape!
    for code in [
        "dm",
        "oceanbase-oracle",
        "postgresql",
        "sqlite",
        "sqlserver",
        "oracle",
        "h2",
    ] {
        let bound = bind_sql_params_for_db(sql, &params, Some(code));
        assert_eq!(
            bound,
            r"INSERT INTO docs(dir, path, who) VALUES ('C:\', 'C:\data\file.txt', 'O''Brien')",
            "unexpected binding for dialect {code}"
        );
    }
    // MySQL / MariaDB / OceanBase-MySQL / ClickHouse escape backslashes
    for code in ["mysql", "mariadb", "oceanbase-mysql", "clickhouse"] {
        let bound = bind_sql_params_for_db(
            "INSERT INTO docs(path, who) VALUES (:path, :who)",
            &params,
            Some(code),
        );
        assert_eq!(
            bound, r"INSERT INTO docs(path, who) VALUES ('C:\\data\\file.txt', 'O''Brien')",
            "unexpected MySQL-family binding for dialect {code}"
        );
    }

    // End-to-end `TxCommand::Exec`: auto-detects connection's real dialect (`dm`) via `/api/connections`
    // + `/api/sql/transactions/active`, preserving single backslashes!
    let tx_id = "11111111-2222-3333-4444-555555555555";
    let captured_sql: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let cap_srv = captured_sql.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let cap = cap_srv.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let (status, resp_body) = if first.starts_with("GET /api/system/info ") {
                    (
                        "200 OK",
                        r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#,
                    )
                } else if first.starts_with("GET /api/connections ") {
                    (
                        "200 OK",
                        r#"[{"id":1,"name":"dev-mysql","dbType":"mysql","environment":"dev","jdbcUrl":"jdbc:mysql://localhost/a"},{"id":2,"name":"dev-dm","dbType":"dm","environment":"dev","jdbcUrl":"jdbc:dm://localhost:5236"}]"#,
                    )
                } else if first.starts_with("GET /api/sql/transactions/active?connectionId=1 ") {
                    ("200 OK", r#"{"transaction":null}"#)
                } else if first.starts_with("GET /api/sql/transactions/active?connectionId=2 ") {
                    (
                        "200 OK",
                        r#"{"transaction":{"id":"11111111-2222-3333-4444-555555555555","connectionId":2,"startedAt":"2026-01-01T00:00:00Z","lastUsedAt":"2026-01-01T00:00:00Z","statementCount":0,"idleTimeoutSeconds":300}}"#,
                    )
                } else if first.starts_with(&format!("POST /api/sql/transactions/{tx_id}/execute "))
                {
                    let payload: Value = serde_json::from_str(body_str).unwrap();
                    *cap.lock().unwrap() = payload["sql"].as_str().map(ToOwned::to_owned);
                    (
                        "200 OK",
                        r#"{"status":"SUCCESS","elapsedMs":1,"executedCount":1,"results":[{"index":1,"status":"SUCCESS","result":{"columns":[],"rows":[],"affectedRows":1,"elapsedMs":1,"resultSet":false}}]}"#,
                    )
                } else {
                    (
                        "404 Not Found",
                        r#"{"code":"NOT_FOUND","message":"unknown"}"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let client = ApiClient::new(
        ResolvedInstance {
            label: "mock".into(),
            url: format!("http://{addr}"),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Flag,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
    )
    .unwrap();
    let ctx = CommandContext {
        client,
        format: OutputFormat::Json,
        quiet: true,
        profiles_path: PathBuf::from("/tmp/unused-profiles.json"),
        env: HashMap::new(),
    };

    handle_tx_command(
        &ctx,
        &TxCommand::Exec {
            id: tx_id.into(),
            connection: None,
            sql: Some("INSERT INTO t(p) VALUES (:path)".into()),
            file: None,
            params: vec![r"path=C:\data\file.txt".into()],
            max_rows: None,
            confirm_unscoped: false,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        captured_sql.lock().unwrap().as_deref(),
        Some(r"INSERT INTO t(p) VALUES ('C:\data\file.txt')")
    );
    server_task.abort();
}

#[test]
fn p12_repl_write_detection_and_bracket_identifier_completion() {
    // Never exempt EXEC/EXECUTE/CALL on followed_by_lparen (aligned with Wave 1 classifier.rs)
    assert!(!is_readonly_sql_statement(
        "SELECT 1 EXEC('DROP TABLE users')"
    ));
    assert!(!is_readonly_sql_statement(
        "SELECT 1 EXECUTE('DELETE FROM users')"
    ));
    assert!(!is_readonly_sql_statement("SELECT 1 CALL(do_write())"));
    assert!(!is_readonly_sql_statement(
        "SELECT 1; EXEC('DROP TABLE users')"
    ));
    assert!(!is_readonly_sql_statement(
        "SELECT 1 /*!50000 DROP TABLE users */"
    ));
    assert!(!is_readonly_sql_statement(
        "EXPLAIN PLAN FOR SELECT * FROM users"
    ));
    assert!(!is_readonly_sql_statement(
        "EXPLAIN (ANALYSE true) DELETE FROM users"
    ));
    assert!(!is_readonly_sql_statement("PRAGMA foreign_keys = OFF"));
    assert!(!is_readonly_sql_statement(
        "SELECT * FROM users LOCK IN SHARE MODE"
    ));
    assert!(!is_readonly_sql_statement("SELECT 1 SHUTDOWN"));

    // Scalar string functions REPLACE(...) and INSERT(...) plus dotted column names remain readonly
    assert!(is_readonly_sql_statement(
        "SELECT REPLACE(name, 'a', 'b'), INSERT(name, 1, 2, 'x'), t.delete FROM users t"
    ));

    // Bracket identifiers & Oracle q'[...]' quoting in sql_statement_complete / bind_sql_params_for_db
    assert!(!sql_statement_complete("SELECT [col;name] FROM [tbl]"));
    assert!(sql_statement_complete("SELECT [col;name] FROM [tbl];"));
    assert!(!sql_statement_complete("SELECT q'[it's ; incomplete"));
    assert!(sql_statement_complete(
        "SELECT q'[it's ; complete]' FROM dual;"
    ));
    assert!(is_readonly_sql_statement(
        "SELECT q'[DELETE FROM users]' FROM dual"
    ));

    let q_params = parse_sql_params(&["x=42".into()]).unwrap();
    assert_eq!(
        bind_sql_params_for_db(
            "SELECT q'[keep :x]', :x FROM dual",
            &q_params,
            Some("oracle")
        ),
        "SELECT q'[keep :x]', 42 FROM dual"
    );
}

#[tokio::test]
async fn p2_6_repl_prod_and_unscoped_confirmations_interactive_and_noninteractive() {
    use std::collections::VecDeque;
    use zql_cli::repl::{ReplPrompter, dispatch_repl_command_with_prompter};

    struct MockPrompter {
        interactive: bool,
        answers: VecDeque<Option<String>>,
        prompts: Vec<String>,
    }
    impl ReplPrompter for MockPrompter {
        fn is_interactive(&self) -> bool {
            self.interactive
        }
        fn prompt_line(&mut self, prompt: &str) -> Result<Option<String>, CliError> {
            self.prompts.push(prompt.to_string());
            Ok(self.answers.pop_front().unwrap_or(None))
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let has_prod_hdr = req
                    .lines()
                    .any(|l| l.eq_ignore_ascii_case("x-production-confirmation: prod-orders"));

                let (status, resp_body) = if first.starts_with("GET /api/system/info ") {
                    (
                        "200 OK",
                        r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#,
                    )
                } else if first.starts_with("GET /api/connections/9 ") {
                    (
                        "200 OK",
                        r#"{"id":9,"name":"prod-orders","dbType":"postgresql","environment":"prod","jdbcUrl":"jdbc:postgresql://localhost/orders","readonly":false}"#,
                    )
                } else if first.starts_with("GET /api/connections ") {
                    (
                        "200 OK",
                        r#"[{"id":9,"name":"prod-orders","dbType":"postgresql","environment":"prod","jdbcUrl":"jdbc:postgresql://localhost/orders","readonly":false}]"#,
                    )
                } else if first.starts_with("POST /api/sql/query ") {
                    if !has_prod_hdr {
                        (
                            "409 Conflict",
                            r#"{"code":"PRODUCTION_CONFIRMATION_REQUIRED","message":"Prod confirmation required","confirmationText":"prod-orders"}"#,
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"columns":[{"name":"ok"}],"rows":[[1]],"affectedRows":0,"elapsedMs":1,"resultSet":true}"#,
                        )
                    }
                } else if first.starts_with("POST /api/sql/execute ") {
                    let payload: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                    let unscoped_ok = payload["unscopedMutationConfirmed"]
                        .as_bool()
                        .unwrap_or(false);
                    if !has_prod_hdr {
                        (
                            "409 Conflict",
                            r#"{"code":"PRODUCTION_CONFIRMATION_REQUIRED","message":"Prod confirmation required","confirmationText":"prod-orders"}"#,
                        )
                    } else if !unscoped_ok {
                        (
                            "409 Conflict",
                            r#"{"code":"UNSCOPED_MUTATION_CONFIRMATION_REQUIRED","message":"No WHERE","statements":["DELETE FROM orders"]}"#,
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"columns":[],"rows":[],"affectedRows":5,"elapsedMs":2,"resultSet":false}"#,
                        )
                    }
                } else if first.starts_with("POST /api/sql/transactions ") {
                    if !has_prod_hdr {
                        (
                            "409 Conflict",
                            r#"{"code":"PRODUCTION_CONFIRMATION_REQUIRED","message":"Prod confirmation required","confirmationText":"prod-orders"}"#,
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"id":"aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","connectionId":9,"startedAt":"2026-01-01T00:00:00Z","lastUsedAt":"2026-01-01T00:00:00Z","statementCount":0,"idleTimeoutSeconds":300}"#,
                        )
                    }
                } else if first.starts_with(
                    "POST /api/sql/transactions/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/execute ",
                ) {
                    let payload: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                    if !payload["unscopedMutationConfirmed"]
                        .as_bool()
                        .unwrap_or(false)
                    {
                        (
                            "409 Conflict",
                            r#"{"code":"UNSCOPED_MUTATION_CONFIRMATION_REQUIRED","message":"No WHERE","statements":["DELETE FROM orders"]}"#,
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"status":"SUCCESS","elapsedMs":1,"executedCount":1,"results":[{"index":1,"status":"SUCCESS","result":{"columns":[],"rows":[],"affectedRows":1,"elapsedMs":1,"resultSet":false}}]}"#,
                        )
                    }
                } else {
                    (
                        "404 Not Found",
                        r#"{"code":"NOT_FOUND","message":"unknown"}"#,
                    )
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let client = ApiClient::new_with_locale(
        ResolvedInstance {
            label: "mock".into(),
            url: format!("http://{addr}"),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Flag,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
        zql_core::i18n::Locale::En,
    )
    .unwrap();
    let mut ctx = CommandContext {
        client,
        format: OutputFormat::Json,
        quiet: true,
        profiles_path: PathBuf::from("/tmp/unused-profiles.json"),
        env: HashMap::new(),
    };
    let mut state = ReplState::new("mock", OutputFormat::Json);
    state.connection = Some(ConnectionDto {
        id: 9,
        name: "prod-orders".into(),
        db_type: "postgresql".into(),
        environment: "prod".into(),
        jdbc_url: "jdbc:postgresql://localhost/orders".into(),
        username: None,
        readonly: false,
        default_schema: None,
        description: None,
    });

    // 1. Non-interactive REPL on prod gives clear non-interactive error guidance
    let mut non_interactive = MockPrompter {
        interactive: false,
        answers: VecDeque::new(),
        prompts: Vec::new(),
    };
    let err = dispatch_repl_command_with_prompter(
        &mut ctx,
        &mut state,
        ReplCommand::RawSql("SELECT 1;".into()),
        &mut non_interactive,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "PRODUCTION_CONFIRMATION_REQUIRED");
    assert!(
        err.message.contains("--confirm-prod prod-orders"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("non-interactive REPL"),
        "{}",
        err.message
    );

    // 2. Interactive REPL with wrong prod connection name rejects with mismatch
    let mut wrong_prod = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("wrong-name".into())]),
        prompts: Vec::new(),
    };
    let err = dispatch_repl_command_with_prompter(
        &mut ctx,
        &mut state,
        ReplCommand::RawSql("SELECT 1;".into()),
        &mut wrong_prod,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "PRODUCTION_CONFIRMATION_MISMATCH");

    // 3. Interactive REPL with exact prod connection name succeeds
    let mut ok_prod = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("prod-orders".into())]),
        prompts: Vec::new(),
    };
    assert!(
        dispatch_repl_command_with_prompter(
            &mut ctx,
            &mut state,
            ReplCommand::RawSql("SELECT 1;".into()),
            &mut ok_prod,
        )
        .await
        .unwrap()
    );
    assert_eq!(ok_prod.prompts.len(), 1);

    // 4. Interactive REPL: prod + unscoped DELETE prompts BOTH exact prod name AND `yes`
    let mut both_ok = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("prod-orders".into()), Some("yes".into())]),
        prompts: Vec::new(),
    };
    assert!(
        dispatch_repl_command_with_prompter(
            &mut ctx,
            &mut state,
            ReplCommand::RawSql("DELETE FROM orders;".into()),
            &mut both_ok,
        )
        .await
        .unwrap()
    );
    assert_eq!(both_ok.prompts.len(), 2);

    // 5. Interactive REPL: prod confirmed, unscoped answered `no` -> cancelled
    let mut cancel_unscoped = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("prod-orders".into()), Some("no".into())]),
        prompts: Vec::new(),
    };
    let err = dispatch_repl_command_with_prompter(
        &mut ctx,
        &mut state,
        ReplCommand::SqlExec("DELETE FROM orders".into()),
        &mut cancel_unscoped,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "CONFIRMATION_CANCELLED");

    // 6. Interactive REPL: `\tx begin` on prod confirms exact name, then unscoped inside tx confirms `yes`
    let mut tx_prod = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("prod-orders".into())]),
        prompts: Vec::new(),
    };
    dispatch_repl_command_with_prompter(&mut ctx, &mut state, ReplCommand::TxBegin, &mut tx_prod)
        .await
        .unwrap();
    assert!(state.active_tx.is_some());

    let mut tx_unscoped_non_interactive = MockPrompter {
        interactive: false,
        answers: VecDeque::new(),
        prompts: Vec::new(),
    };
    let err = dispatch_repl_command_with_prompter(
        &mut ctx,
        &mut state,
        ReplCommand::RawSql("DELETE FROM orders;".into()),
        &mut tx_unscoped_non_interactive,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED");
    assert!(
        err.message.contains("non-interactive REPL"),
        "{}",
        err.message
    );

    let mut tx_unscoped_ok = MockPrompter {
        interactive: true,
        answers: VecDeque::from([Some("yes".into())]),
        prompts: Vec::new(),
    };
    dispatch_repl_command_with_prompter(
        &mut ctx,
        &mut state,
        ReplCommand::RawSql("DELETE FROM orders;".into()),
        &mut tx_unscoped_ok,
    )
    .await
    .unwrap();

    server_task.abort();
}

#[test]
fn p12_profiles_concurrent_file_locking_prevents_lost_updates() {
    use zql_cli::config::profiles::update_profiles;

    let dir = temp_dir("profiles-lock");
    let path = dir.join("profiles.json");
    let workers = 12usize;

    let mut handles = Vec::with_capacity(workers);
    for idx in 0..workers {
        let p = path.clone();
        handles.push(std::thread::spawn(move || {
            update_profiles(&p, |cfg| {
                cfg.profiles.insert(
                    format!("worker-{idx}"),
                    ProfileConfig {
                        url: format!("https://worker-{idx}.example.com"),
                        token: Some(format!("zql_pat_worker_{idx}")),
                        headers: None,
                        basic_auth: None,
                        ca_file: None,
                        cert_file: None,
                        key_file: None,
                        auth_mode: Some("LOCAL".into()),
                    },
                );
                Ok(())
            })
            .unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let final_cfg = load_profiles(&path).unwrap();
    assert_eq!(
        final_cfg.profiles.len(),
        workers,
        "concurrent updates lost profiles: {:?}",
        final_cfg.profiles.keys().collect::<Vec<_>>()
    );
    for idx in 0..workers {
        assert!(final_cfg.profiles.contains_key(&format!("worker-{idx}")));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "profiles.json must remain 0600, got {mode:o}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p12_export_preserves_symlinks_permissions_and_quiet_truncation_warnings() {
    use std::process::Command as ProcessCommand;
    use zql_cli::commands::export::write_export_stream_to_path;
    use zql_core::i18n::Locale;

    let dir = temp_dir("export-symlink");

    // 1. New regular file gets restrictive 0600 on Unix
    let fresh = dir.join("fresh.csv");
    let mut s1 = futures::stream::iter(vec![Ok::<bytes::Bytes, reqwest::Error>(
        bytes::Bytes::from_static(b"id\n1\n"),
    )]);
    write_export_stream_to_path(&fresh, &mut s1, false, Locale::En)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "id\n1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "new export file should default to 0600, got {mode:o}"
        );
    }

    // 2. Replacing existing symlink updates target, preserves symlink & target permissions
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        use zql_cli::commands::export::resolve_export_target_path;
        let real_dir = dir.join("targets");
        fs::create_dir_all(&real_dir).unwrap();
        let target_file = real_dir.join("report.csv");
        fs::write(&target_file, "old\n").unwrap();
        fs::set_permissions(&target_file, fs::Permissions::from_mode(0o640)).unwrap();

        let link_path = dir.join("latest.csv");
        symlink(&target_file, &link_path).unwrap();

        let mut s2 = futures::stream::iter(vec![Ok::<bytes::Bytes, reqwest::Error>(
            bytes::Bytes::from_static(b"id\n2\n"),
        )]);
        write_export_stream_to_path(&link_path, &mut s2, false, Locale::En)
            .await
            .unwrap();

        assert!(
            fs::symlink_metadata(&link_path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "symlink at out_path must be preserved"
        );
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "id\n2\n");
        let mode = fs::metadata(&target_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o640,
            "existing target permissions must be preserved, got {mode:o}"
        );

        // 3. Dangling symlink creates target file and preserves symlink
        let dangling_target = dir.join("nested").join("future.csv");
        let dangling_link = dir.join("dangling.csv");
        symlink(&dangling_target, &dangling_link).unwrap();
        let mut s3 = futures::stream::iter(vec![Ok::<bytes::Bytes, reqwest::Error>(
            bytes::Bytes::from_static(b"id\n3\n"),
        )]);
        write_export_stream_to_path(&dangling_link, &mut s3, false, Locale::En)
            .await
            .unwrap();
        assert!(
            fs::symlink_metadata(&dangling_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&dangling_target).unwrap(), "id\n3\n");

        // 4. Symlink loop fails cleanly
        let loop_a = dir.join("loop_a");
        let loop_b = dir.join("loop_b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let loop_err = resolve_export_target_path(&loop_a, Locale::En).unwrap_err();
        assert_eq!(loop_err.code, "EXPORT_WRITE_FAILED");
    }

    // 5. Subprocess verification: `--quiet` MUST NOT swallow truncation warnings for `sql query` or `export`
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let resp = if first.starts_with("GET /api/system/info ") {
                    let body = r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if first.starts_with("GET /api/connections ") {
                    let body = r#"[{"id":1,"name":"dev-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"}]"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if first.starts_with("POST /api/sql/query ") {
                    let body = r#"{"columns":[{"name":"id"}],"rows":[[1]],"affectedRows":0,"elapsedMs":1,"resultSet":true,"truncated":true,"hasMore":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if first.starts_with("POST /api/sql/export ") {
                    let body = "id\n1\n";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nX-Export-Truncated: true\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = r#"{"code":"NOT_FOUND","message":"unknown"}"#;
                    format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let bin = env!("CARGO_BIN_EXE_zql");
    let server_url = format!("http://{addr}");
    let out_csv = dir.join("quiet-export.csv");

    let sql_out = tokio::task::spawn_blocking({
        let server_url = server_url.clone();
        move || {
            ProcessCommand::new(bin)
                .args([
                    "--lang",
                    "en",
                    "--quiet",
                    "--server",
                    &server_url,
                    "--format",
                    "table",
                    "sql",
                    "query",
                    "dev-pg",
                    "-c",
                    "SELECT 1",
                ])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(sql_out.status.success());
    let sql_stderr = String::from_utf8_lossy(&sql_out.stderr);
    assert!(
        sql_stderr.contains("truncated"),
        "expected truncation warning in --quiet sql query stderr, got: {sql_stderr:?}"
    );

    let exp_out = tokio::task::spawn_blocking({
        let server_url = server_url.clone();
        let out_csv = out_csv.clone();
        move || {
            ProcessCommand::new(bin)
                .args([
                    "--lang",
                    "en",
                    "--quiet",
                    "--server",
                    &server_url,
                    "export",
                    "dev-pg",
                    "-c",
                    "SELECT 1",
                    "--max-rows",
                    "10",
                    "-o",
                    out_csv.to_str().unwrap(),
                ])
                .output()
                .unwrap()
        }
    })
    .await
    .unwrap();
    assert!(exp_out.status.success());
    let exp_stderr = String::from_utf8_lossy(&exp_out.stderr);
    assert!(
        exp_stderr.contains("truncated"),
        "expected truncation warning in --quiet export stderr, got: {exp_stderr:?}"
    );

    server_task.abort();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn issue10_desktop_is_process_alive_checks_real_pid() {
    use zql_cli::config::desktop::is_process_alive;

    assert!(is_process_alive(std::process::id()));
    assert!(!is_process_alive(0));
    assert!(!is_process_alive(u32::MAX));
}

#[test]
fn issue54_save_history_v2_roundtrip_and_no_umask_race() {
    let dir = temp_dir("history-v2-race");
    let hist_path = dir.join("cfg").join("history.txt");

    // 1. #V2 format round-trip with multiline, backslash, and Unicode entries
    let entries = vec![
        "SELECT 1;".to_string(),
        "SELECT *\nFROM users\nWHERE path = 'C:\\\\temp\\\\a';".to_string(),
        "SELECT '中文测试' AS label;".to_string(),
    ];
    let mut editor = rustyline::DefaultEditor::new().unwrap();
    for e in &entries {
        let _ = editor.add_history_entry(e.as_str());
    }
    save_history_secure(&mut editor, &hist_path);

    let raw = fs::read_to_string(&hist_path).unwrap();
    assert!(
        raw.starts_with("#V2\n"),
        "must start with rustyline #V2 header: {raw:?}"
    );

    let mut reloaded = rustyline::DefaultEditor::new().unwrap();
    reloaded.load_history(&hist_path).unwrap();
    let loaded_entries: Vec<String> = reloaded.history().iter().cloned().collect();
    assert_eq!(loaded_entries, entries);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&hist_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // 2. Concurrent stress: saving history in parallel with `create_dir_all` must NEVER
    // mutate process umask or produce 0600 (non-traversable) directories!
    let mut handles = Vec::new();
    for t in 0..6 {
        let hp = dir.join(format!("hist-thread-{t}")).join("history.txt");
        handles.push(std::thread::spawn(move || {
            let mut ed = rustyline::DefaultEditor::new().unwrap();
            let _ = ed.add_history_entry("SELECT 1;");
            for _ in 0..25 {
                save_history_secure(&mut ed, &hp);
            }
        }));
    }
    for t in 0..6 {
        let base = dir.join(format!("mkdir-thread-{t}"));
        handles.push(std::thread::spawn(move || {
            for step in 0..40 {
                let d = base.join(format!("sub-{step}"));
                fs::create_dir_all(&d).unwrap();
                let f = d.join("probe.txt");
                fs::write(&f, b"ok").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let m = fs::metadata(&d).unwrap().permissions().mode() & 0o777;
                    assert!(
                        m & 0o100 != 0,
                        "concurrent save_history_secure stripped execute bit from {}: {:o}",
                        d.display(),
                        m
                    );
                }
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deep_dive_api_path_control_chars_and_script_wait_ctrl_c() {
    use zql_cli::commands::sql::poll_script_until_done_with_signal;
    use zql_cli::types::SqlFileTaskDto;

    // Leading/trailing whitespace & CRLF must be rejected before trimming
    for bad in [
        " /api/connections",
        "/api/connections ",
        "/api/connections\r\n",
    ] {
        assert_eq!(
            validate_relative_api_path(bad).unwrap_err().code,
            "INVALID_API_PATH",
            "expected rejection for {bad:?}"
        );
    }

    // Script wait polling honors Ctrl-C and exits with ExitCode::Interrupted (130)
    let client = ApiClient::new_with_locale(
        ResolvedInstance {
            label: "mock".into(),
            url: "http://127.0.0.1:9".into(),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Flag,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
        zql_core::i18n::Locale::En,
    )
    .unwrap();
    let ctx = CommandContext {
        client,
        format: OutputFormat::Table,
        quiet: true,
        profiles_path: PathBuf::from("/tmp/unused.json"),
        env: HashMap::new(),
    };
    let running: SqlFileTaskDto = serde_json::from_value(json!({
        "id": 77,
        "status": "RUNNING",
        "statementCurrent": 1,
        "successCount": 1,
        "failedCount": 0
    }))
    .unwrap();

    let err = poll_script_until_done_with_signal(&ctx, running, 5_000, async {
        tokio::time::sleep(Duration::from_millis(20)).await
    })
    .await
    .unwrap_err();
    assert_eq!(err.exit_code, ExitCode::Interrupted);
    assert_eq!(err.code, "INTERRUPTED");
    assert!(err.message.contains("77"), "{}", err.message);

    // Metadata object pagination with type filter must not loop forever when server sends
    // `hasMore: true` with an empty `objects` list.
    use zql_cli::commands::meta::handle_meta_objects;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 4096];
            let Ok(n) = sock.read(&mut buf).await else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let body = if first.starts_with("GET /api/system/info ") {
                r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#
            } else if first.starts_with("GET /api/connections ") {
                r#"[{"id":1,"name":"dev-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"}]"#
            } else {
                r#"{"objects":[],"pageSize":50,"hasMore":true}"#
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    let meta_client = ApiClient::new(
        ResolvedInstance {
            label: "mock".into(),
            url: format!("http://{addr}"),
            token: None,
            headers: BTreeMap::new(),
            basic_auth: None,
            ca_file: None,
            cert_file: None,
            key_file: None,
            source: InstanceSource::Flag,
        },
        Duration::from_secs(5),
        true,
        HashMap::new(),
    )
    .unwrap();
    let meta_ctx = CommandContext {
        client: meta_client,
        format: OutputFormat::Json,
        quiet: true,
        profiles_path: PathBuf::from("/tmp/unused-profiles.json"),
        env: HashMap::new(),
    };
    handle_meta_objects(&meta_ctx, "dev-pg", None, Some("TABLE"), None, None, None)
        .await
        .unwrap();
    srv.abort();
}

#[tokio::test]
async fn verifier2_sql_lexer_pg_escape_negative_param_repl_dialects_and_script_truncation() {
    use std::process::Command as ProcessCommand;
    use zql_cli::repl::{is_readonly_sql_statement_for_db, sql_statement_complete_for_db};

    // 1. PG `E'...'` / `e'...'` escape string literal: never escape quote or inject `:x` inside E'...'
    let inject_params = parse_sql_params(&["x=a'; DROP TABLE users; --".into()]).unwrap();
    let pg_e_sql = r"SELECT E'can\'t use :x', e'slash \\ and :x', name FROM users WHERE role = :x";
    let bound_pg_e = bind_sql_params_for_db(pg_e_sql, &inject_params, Some("postgresql"));
    assert_eq!(
        bound_pg_e,
        r"SELECT E'can\'t use :x', e'slash \\ and :x', name FROM users WHERE role = 'a''; DROP TABLE users; --'"
    );
    // Identifiers ending with `e`/`E` (e.g. `WHERE'...'`) must not be mistaken for `E'...'`
    let non_e_sql = r"SELECT 'C:\' WHERE'a'=:x";
    assert_eq!(
        bind_sql_params_for_db(
            non_e_sql,
            &parse_sql_params(&["x=1".into()]).unwrap(),
            Some("postgresql")
        ),
        r"SELECT 'C:\' WHERE'a'=1"
    );

    // 2. Negative numeric parameters are parenthesized so `-:delta` never becomes `--1` line comment
    let neg_params =
        parse_sql_params(&["delta=-1".into(), "rate=-2.5".into(), "pos=7".into()]).unwrap();
    let neg_sql = "SELECT * FROM accounts WHERE delta = -:delta AND rate = -:rate AND id = :pos AND tenant_id = 42";
    assert_eq!(
        bind_sql_params_for_db(neg_sql, &neg_params, Some("postgresql")),
        "SELECT * FROM accounts WHERE delta = -(-1) AND rate = -(-2.5) AND id = 7 AND tenant_id = 42"
    );

    // Nested block comments on PostgreSQL/MSSQL/ClickHouse preserve inner `:x`
    assert_eq!(
        bind_sql_params_for_db(
            "SELECT /* outer /* inner */ :pos */ :pos",
            &neg_params,
            Some("postgresql")
        ),
        "SELECT /* outer /* inner */ :pos */ 7"
    );

    // 3. Dialect-aware `sql_statement_complete_for_db` and `is_readonly_sql_statement_for_db`
    // Standard SQL `'C:\';` must complete immediately (no stuck continuation prompt) and detect trailing DELETE
    for std_db in [
        "postgresql",
        "sqlite",
        "oracle",
        "sqlserver",
        "dm",
        "oceanbase-oracle",
        "h2",
    ] {
        assert!(
            sql_statement_complete_for_db(r"SELECT 'C:\';", Some(std_db)),
            "standard SQL literal ending in backslash must complete on {std_db}"
        );
        assert!(
            !is_readonly_sql_statement_for_db(r"SELECT 'C:\'; DELETE FROM users", Some(std_db)),
            "trailing DELETE after standard SQL backslash literal must not be readonly on {std_db}"
        );
    }

    // PG `E'...'` handles `\'` and `\\` accurately
    assert!(!sql_statement_complete_for_db(
        r"SELECT E'can\'t ; finish",
        Some("postgresql")
    ));
    assert!(sql_statement_complete_for_db(
        r"SELECT E'can\'t ; finish';",
        Some("postgresql")
    ));
    assert!(sql_statement_complete_for_db(
        r"SELECT E'trail\\';",
        Some("postgresql")
    ));
    assert!(is_readonly_sql_statement_for_db(
        r"SELECT E'can\'t ; DELETE FROM users'",
        Some("postgresql")
    ));
    assert!(!is_readonly_sql_statement_for_db(
        r"SELECT E'trail\\'; DELETE FROM users",
        Some("postgresql")
    ));

    // MariaDB `/*M!...*/` executable comment & MySQL `--1` arithmetic vs `-- 1` comment
    assert!(!is_readonly_sql_statement_for_db(
        "SELECT 1 /*M!100201 DROP TABLE users */",
        Some("mariadb")
    ));
    assert!(sql_statement_complete_for_db("SELECT --1;", Some("mysql")));
    assert!(!sql_statement_complete_for_db(
        "SELECT -- 1;",
        Some("mysql")
    ));
    assert!(!sql_statement_complete_for_db(
        "SELECT --1;",
        Some("postgresql")
    ));
    assert!(!is_readonly_sql_statement_for_db(
        "SELECT --1; DELETE FROM users",
        Some("mysql")
    ));
    assert!(is_readonly_sql_statement_for_db(
        "SELECT 1 # DELETE FROM users",
        Some("mysql")
    ));

    // Nested block comments on PG/MSSQL/ClickHouse vs flat block comments on MySQL
    assert!(!sql_statement_complete_for_db(
        "SELECT /* outer /* inner */ 1;",
        Some("postgresql")
    ));
    assert!(sql_statement_complete_for_db(
        "SELECT /* outer /* inner */ */ 1;",
        Some("postgresql")
    ));
    assert!(is_readonly_sql_statement_for_db(
        "SELECT /* outer /* inner */ DELETE FROM users */ 1",
        Some("postgresql")
    ));
    assert!(is_readonly_sql_statement_for_db(
        "SELECT /* outer /* inner */ DELETE FROM users */ 1",
        Some("sqlserver")
    ));
    assert!(is_readonly_sql_statement_for_db(
        "SELECT /* outer /* inner */ DELETE FROM users */ 1",
        Some("clickhouse")
    ));
    assert!(!is_readonly_sql_statement_for_db(
        "SELECT /* outer /* inner */ ; DELETE FROM users",
        Some("mysql")
    ));

    // 4. Multi-statement script in JSON/NDJSON/CSV under `--quiet` still emits truncation warning to stderr
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = sock.read(&mut buf).await else {
                    return;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body = if first.starts_with("GET /api/system/info ") {
                    r#"{"product":"ZQL","version":"1.0.3","apiVersion":1,"mode":"web","authMode":"DISABLED"}"#
                } else if first.starts_with("GET /api/connections ") {
                    r#"[{"id":1,"name":"dev-pg","dbType":"postgresql","environment":"dev","jdbcUrl":"jdbc:postgresql://localhost/dev"}]"#
                } else if first.starts_with("POST /api/sql/execute-script ") {
                    r#"{"status":"SUCCESS","elapsedMs":3,"executedCount":2,"results":[{"index":1,"status":"SUCCESS","result":{"columns":[{"name":"id"}],"rows":[[1]],"affectedRows":0,"elapsedMs":1,"resultSet":true,"truncated":false}},{"index":2,"status":"SUCCESS","result":{"columns":[{"name":"id"}],"rows":[[2]],"affectedRows":0,"elapsedMs":2,"resultSet":true,"truncated":true,"hasMore":true}}]}"#
                } else {
                    r#"{"code":"NOT_FOUND","message":"unknown"}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let dir = temp_dir("script-trunc-quiet");
    let script_path = dir.join("multi.sql");
    fs::write(&script_path, "SELECT 1;\nSELECT 2;\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_zql");
    let server_url = format!("http://{addr}");

    for fmt in ["json", "ndjson", "csv"] {
        let out = tokio::task::spawn_blocking({
            let server_url = server_url.clone();
            let script_path = script_path.clone();
            let fmt = fmt.to_string();
            move || {
                ProcessCommand::new(bin)
                    .args([
                        "--lang",
                        "en",
                        "--quiet",
                        "--server",
                        &server_url,
                        "--format",
                        &fmt,
                        "sql",
                        "exec",
                        "dev-pg",
                        "-f",
                        script_path.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert!(
            out.status.success(),
            "format {fmt} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("truncated"),
            "expected truncation warning in --quiet multi-statement script ({fmt}) stderr, got: {stderr:?}"
        );
    }

    server_task.abort();
    let _ = fs::remove_dir_all(&dir);
}
