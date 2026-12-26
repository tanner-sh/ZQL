use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use zql_core::i18n::Locale;

use crate::i18n::CliMsg;

#[derive(Parser, Debug)]
#[command(
    name = "zql",
    version = env!("CARGO_PKG_VERSION"),
    about = "ZQL companion CLI and interactive SQL/metadata REPL",
    long_about = None
)]
pub struct Cli {
    /// Named remote profile from ~/.config/zql/profiles.json
    #[arg(long, global = true, value_name = "NAME")]
    pub profile: Option<String>,

    /// Explicit server base URL (pairs only with ZQL_TOKEN, never inherits profile credentials)
    #[arg(long, global = true, value_name = "URL")]
    pub server: Option<String>,

    /// Output format: table | json | ndjson | csv (or export format for `zql export`)
    #[arg(long, global = true, value_name = "FORMAT")]
    pub format: Option<String>,

    /// Display language: zh-CN | zh-TW | en | system (also supports ZQL_LANG and BCP-47 aliases)
    #[arg(long, global = true, value_name = "LANG")]
    pub lang: Option<String>,

    /// HTTP request timeout in seconds
    #[arg(long, global = true, value_name = "SECONDS", default_value_t = 60)]
    pub timeout: u64,

    /// Suppress auxiliary status/hint messages
    #[arg(short = 'q', long, global = true)]
    pub quiet: bool,

