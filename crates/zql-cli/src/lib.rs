pub mod cli;
pub mod client;
pub mod commands;
pub mod config;
pub mod errors;
pub mod format;
pub mod i18n;
pub mod repl;
pub mod types;

use clap::FromArgMatches;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::IsTerminal;
use std::time::Duration;
use zql_core::i18n::Locale;

use crate::cli::{Cli, Command, ConnCommand, ProfileCommand, ReplArgs, localized_command};
use crate::client::{ApiClient, ensure_rustls_provider};
use crate::commands::CommandContext;
use crate::commands::api::handle_api;
use crate::commands::auth::{
    handle_login, handle_logout, handle_profile_ls, handle_profile_rm, handle_profile_set,
    handle_profile_use,
};
use crate::commands::completions::handle_completions;
use crate::commands::conn::{handle_conn_info, handle_conn_ls, handle_conn_test};
use crate::commands::diff::handle_diff_command;
use crate::commands::export::handle_export;
use crate::commands::meta::handle_meta_command;
use crate::commands::snapshot::handle_snapshot_command;
use crate::commands::sql::handle_sql_command_with_format;
use crate::commands::status::handle_status;
use crate::config::instance::{TargetOptions, resolve_instance};
use crate::config::profiles::resolve_profiles_path_with;
use crate::errors::{CliResult, ExitCode};
use crate::format::{format_error_output, resolve_output_format};
use crate::i18n::{prescan_locale_for_clap, resolve_cli_locale_with};
use crate::repl::run_repl;
use crate::types::OutputFormat;

/// Main CLI execution entrypoint returning a standardized `ExitCode`.
pub async fn run_from_args<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    ensure_rustls_provider();

    let raw_args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let env: HashMap<String, String> = std::env::vars().collect();
    let system_tags: Vec<String> = sys_locale::get_locales().collect();

    let pre_locale = prescan_locale_for_clap(&raw_args, &env, &system_tags);
    let mut cmd = localized_command(pre_locale);

    let cli = match cmd
        .try_get_matches_from_mut(&raw_args)
        .and_then(|matches| Cli::from_arg_matches(&matches))
    {
        Ok(parsed) => parsed,
        Err(err) => {
            let exit_code = if err.exit_code() == 0 {
                ExitCode::Ok
            } else {
                ExitCode::UsageError
            };
            let _ = err.print();
            return exit_code;
        }
    };

    let is_stdout_tty = std::io::stdout().is_terminal();
    let is_stdin_tty = std::io::stdin().is_terminal();

    let fallback_format = cli
        .format
        .as_deref()
        .and_then(|raw| OutputFormat::parse(raw).ok())
        .unwrap_or_else(|| resolve_output_format(None, is_stdout_tty));

    let locale = match resolve_cli_locale_with(cli.lang.as_deref(), &env, &system_tags) {
        Ok(loc) => loc,
        Err(err) => {
            eprintln!("{}", format_error_output(&err, fallback_format));
            return err.exit_code;
        }
    };
    zql_core::i18n::set_default_locale(locale);

    match dispatch_cli(&cli, &env, locale, is_stdout_tty, is_stdin_tty).await {
        Ok(()) => ExitCode::Ok,
        Err(err) => {
            eprintln!("{}", format_error_output(&err, fallback_format));
            err.exit_code
        }
    }
}

async fn dispatch_cli(
    cli: &Cli,
    env: &HashMap<String, String>,
    locale: Locale,
    is_stdout_tty: bool,
    is_stdin_tty: bool,
) -> CliResult<()> {
    let profiles_path = resolve_profiles_path_with(env, None);
    let timeout = Duration::from_secs(cli.timeout.max(1));

    // Commands that do not require resolving an existing target instance
    match &cli.command {
        Some(Command::Login(args)) => {
            return handle_login(
                cli.server.as_deref(),
                cli.profile.as_deref(),
                args,
                &profiles_path,
                timeout,
                cli.quiet,
                env,
                locale,
            )
            .await;
        }
        Some(Command::Logout) => {
            return handle_logout(cli.profile.as_deref(), &profiles_path, cli.quiet);
        }
        Some(Command::Profile { action }) => {
            return match action {
                ProfileCommand::Ls => {
                    let fmt = resolve_cli_format(cli.format.as_deref(), is_stdout_tty)?;
                    handle_profile_ls(fmt, &profiles_path)
                }
                ProfileCommand::Use { name } => handle_profile_use(name, &profiles_path, cli.quiet),
                ProfileCommand::Rm { name } => handle_profile_rm(name, &profiles_path, cli.quiet),
                ProfileCommand::Set(args) => handle_profile_set(args, &profiles_path, cli.quiet),
            };
        }
        Some(Command::Completions(args)) => {
            return handle_completions(args.shell, locale);
        }
        None if !(is_stdin_tty && is_stdout_tty) => {
            let mut cmd = localized_command(locale);
            let _ = cmd.print_help();
            println!();
            return Ok(());
        }
        _ => {}
    }

    let is_export = matches!(cli.command, Some(Command::Export(_)));
    let explicit_format = if is_export {
        None
    } else {
        match cli.format.as_deref() {
            Some(r) => Some(OutputFormat::parse(r)?),
            None => None,
        }
    };
    let format = resolve_output_format(explicit_format, is_stdout_tty);

    let target_opts = TargetOptions {
        profile: cli.profile.clone(),
        server: cli.server.clone(),
    };
    let instance = resolve_instance(&target_opts, env, Some(&profiles_path))?;
    let client = ApiClient::new_with_locale(instance, timeout, cli.quiet, env.clone(), locale)?;
    let ctx = CommandContext {
        client,
        format,
        quiet: cli.quiet,
        profiles_path,
        env: env.clone(),
    };

    match &cli.command {
        None => run_repl(&ctx, &ReplArgs::default()).await,
        Some(Command::Repl(args)) => run_repl(&ctx, args).await,
        Some(Command::Status) => handle_status(&ctx).await,
        Some(Command::Conn { action }) => match action {
            ConnCommand::Ls => handle_conn_ls(&ctx).await,
            ConnCommand::Info { conn } => handle_conn_info(&ctx, conn).await,
            ConnCommand::Test { conn } => handle_conn_test(&ctx, conn).await,
        },
        Some(Command::Sql { action }) => {
            handle_sql_command_with_format(&ctx, action, explicit_format).await
        }
        Some(Command::Meta { action }) => handle_meta_command(&ctx, action).await,
        Some(Command::Export(args)) => handle_export(&ctx, args, cli.format.as_deref()).await,
        Some(Command::Diff { action }) => handle_diff_command(&ctx, action).await,
        Some(Command::Snapshot { action }) => handle_snapshot_command(&ctx, action).await,
        Some(Command::Api(args)) => handle_api(&ctx, args).await,
        // Handled above before target resolution; kept exhaustive without `unreachable!()`.
        Some(
            Command::Login(_)
            | Command::Logout
            | Command::Profile { .. }
            | Command::Completions(_),
        ) => Ok(()),
    }
}

fn resolve_cli_format(raw: Option<&str>, is_stdout_tty: bool) -> CliResult<OutputFormat> {
    let explicit = match raw {
        Some(r) => Some(OutputFormat::parse(r)?),
        None => None,
    };
    Ok(resolve_output_format(explicit, is_stdout_tty))
}