    /// Disable ANSI color output
    #[arg(long = "no-color", global = true)]
    pub no_color: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Build the root `clap::Command` with trilingual help descriptions while keeping every
/// subcommand name, flag name, and value placeholder strictly in English.
pub fn localized_command(locale: Locale) -> clap::Command {
    Cli::command()
        .about(CliMsg::CliAbout.get(locale))
        .mut_arg("profile", |a| a.help(CliMsg::ArgProfileHelp.get(locale)))
        .mut_arg("server", |a| a.help(CliMsg::ArgServerHelp.get(locale)))
        .mut_arg("format", |a| a.help(CliMsg::ArgFormatHelp.get(locale)))
        .mut_arg("lang", |a| a.help(CliMsg::ArgLangHelp.get(locale)))
        .mut_arg("timeout", |a| a.help(CliMsg::ArgTimeoutHelp.get(locale)))
        .mut_arg("quiet", |a| a.help(CliMsg::ArgQuietHelp.get(locale)))
        .mut_arg("no_color", |a| a.help(CliMsg::ArgNoColorHelp.get(locale)))
        .mut_subcommand("repl", |c| c.about(CliMsg::CmdReplAbout.get(locale)))
        .mut_subcommand("status", |c| c.about(CliMsg::CmdStatusAbout.get(locale)))
        .mut_subcommand("login", |c| c.about(CliMsg::CmdLoginAbout.get(locale)))
        .mut_subcommand("logout", |c| c.about(CliMsg::CmdLogoutAbout.get(locale)))
        .mut_subcommand("profile", |c| {
            c.about(CliMsg::CmdProfileAbout.get(locale))
                .mut_subcommand("ls", |s| s.about(CliMsg::CmdProfileLsAbout.get(locale)))
                .mut_subcommand("use", |s| s.about(CliMsg::CmdProfileUseAbout.get(locale)))
                .mut_subcommand("rm", |s| s.about(CliMsg::CmdProfileRmAbout.get(locale)))
                .mut_subcommand("set", |s| s.about(CliMsg::CmdProfileSetAbout.get(locale)))
        })
        .mut_subcommand("conn", |c| {
            c.about(CliMsg::CmdConnAbout.get(locale))
                .mut_subcommand("ls", |s| s.about(CliMsg::CmdConnLsAbout.get(locale)))
                .mut_subcommand("info", |s| s.about(CliMsg::CmdConnInfoAbout.get(locale)))
                .mut_subcommand("test", |s| s.about(CliMsg::CmdConnTestAbout.get(locale)))
        })
        .mut_subcommand("sql", |c| {
            c.about(CliMsg::CmdSqlAbout.get(locale))
                .mut_subcommand("query", |s| s.about(CliMsg::CmdSqlQueryAbout.get(locale)))
                .mut_subcommand("exec", |s| s.about(CliMsg::CmdSqlExecAbout.get(locale)))
                .mut_subcommand("explain", |s| {
                    s.about(CliMsg::CmdSqlExplainAbout.get(locale))
                })
                .mut_subcommand("tx", |s| {
                    s.about(CliMsg::CmdSqlTxAbout.get(locale))
                        .mut_subcommand("begin", |t| {
                            t.about(CliMsg::CmdSqlTxBeginAbout.get(locale))
                        })
                        .mut_subcommand("status", |t| {
                            t.about(CliMsg::CmdSqlTxStatusAbout.get(locale))
                        })
                        .mut_subcommand("exec", |t| t.about(CliMsg::CmdSqlTxExecAbout.get(locale)))
                        .mut_subcommand("commit", |t| {
                            t.about(CliMsg::CmdSqlTxCommitAbout.get(locale))
                        })
                        .mut_subcommand("rollback", |t| {
                            t.about(CliMsg::CmdSqlTxRollbackAbout.get(locale))
                        })
                })
                .mut_subcommand("script", |s| {
                    s.about(CliMsg::CmdSqlScriptAbout.get(locale))
                        .mut_subcommand("submit", |t| {
                            t.about(CliMsg::CmdSqlScriptSubmitAbout.get(locale))
                        })
                        .mut_subcommand("status", |t| {
                            t.about(CliMsg::CmdSqlScriptStatusAbout.get(locale))
                        })
                        .mut_subcommand("cancel", |t| {
                            t.about(CliMsg::CmdSqlScriptCancelAbout.get(locale))
                        })
                })
        })
        .mut_subcommand("meta", |c| {
            c.about(CliMsg::CmdMetaAbout.get(locale))
                .mut_subcommand("namespaces", |s| {
                    s.about(CliMsg::CmdMetaNamespacesAbout.get(locale))
                })
                .mut_subcommand("objects", |s| {
                    s.about(CliMsg::CmdMetaObjectsAbout.get(locale))
                })
                .mut_subcommand("describe", |s| {
                    s.about(CliMsg::CmdMetaDescribeAbout.get(locale))
                })
                .mut_subcommand("ddl", |s| s.about(CliMsg::CmdMetaDdlAbout.get(locale)))
                .mut_subcommand("search", |s| {
                    s.about(CliMsg::CmdMetaSearchAbout.get(locale))
                })
        })
        .mut_subcommand("export", |c| c.about(CliMsg::CmdExportAbout.get(locale)))
        .mut_subcommand("api", |c| c.about(CliMsg::CmdApiAbout.get(locale)))
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Start interactive SQL & metadata REPL
    Repl(ReplArgs),

    /// Show target instance, server version, and authenticated identity
    Status,

    /// Authenticate against a remote ZQL server with a Personal Access Token (PAT)
    Login(LoginArgs),

    /// Remove the stored Personal Access Token from a profile
    Logout,

    /// Manage named remote profiles (~/.config/zql/profiles.json)
    Profile {
        #[command(subcommand)]
        action: ProfileCommand,
    },

    /// Inspect and test database connections
    Conn {
        #[command(subcommand)]
        action: ConnCommand,
    },

    /// Execute SQL queries, mutations, EXPLAIN plans, transactions, and background scripts
    Sql {
        #[command(subcommand)]
        action: SqlCommand,
    },

    /// Browse namespaces, objects, table structure, DDL, and object search
    Meta {
        #[command(subcommand)]
        action: MetaCommand,
    },

    /// Export a table or query result (csv | json | sql | xml | markdown | xlsx)
    Export(ExportArgs),

    /// Raw authenticated REST API escape hatch (/api/* relative paths only)
    Api(ApiArgs),
}

#[derive(Args, Debug, Clone, Default)]
pub struct ReplArgs {
    /// Pre-select a connection on startup (name or numeric ID)
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Pre-select a default schema on startup
    #[arg(long, value_name = "SCHEMA")]
    pub schema: Option<String>,
}

#[derive(Args, Debug, Clone)]
pub struct LoginArgs {
    /// Read Personal Access Token (zql_pat_*) from standard input
    #[arg(long = "token-stdin")]
    pub token_stdin: bool,

    /// Personal Access Token (prefer --token-stdin or interactive prompt in shell history)
    #[arg(long, value_name = "PAT")]
    pub token: Option<String>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ProfileCommand {
    /// List configured profiles
    Ls,

    /// Switch the active default profile (pass `local` to revert to local Desktop discovery)
    Use {
        /// Profile name (or `local`)
        name: String,
    },

    /// Remove a saved profile
    Rm {
        /// Profile name to remove
        name: String,
    },

    /// Configure profile URL, token, custom headers (env:VAR), Basic Auth, or CA/mTLS certs
    Set(ProfileSetArgs),
}

#[derive(Args, Debug, Clone)]
pub struct ProfileSetArgs {
    /// Target profile name
    pub name: String,

    /// Base server URL (creates or updates profile URL)
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    /// Personal Access Token (`zql_pat_*`; prefer `--token-stdin` to avoid shell history/ps exposure)
    #[arg(long, value_name = "PAT")]
    pub token: Option<String>,

    /// Read Personal Access Token (`zql_pat_*`) from standard input
    #[arg(long = "token-stdin")]
    pub token_stdin: bool,

    /// Custom header (`Name=Value` or `Name: Value`; values support `env:VAR`)
    #[arg(long = "header", value_name = "K=V")]
    pub headers: Vec<String>,

    /// Remove all custom headers from this profile
    #[arg(long = "clear-headers")]
    pub clear_headers: bool,

    /// Custom PEM CA certificate file path
    #[arg(long, value_name = "FILE")]
    pub ca: Option<String>,

    /// mTLS client certificate PEM file path
    #[arg(long, value_name = "FILE")]
    pub cert: Option<String>,

    /// mTLS client private key PEM file path
    #[arg(long, value_name = "FILE")]
    pub key: Option<String>,

    /// Gateway HTTP Basic Auth username
    #[arg(long = "basic-user", value_name = "USERNAME")]
    pub basic_user: Option<String>,

    /// Environment variable name holding Gateway Basic Auth password
    #[arg(long = "basic-pass-env", value_name = "ENV_VAR")]
    pub basic_pass_env: Option<String>,

    /// Clear configured Basic Auth
    #[arg(long = "clear-basic-auth")]
    pub clear_basic_auth: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConnCommand {
    /// List accessible database connections
    Ls,

    /// Show connection details and live database server metadata
    Info {
        /// Connection name or numeric ID
        conn: String,
    },

    /// Test database connection connectivity
    Test {
        /// Connection name or numeric ID
        conn: String,
    },
}

#[derive(Subcommand, Debug, Clone)]
pub enum SqlCommand {
    /// Execute a read-only SQL query
    Query(SqlQueryArgs),

    /// Execute a write/DDL statement or SQL script file
    Exec(SqlExecArgs),

    /// Show SQL execution plan (EXPLAIN)
    Explain(SqlExplainArgs),

    /// Manage cross-command manual transactions
    Tx {
        #[command(subcommand)]
        action: TxCommand,
    },

    /// Submit, poll, and cancel background SQL script jobs
    Script {
        #[command(subcommand)]
        action: ScriptCommand,
    },
}

#[derive(Args, Debug, Clone)]
pub struct SqlQueryArgs {
    /// Connection name or numeric ID (optional if --connection is given)
    pub conn: Option<String>,

    /// Connection name or numeric ID
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Inline SQL statement
    #[arg(short = 'c', long, value_name = "SQL")]
    pub sql: Option<String>,

    /// Path to SQL file
    #[arg(short = 'f', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Target schema / database
    #[arg(long, value_name = "SCHEMA")]
    pub schema: Option<String>,

    /// Named parameter binding (`key=val`, repeatable)
    #[arg(long = "param", value_name = "KEY=VAL")]
    pub params: Vec<String>,

    /// Maximum rows to return
    #[arg(long = "max-rows", value_name = "N")]
    pub max_rows: Option<usize>,

    /// Result page number (0-indexed)
    #[arg(long, value_name = "N")]
    pub page: Option<usize>,

    /// Result page size
    #[arg(long, alias = "page-size", value_name = "N")]
    pub size: Option<usize>,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,

    /// Explicitly confirm unscoped UPDATE/DELETE without WHERE
    #[arg(long = "confirm-unscoped", alias = "allow-unbounded-write")]
    pub confirm_unscoped: bool,
}

#[derive(Args, Debug, Clone)]
pub struct SqlExecArgs {
    /// Connection name or numeric ID (optional if --connection is given)
    pub conn: Option<String>,

    /// Connection name or numeric ID
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Inline SQL statement
    #[arg(short = 'c', long, value_name = "SQL")]
    pub sql: Option<String>,

    /// Path to SQL script file
    #[arg(short = 'f', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Custom statement delimiter when executing a SQL script file
    #[arg(long, value_name = "DELIM")]
    pub delimiter: Option<String>,

    /// Confirm synchronous execution of a large SQL script file
    #[arg(long = "allow-large-script")]
    pub allow_large_script: bool,

    /// Target schema / database
    #[arg(long, value_name = "SCHEMA")]
    pub schema: Option<String>,

    /// Named parameter binding (`key=val`, repeatable)
    #[arg(long = "param", value_name = "KEY=VAL")]
    pub params: Vec<String>,

    /// Maximum rows to return
    #[arg(long = "max-rows", value_name = "N")]
    pub max_rows: Option<usize>,

    /// Result page number (0-indexed)
    #[arg(long, value_name = "N")]
    pub page: Option<usize>,

    /// Result page size
    #[arg(long, alias = "page-size", value_name = "N")]
    pub size: Option<usize>,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,

    /// Explicitly confirm unscoped UPDATE/DELETE without WHERE
    #[arg(long = "confirm-unscoped", alias = "allow-unbounded-write")]
    pub confirm_unscoped: bool,
}

#[derive(Args, Debug, Clone)]
pub struct SqlExplainArgs {
    /// Connection name or numeric ID (optional if --connection is given)
    pub conn: Option<String>,

    /// Connection name or numeric ID
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Inline SQL statement
    #[arg(short = 'c', long, value_name = "SQL")]
    pub sql: Option<String>,

    /// Path to SQL file
    #[arg(short = 'f', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Target schema / database
    #[arg(long, value_name = "SCHEMA")]
    pub schema: Option<String>,

    /// Named parameter binding (`key=val`, repeatable)
    #[arg(long = "param", value_name = "KEY=VAL")]
    pub params: Vec<String>,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum TxCommand {
    /// Begin a manual transaction and return its UUID
    Begin {
        /// Connection name or numeric ID (optional if --connection is given)
        conn: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Target schema / database
        #[arg(long, value_name = "SCHEMA")]
        schema: Option<String>,

        /// Production safety confirmation (must match connection name)
        #[arg(
            long = "confirm-prod",
            alias = "confirm-production",
            value_name = "NAME"
        )]
        confirm_prod: Option<String>,
    },

    /// Inspect the active transaction for a connection
    Status {
        /// Connection name or numeric ID (optional if --connection is given)
        conn: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,
    },

    /// Execute SQL inside an open transaction
    Exec {
        /// Transaction UUID returned by `zql sql tx begin`
        id: String,

        /// Optional connection name or numeric ID (auto-detected if omitted when binding --param)
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Inline SQL statement
        #[arg(short = 'c', long, value_name = "SQL")]
        sql: Option<String>,

        /// Path to SQL file
        #[arg(short = 'f', long, value_name = "FILE")]
        file: Option<String>,

        /// Named parameter binding (`key=val`, repeatable)
        #[arg(long = "param", value_name = "KEY=VAL")]
        params: Vec<String>,

        /// Maximum rows to return per query
        #[arg(long = "max-rows", value_name = "N")]
        max_rows: Option<usize>,

        /// Explicitly confirm unscoped UPDATE/DELETE without WHERE
        #[arg(long = "confirm-unscoped", alias = "allow-unbounded-write")]
        confirm_unscoped: bool,
    },

    /// Commit an open transaction
    Commit {
        /// Transaction UUID
        id: String,
    },

    /// Rollback an open transaction
    Rollback {
        /// Transaction UUID
        id: String,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScriptTxModeArg {
    Autocommit,
    Script,
}

impl ScriptTxModeArg {
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Autocommit => "AUTOCOMMIT",
            Self::Script => "SCRIPT",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScriptEofArg {
    Commit,
    Rollback,
}

impl ScriptEofArg {
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Commit => "COMMIT",
            Self::Rollback => "ROLLBACK",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScriptOnErrorArg {
    Stop,
    Continue,
}

impl ScriptOnErrorArg {
    pub const fn as_api_str(self) -> &'static str {
        match self {
            Self::Stop => "STOP",
            Self::Continue => "CONTINUE",
        }
    }
}

#[derive(Subcommand, Debug, Clone)]
pub enum ScriptCommand {
    /// Submit a background SQL script job
    Submit(ScriptSubmitArgs),

    /// Query background SQL script status
    Status {
        /// Script job ID
        id: String,

        /// Poll until the script reaches a terminal state
        #[arg(long)]
        wait: bool,

        /// Polling interval in milliseconds when --wait is enabled
        #[arg(long = "poll-interval-ms", default_value_t = 1000)]
        poll_interval_ms: u64,
    },

    /// Request cancellation of a running background SQL script
    Cancel {
        /// Script job ID
        id: String,
    },
}

#[derive(Args, Debug, Clone)]
pub struct ScriptSubmitArgs {
    /// Connection name or numeric ID (optional if --connection is given)
    pub conn: Option<String>,

    /// Connection name or numeric ID
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Inline script text
    #[arg(short = 'c', long, value_name = "SQL")]
    pub sql: Option<String>,

    /// Path to SQL script file
    #[arg(short = 'f', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Custom statement delimiter
    #[arg(long, value_name = "DELIM")]
    pub delimiter: Option<String>,

    /// Script transaction mode: autocommit | script
    #[arg(long = "tx-mode", alias = "transaction-mode", value_enum)]
    pub tx_mode: Option<ScriptTxModeArg>,

    /// End-of-file action when --tx-mode script is used: commit | rollback
    #[arg(long = "end-of-file", value_enum)]
    pub end_of_file: Option<ScriptEofArg>,

    /// Error handling policy: stop | continue
    #[arg(long = "on-error", value_enum)]
    pub on_error: Option<ScriptOnErrorArg>,

    /// Wait for script completion by polling status
    #[arg(long)]
    pub wait: bool,

    /// Polling interval in milliseconds when --wait is enabled
    #[arg(long = "poll-interval-ms", default_value_t = 1000)]
    pub poll_interval_ms: u64,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,

    /// Explicitly confirm unscoped UPDATE/DELETE without WHERE
    #[arg(long = "confirm-unscoped", alias = "allow-unbounded-write")]
    pub confirm_unscoped: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum MetaCommand {
    /// List database namespaces / schemas / catalogs
    Namespaces {
        /// Connection name or numeric ID (optional if --connection is given)
        conn: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,
    },

    /// List tables, views, and other objects
    Objects {
        /// Connection name or numeric ID (optional if --connection is given)
        conn: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Filter by schema name
        #[arg(long, value_name = "SCHEMA")]
        schema: Option<String>,

        /// Filter by object type (e.g. table, view)
        #[arg(long = "type", value_name = "TYPE")]
        object_type: Option<String>,

        /// Filter by keyword
        #[arg(long, value_name = "KEYWORD")]
        keyword: Option<String>,

        /// Page number (0-indexed)
        #[arg(long, value_name = "N")]
        page: Option<usize>,

        /// Page size
        #[arg(long, alias = "page-size", value_name = "N")]
        size: Option<usize>,
    },

    /// Describe columns, keys, and indexes of a table or view
    Describe {
        /// `<conn>` (or `<object>` when `--connection` is provided)
        first: String,

        /// `<object>` (when `<conn>` is passed positionally)
        second: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Explicit schema name
        #[arg(long, value_name = "SCHEMA")]
        schema: Option<String>,
    },

    /// Fetch DDL statement for a table, view, or object
    Ddl {
        /// `<conn>` (or `<object>` when `--connection` is provided)
        first: String,

        /// `<object>` (when `<conn>` is passed positionally)
        second: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Explicit schema name
        #[arg(long, value_name = "SCHEMA")]
        schema: Option<String>,
    },

    /// Search database objects by keyword
    Search {
        /// `<conn>` (or `<keyword>` when `--connection` is provided)
        first: String,

        /// `<keyword>` (when `<conn>` is passed positionally)
        second: Option<String>,

        /// Connection name or numeric ID
        #[arg(long = "connection", alias = "conn", value_name = "CONN")]
        connection: Option<String>,

        /// Filter by schema name
        #[arg(long, value_name = "SCHEMA")]
        schema: Option<String>,

        /// Maximum number of search hits
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
}

#[derive(Args, Debug, Clone)]
pub struct ExportArgs {
    /// Connection name or numeric ID (optional if --connection is given)
    pub conn: Option<String>,

    /// Connection name or numeric ID
    #[arg(long = "connection", alias = "conn", value_name = "CONN")]
    pub connection: Option<String>,

    /// Export a table directly (optionally `schema.table`)
    #[arg(long, value_name = "TABLE")]
    pub table: Option<String>,

    /// Inline SQL query to export
    #[arg(short = 'c', long, value_name = "SQL")]
    pub sql: Option<String>,

    /// Read SQL query from file
    #[arg(short = 'f', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Target schema name
    #[arg(long, value_name = "SCHEMA")]
    pub schema: Option<String>,

    /// Export format: csv | json | sql | xml | markdown | xlsx (overrides global --format)
    #[arg(long = "export-format", value_name = "FORMAT")]
    pub export_format: Option<String>,

    /// Target table name for SQL INSERT exports
    #[arg(long = "target-table", value_name = "TABLE")]
    pub target_table: Option<String>,

    /// Output file path (writes to stdout if omitted)
    #[arg(short = 'o', long = "out", alias = "output", value_name = "FILE")]
    pub out: Option<String>,

    /// Prepend UTF-8 BOM when exporting CSV
    #[arg(long)]
    pub bom: bool,

    /// Maximum rows to export
    #[arg(long = "max-rows", value_name = "N")]
    pub max_rows: Option<usize>,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,
}

#[derive(Args, Debug, Clone)]
pub struct ApiArgs {
    /// HTTP method: GET | POST | PUT | PATCH | DELETE | HEAD
    pub method: String,

    /// Relative API path (must start with `/api/`)
    pub path: String,

    /// Raw JSON body string or `@path/to/file.json`
    #[arg(long, value_name = "JSON_OR_AT_FILE")]
    pub data: Option<String>,

    /// JSON body field (`key=value`, repeatable)
    #[arg(short = 'f', long = "field", value_name = "K=V")]
    pub fields: Vec<String>,

    /// Custom HTTP request header (`Name: Value` or `Name=Value`, supports `env:VAR`, repeatable)
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// Production safety confirmation (must match connection name)
    #[arg(
        long = "confirm-prod",
        alias = "confirm-production",
        value_name = "NAME"
    )]
    pub confirm_prod: Option<String>,
}
