use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;
use uuid::Uuid;
use zql_core::i18n::Locale;

use crate::cli::{
    ScriptCommand, ScriptSubmitArgs, ScriptTxModeArg, SqlCommand, SqlExecArgs, SqlExplainArgs,
    SqlQueryArgs, TxCommand,
};
use crate::client::{ApiClient, RequestOptions, encode_query_component};
use crate::commands::{
    CommandContext, bind_sql_params_for_db, params_to_json_map, parse_sql_params, read_sql_input,
    resolve_conn_arg, resolve_connection,
};
use crate::errors::{CliError, CliResult};
use crate::format::{format_key_value, format_tabular};
use crate::i18n::{self, CliMsg};
use crate::types::{
    ActiveTransactionResponseDto, ConnectionDto, OutputFormat, SqlFileTaskDto, SqlResultDto,
    SqlScriptResultDto, SqlTransactionDto,
};

const CANCEL_REQUEST_TIMEOUT_SECS: u64 = 5;

/// Best-effort server-side cancel call: `POST /api/sql/executions/{execution_id}/cancel`.
pub async fn cancel_server_execution(client: &ApiClient, execution_id: &str) {
    let encoded_id = encode_query_component(execution_id);
    let path = format!("/api/sql/executions/{encoded_id}/cancel");
    let mut cancel_opts = RequestOptions::post();
    cancel_opts.timeout = Some(Duration::from_secs(CANCEL_REQUEST_TIMEOUT_SECS));
    let _ = client.request_raw(&path, &cancel_opts).await;
}

/// Execute a cancellable SQL JSON request that listens for `tokio::signal::ctrl_c()` and client
/// timeout. On either trigger, immediately calls `POST /api/sql/executions/{execution_id}/cancel`
/// before returning the preserved exit code (`Interrupted = 130` or `Unreachable = 5`).
pub async fn request_json_cancellable<T: DeserializeOwned>(
    client: &ApiClient,
    api_path: &str,
    opts: &RequestOptions,
    execution_id: &str,
) -> CliResult<T> {
    request_json_with_cancel_signal(client, api_path, opts, execution_id, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// Testable core of `request_json_cancellable` taking an injectable cancellation signal future.
pub async fn request_json_with_cancel_signal<T, F>(
    client: &ApiClient,
    api_path: &str,
    opts: &RequestOptions,
    execution_id: &str,
    cancel_signal: F,
) -> CliResult<T>
where
    T: DeserializeOwned,
    F: Future<Output = ()>,
{
    let effective_timeout = opts.timeout.unwrap_or(client.timeout);
    let req_fut = client.request_json::<T>(api_path, opts);
    tokio::pin!(req_fut);
    tokio::pin!(cancel_signal);

    tokio::select! {
        res = &mut req_fut => {
            if let Err(ref err) = res
                && err.code == "REQUEST_TIMEOUT"
            {
                cancel_server_execution(client, execution_id).await;
            }
            res
        }
        _ = &mut cancel_signal => {
            cancel_server_execution(client, execution_id).await;
            Err(CliError::interrupted(
                "INTERRUPTED",
                CliMsg::InterruptedByCtrlC.get(client.locale),
            ))
        }
        _ = tokio::time::sleep(effective_timeout) => {
            cancel_server_execution(client, execution_id).await;
            Err(CliError::unreachable(
                "REQUEST_TIMEOUT",
                i18n::format_request_timeout_cancelled(effective_timeout.as_secs(), client.locale),
            ))
        }
    }
}

pub async fn handle_sql_command(ctx: &CommandContext, action: &SqlCommand) -> CliResult<()> {
    match action {
        SqlCommand::Query(args) => handle_sql_query(ctx, args).await,
        SqlCommand::Exec(args) => handle_sql_exec(ctx, args).await,
        SqlCommand::Explain(args) => handle_sql_explain(ctx, args).await,
        SqlCommand::Tx { action } => handle_tx_command(ctx, action).await,
        SqlCommand::Script { action } => handle_script_command(ctx, action).await,
    }
}

pub async fn handle_sql_query(ctx: &CommandContext, args: &SqlQueryArgs) -> CliResult<()> {
    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let raw_sql = read_sql_input(args.sql.as_deref(), args.file.as_deref(), true)?;
    let params = parse_sql_params(&args.params)?;
    execute_sql_query_with_params(
        ctx,
        &conn_ref,
        &raw_sql,
        if params.is_empty() {
            None
        } else {
            Some(&params)
        },
        args.schema.as_deref(),
        args.max_rows,
        args.page,
        args.size,
        args.confirm_prod.as_deref(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_sql_query_inner(
    ctx: &CommandContext,
    conn_ref: &str,
    sql: &str,
    schema: Option<&str>,
    max_rows: Option<usize>,
    page: Option<usize>,
    size: Option<usize>,
    confirm_prod: Option<&str>,
) -> CliResult<()> {
    execute_sql_query_with_params(
        ctx,
        conn_ref,
        sql,
        None,
        schema,
        max_rows,
        page,
        size,
        confirm_prod,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_sql_query_with_params(
    ctx: &CommandContext,
    conn_ref: &str,
    sql: &str,
    params: Option<&BTreeMap<String, String>>,
    schema: Option<&str>,
    max_rows: Option<usize>,
    page: Option<usize>,
    size: Option<usize>,
    confirm_prod: Option<&str>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let execution_id = Uuid::new_v4().to_string();

    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("sql".into(), json!(sql));
    body.insert("executionId".into(), json!(execution_id));
    if let Some(p) = params
        && !p.is_empty()
    {
        body.insert("params".into(), Value::Object(params_to_json_map(p)));
    }
    if let Some(s) = schema {
        body.insert("schemaName".into(), json!(s));
    }
    let effective_size = size.or(max_rows);
    if let Some(mr) = effective_size {
        body.insert("maxRows".into(), json!(mr));
        body.insert("pageSize".into(), json!(mr));
    }
    if let Some(p) = page {
        body.insert("page".into(), json!(p));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = confirm_prod.map(ToOwned::to_owned);

    let result: SqlResultDto =
        request_json_cancellable(&ctx.client, "/api/sql/query", &opts, &execution_id).await?;
    render_sql_result(ctx, &result);
    Ok(())
}

pub async fn handle_sql_exec(ctx: &CommandContext, args: &SqlExecArgs) -> CliResult<()> {
    let locale = ctx.locale();
    if args.file.is_none() && (args.delimiter.is_some() || args.allow_large_script) {
        return Err(CliError::usage(
            "SQL_FILE_REQUIRED",
            CliMsg::SqlFileRequiredForFlags.get(locale),
        ));
    }
    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let raw_sql = read_sql_input(args.sql.as_deref(), args.file.as_deref(), true)?;
    let params = parse_sql_params(&args.params)?;

    if args.file.is_none() && is_bare_tx_control(&raw_sql) {
        return Err(CliError::usage(
            "TRANSACTION_ID_REQUIRED",
            CliMsg::TxManualHintCli.get(locale),
        ));
    }

    let connection = resolve_connection(&ctx.client, &conn_ref).await?;
    let execution_id = Uuid::new_v4().to_string();

    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("executionId".into(), json!(execution_id));
    body.insert(
        "unscopedMutationConfirmed".into(),
        json!(args.confirm_unscoped),
    );
    if let Some(s) = &args.schema {
        body.insert("schemaName".into(), json!(s));
    }
    let effective_size = args.size.or(args.max_rows);
    if let Some(mr) = effective_size {
        body.insert("maxRows".into(), json!(mr));
        body.insert("pageSize".into(), json!(mr));
    }
    if let Some(p) = args.page {
        body.insert("page".into(), json!(p));
    }

    let mut opts = RequestOptions::post();
    opts.production_confirmation = args.confirm_prod.clone();

    if args.file.is_some() {
        let bound_sql = bind_sql_params_for_db(&raw_sql, &params, Some(&connection.db_type));
        body.insert("sql".into(), json!(bound_sql));
        if let Some(delim) = &args.delimiter {
            body.insert("delimiterMode".into(), json!("CUSTOM"));
            body.insert("delimiter".into(), json!(delim));
        }
        body.insert(
            "largeScriptConfirmed".into(),
            json!(args.allow_large_script),
        );
        opts.json_body = Some(Value::Object(body));
        let script: SqlScriptResultDto =
            request_json_cancellable(&ctx.client, "/api/sql/execute-script", &opts, &execution_id)
                .await?;
        render_sql_script_result(ctx, &script, true)?;
        return Ok(());
    }

    body.insert("sql".into(), json!(raw_sql));
    if !params.is_empty() {
        body.insert("params".into(), Value::Object(params_to_json_map(&params)));
    }
    opts.json_body = Some(Value::Object(body));
    // 带页码的单条语句使用只读分页入口，由服务端按实际页大小计算偏移。
    let path = if args.page.is_some() {
        "/api/sql/query"
    } else {
        "/api/sql/execute"
    };
    let result: SqlResultDto =
        request_json_cancellable(&ctx.client, path, &opts, &execution_id).await?;
    render_sql_result(ctx, &result);
    Ok(())
}

pub async fn execute_sql_exec_inline(
    ctx: &CommandContext,
    conn_ref: &str,
    sql: &str,
    schema: Option<&str>,
    confirm_prod: Option<&str>,
    confirm_unscoped: bool,
) -> CliResult<()> {
    if is_bare_tx_control(sql) {
        return Err(CliError::usage(
            "TRANSACTION_ID_REQUIRED",
            CliMsg::TxManualHintRepl.get(ctx.locale()),
        ));
    }
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let execution_id = Uuid::new_v4().to_string();
    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("sql".into(), json!(sql));
    body.insert("executionId".into(), json!(execution_id));
    body.insert("unscopedMutationConfirmed".into(), json!(confirm_unscoped));
    if let Some(s) = schema {
        body.insert("schemaName".into(), json!(s));
    }
    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = confirm_prod.map(ToOwned::to_owned);
    let result: SqlResultDto =
        request_json_cancellable(&ctx.client, "/api/sql/execute", &opts, &execution_id).await?;
    render_sql_result(ctx, &result);
    Ok(())
}

pub async fn handle_sql_explain(ctx: &CommandContext, args: &SqlExplainArgs) -> CliResult<()> {
    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let raw_sql = read_sql_input(args.sql.as_deref(), args.file.as_deref(), true)?;
    let params = parse_sql_params(&args.params)?;
    let connection = resolve_connection(&ctx.client, &conn_ref).await?;
    let sql = bind_sql_params_for_db(&raw_sql, &params, Some(&connection.db_type));
    let execution_id = Uuid::new_v4().to_string();
    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("sql".into(), json!(sql));
    body.insert("executionId".into(), json!(execution_id));
    if let Some(s) = args.schema.as_deref() {
        body.insert("schemaName".into(), json!(s));
    }
    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = args.confirm_prod.clone();

    let result: SqlResultDto =
        request_json_cancellable(&ctx.client, "/api/sql/explain", &opts, &execution_id).await?;
    render_sql_result(ctx, &result);
    Ok(())
}

pub async fn execute_sql_explain_inner(
    ctx: &CommandContext,
    conn_ref: &str,
    sql: &str,
    schema: Option<&str>,
    confirm_prod: Option<&str>,
) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let execution_id = Uuid::new_v4().to_string();
    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("sql".into(), json!(sql));
    body.insert("executionId".into(), json!(execution_id));
    if let Some(s) = schema {
        body.insert("schemaName".into(), json!(s));
    }
    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = confirm_prod.map(ToOwned::to_owned);

    let result: SqlResultDto =
        request_json_cancellable(&ctx.client, "/api/sql/explain", &opts, &execution_id).await?;
    render_sql_result(ctx, &result);
    Ok(())
}

// ---------------------------------------------------------------------------
// Manual Transactions (`zql sql tx`)
// ---------------------------------------------------------------------------

pub async fn handle_tx_command(ctx: &CommandContext, action: &TxCommand) -> CliResult<()> {
    match action {
        TxCommand::Begin {
            conn,
            connection,
            schema,
            confirm_prod,
        } => {
            let conn_ref = resolve_conn_arg(conn.as_deref(), connection.as_deref())?;
            let tx = tx_begin(ctx, &conn_ref, schema.as_deref(), confirm_prod.as_deref()).await?;
            render_transaction(ctx, Some(&tx));
            Ok(())
        }
        TxCommand::Status { conn, connection } => {
            let conn_ref = resolve_conn_arg(conn.as_deref(), connection.as_deref())?;
            let tx = tx_status(ctx, &conn_ref).await?;
            render_transaction(ctx, tx.as_ref());
            Ok(())
        }
        TxCommand::Exec {
            id,
            connection,
            sql,
            file,
            params,
            max_rows,
            confirm_unscoped,
        } => {
            let raw_sql = read_sql_input(sql.as_deref(), file.as_deref(), true)?;
            let parsed_params = parse_sql_params(params)?;
            let bound = if parsed_params.is_empty() {
                raw_sql
            } else {
                validate_tx_path(id, ctx.locale())?;
                let db_type = resolve_tx_db_type(ctx, id, connection.as_deref()).await?;
                bind_sql_params_for_db(&raw_sql, &parsed_params, db_type.as_deref())
            };
            tx_exec(ctx, id, &bound, *max_rows, *confirm_unscoped).await
        }
        TxCommand::Commit { id } => {
            let tx = tx_commit(ctx, id).await?;
            render_transaction(ctx, Some(&tx));
            Ok(())
        }
        TxCommand::Rollback { id } => {
            let tx = tx_rollback(ctx, id).await?;
            render_transaction(ctx, Some(&tx));
            Ok(())
        }
    }
}

async fn resolve_tx_db_type(
    ctx: &CommandContext,
    tx_id: &str,
    explicit_conn: Option<&str>,
) -> CliResult<Option<String>> {
    if let Some(conn_ref) = explicit_conn {
        let conn = resolve_connection(&ctx.client, conn_ref).await?;
        return Ok(Some(conn.db_type));
    }

    let connections: Vec<ConnectionDto> = ctx
        .client
        .request_json("/api/connections", &RequestOptions::get())
        .await?;

    for conn in connections {
        let resp: CliResult<ActiveTransactionResponseDto> = ctx
            .client
            .request_json(
                &format!("/api/sql/transactions/active?connectionId={}", conn.id),
                &RequestOptions::get(),
            )
            .await;
        if let Ok(active) = resp
            && active.transaction.as_ref().is_some_and(|tx| tx.id == tx_id)
        {
            return Ok(Some(conn.db_type));
        }
    }

    Ok(None)
}

pub async fn tx_begin(
    ctx: &CommandContext,
    conn_ref: &str,
    schema: Option<&str>,
    confirm_prod: Option<&str>,
) -> CliResult<SqlTransactionDto> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    if let Some(s) = schema {
        body.insert("schemaName".into(), json!(s));
    }
    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = confirm_prod.map(ToOwned::to_owned);
    ctx.client
        .request_json("/api/sql/transactions", &opts)
        .await
}

pub async fn tx_status(
    ctx: &CommandContext,
    conn_ref: &str,
) -> CliResult<Option<SqlTransactionDto>> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let resp: ActiveTransactionResponseDto = ctx
        .client
        .request_json(
            &format!(
                "/api/sql/transactions/active?connectionId={}",
                connection.id
            ),
            &RequestOptions::get(),
        )
        .await?;
    Ok(resp.transaction)
}

pub async fn tx_exec(
    ctx: &CommandContext,
    id: &str,
    sql: &str,
    max_rows: Option<usize>,
    confirm_unscoped: bool,
) -> CliResult<()> {
    let path = format!("{}/execute", validate_tx_path(id, ctx.locale())?);
    let mut body = Map::new();
    body.insert("sql".into(), json!(sql));
    body.insert("unscopedMutationConfirmed".into(), json!(confirm_unscoped));
    if let Some(mr) = max_rows {
        body.insert("maxRows".into(), json!(mr));
    }
    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    let result: SqlScriptResultDto = ctx.client.request_json(&path, &opts).await?;
    render_sql_script_result(ctx, &result, false)
}

pub async fn tx_commit(ctx: &CommandContext, id: &str) -> CliResult<SqlTransactionDto> {
    let path = format!("{}/commit", validate_tx_path(id, ctx.locale())?);
    ctx.client
        .request_json(&path, &RequestOptions::post())
        .await
}

pub async fn tx_rollback(ctx: &CommandContext, id: &str) -> CliResult<SqlTransactionDto> {
    let path = format!("{}/rollback", validate_tx_path(id, ctx.locale())?);
    ctx.client
        .request_json(&path, &RequestOptions::post())
        .await
}

fn validate_tx_path(id: &str, locale: Locale) -> CliResult<String> {
    if Uuid::parse_str(id).is_err() {
        return Err(CliError::usage(
            "INVALID_TRANSACTION_ID",
            i18n::format_invalid_tx_uuid(id, locale),
        ));
    }
    Ok(format!("/api/sql/transactions/{id}"))
}

fn render_transaction(ctx: &CommandContext, tx: Option<&SqlTransactionDto>) {
    let locale = ctx.locale();
    let Some(t) = tx else {
        if ctx.format == OutputFormat::Table {
            println!("{}", CliMsg::NoActiveTransaction.get(locale));
        } else {
            let raw = json!({ "transaction": null });
            println!("{}", format_key_value(ctx.format, &[], Some(&raw)));
        }
        return;
    };

    let is_table = ctx.format == OutputFormat::Table;
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_table {
            msg.get(locale).to_string()
        } else {
            machine.to_string()
        }
    };

    let entries = vec![
        (key(CliMsg::ColTxId, "id"), json!(t.id)),
        (
            key(CliMsg::ColConnectionId, "connectionId"),
            json!(t.connection_id),
        ),
        (key(CliMsg::ColSchema, "schemaName"), json!(t.schema_name)),
        (key(CliMsg::ColStartedAt, "startedAt"), json!(t.started_at)),
        (
            key(CliMsg::ColLastUsedAt, "lastUsedAt"),
            json!(t.last_used_at),
        ),
        (
            key(CliMsg::ColStatementCount, "statementCount"),
            json!(t.statement_count),
        ),
        (
            key(CliMsg::ColIdleTimeoutSeconds, "idleTimeoutSeconds"),
            json!(t.idle_timeout_seconds),
        ),
    ];
    let raw = serde_json::to_value(t).ok();
    println!("{}", format_key_value(ctx.format, &entries, raw.as_ref()));
}

// ---------------------------------------------------------------------------
// Background SQL Scripts (`zql sql script`)
// ---------------------------------------------------------------------------

pub async fn handle_script_command(ctx: &CommandContext, action: &ScriptCommand) -> CliResult<()> {
    let locale = ctx.locale();
    match action {
        ScriptCommand::Submit(args) => handle_script_submit(ctx, args).await,
        ScriptCommand::Status {
            id,
            wait,
            poll_interval_ms,
        } => {
            validate_script_task_id(id, locale)?;
            let mut task: SqlFileTaskDto = ctx
                .client
                .request_json(
                    &format!("/api/sql-file-executions/{id}"),
                    &RequestOptions::get(),
                )
                .await?;
            if *wait {
                task = poll_script_until_done(ctx, task, *poll_interval_ms).await?;
            }
            render_script_task(ctx, &task);
            if *wait && is_script_task_unsuccessful(&task) {
                return Err(CliError::execution(
                    "SCRIPT_EXECUTION_FAILED",
                    task.message
                        .unwrap_or_else(|| i18n::format_script_ended_status(&task.status, locale)),
                ));
            }
            Ok(())
        }
        ScriptCommand::Cancel { id } => {
            validate_script_task_id(id, locale)?;
            let task: SqlFileTaskDto = ctx
                .client
                .request_json(
                    &format!("/api/sql-file-executions/{id}/cancel"),
                    &RequestOptions::post(),
                )
                .await?;
            render_script_task(ctx, &task);
            Ok(())
        }
    }
}

async fn handle_script_submit(ctx: &CommandContext, args: &ScriptSubmitArgs) -> CliResult<()> {
    let locale = ctx.locale();
    if args.end_of_file.is_some() && args.tx_mode != Some(ScriptTxModeArg::Script) {
        return Err(CliError::usage(
            "SCRIPT_MODE_REQUIRED",
            CliMsg::ScriptModeRequiredForEof.get(locale),
        ));
    }

    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let sql = read_sql_input(args.sql.as_deref(), args.file.as_deref(), true)?;
    let connection = resolve_connection(&ctx.client, &conn_ref).await?;

    let mut body = Map::new();
    body.insert("connectionId".into(), json!(connection.id));
    body.insert("sql".into(), json!(sql));
    body.insert(
        "unscopedMutationConfirmed".into(),
        json!(args.confirm_unscoped),
    );
    if let Some(delim) = &args.delimiter {
        body.insert("delimiterMode".into(), json!("CUSTOM"));
        body.insert("delimiter".into(), json!(delim));
    }
    if let Some(mode) = args.tx_mode {
        body.insert("transactionMode".into(), json!(mode.as_api_str()));
    }
    if let Some(eof) = args.end_of_file {
        body.insert("endOfFileAction".into(), json!(eof.as_api_str()));
    }
    if let Some(on_err) = args.on_error {
        body.insert("onError".into(), json!(on_err.as_api_str()));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));
    opts.production_confirmation = args.confirm_prod.clone();

    let mut task: SqlFileTaskDto = ctx
        .client
        .request_json("/api/sql-file-executions/scripts", &opts)
        .await?;

    if args.wait && !is_script_task_terminal(&task) {
        task = poll_script_until_done(ctx, task, args.poll_interval_ms).await?;
    }

    render_script_task(ctx, &task);
    if is_script_task_unsuccessful(&task) {
        return Err(CliError::execution(
            "SCRIPT_SUBMIT_FAILED",
            task.message
                .unwrap_or_else(|| i18n::format_bg_script_failed(&task.status, locale)),
        ));
    }
    Ok(())
}

async fn poll_script_until_done(
    ctx: &CommandContext,
    task: SqlFileTaskDto,
    poll_interval_ms: u64,
) -> CliResult<SqlFileTaskDto> {
    poll_script_until_done_with_signal(ctx, task, poll_interval_ms, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// Testable core of background script polling supporting Ctrl-C interruption (`ExitCode::Interrupted`).
pub async fn poll_script_until_done_with_signal<F>(
    ctx: &CommandContext,
    mut task: SqlFileTaskDto,
    poll_interval_ms: u64,
    cancel_signal: F,
) -> CliResult<SqlFileTaskDto>
where
    F: Future<Output = ()>,
{
    let interval = Duration::from_millis(poll_interval_ms.clamp(100, 30_000));
    tokio::pin!(cancel_signal);

    while !is_script_task_terminal(&task) {
        tokio::select! {
            _ = &mut cancel_signal => {
                return Err(CliError::interrupted(
                    "INTERRUPTED",
                    i18n::format_script_wait_interrupted(task.id, ctx.locale()),
                ));
            }
            _ = tokio::time::sleep(interval) => {}
        }

        let path = format!("/api/sql-file-executions/{}", task.id);
        let opts = RequestOptions::get();
        let req_fut = ctx.client.request_json::<SqlFileTaskDto>(&path, &opts);
        tokio::pin!(req_fut);

        task = tokio::select! {
            _ = &mut cancel_signal => {
                return Err(CliError::interrupted(
                    "INTERRUPTED",
                    i18n::format_script_wait_interrupted(task.id, ctx.locale()),
                ));
            }
            res = &mut req_fut => res?,
        };
    }
    Ok(task)
}

fn validate_script_task_id(id: &str, locale: Locale) -> CliResult<()> {
    let valid = id.parse::<u64>().is_ok_and(|n| n > 0) && id.chars().all(|c| c.is_ascii_digit());
    if !valid {
        return Err(CliError::usage(
            "INVALID_SCRIPT_TASK_ID",
            i18n::format_invalid_script_task_id(id, locale),
        ));
    }
    Ok(())
}

fn is_script_task_terminal(task: &SqlFileTaskDto) -> bool {
    task.is_terminal() || task.status.eq_ignore_ascii_case("UNKNOWN")
}

fn is_script_task_unsuccessful(task: &SqlFileTaskDto) -> bool {
    task.is_unsuccessful() || task.status.eq_ignore_ascii_case("UNKNOWN")
}

fn render_script_task(ctx: &CommandContext, task: &SqlFileTaskDto) {
    let locale = ctx.locale();
    let is_table = ctx.format == OutputFormat::Table;
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_table {
            msg.get(locale).to_string()
        } else {
            machine.to_string()
        }
    };
    let unexecuted = task
        .statement_total
        .map(|total| (total - task.success_count - task.failed_count).max(0));

    let entries = vec![
        (key(CliMsg::ColId, "id"), json!(task.id)),
        (key(CliMsg::ColStatus, "status"), json!(task.status)),
        (key(CliMsg::ColPhase, "phase"), json!(task.phase)),
        (
            key(CliMsg::ColStatementTotal, "statementTotal"),
            json!(task.statement_total),
        ),
        (
            key(CliMsg::ColStatementCurrent, "statementCurrent"),
            json!(task.statement_current),
        ),
        (
            key(CliMsg::ColSuccessCount, "successCount"),
            json!(task.success_count),
        ),
        (
            key(CliMsg::ColFailedCount, "failedCount"),
            json!(task.failed_count),
        ),
        (
            key(CliMsg::ColUnexecutedCount, "unexecutedCount"),
            json!(unexecuted),
        ),
        (key(CliMsg::ColMessage, "message"), json!(task.message)),
    ];
    let mut raw = serde_json::to_value(task).ok();
    if let Some(obj) = raw.as_mut().and_then(Value::as_object_mut)
        && let Some(u) = unexecuted
    {
        obj.insert("unexecutedCount".into(), json!(u));
    }
    println!("{}", format_key_value(ctx.format, &entries, raw.as_ref()));
}

// ---------------------------------------------------------------------------
// Result Rendering
// ---------------------------------------------------------------------------

pub fn render_sql_result(ctx: &CommandContext, result: &SqlResultDto) {
    let locale = ctx.locale();
    if ctx.format == OutputFormat::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(result).unwrap_or_else(|_| "{}".to_string())
        );
        if result.is_truncated() {
            eprintln!("{}", CliMsg::WarnQueryTruncated.get(locale));
        }
        return;
    }

    if !result.is_result_set() {
        match ctx.format {
            OutputFormat::Ndjson => {
                println!(
                    "{}",
                    json!({
                        "affectedRows": result.affected_rows,
                        "elapsedMs": result.elapsed_ms,
                    })
                );
            }
            OutputFormat::Csv => {
                println!(
                    "affectedRows,elapsedMs\n{},{}",
                    result.affected_rows, result.elapsed_ms
                );
            }
            OutputFormat::Table | OutputFormat::Json => {
                println!(
                    "{}",
                    i18n::format_sql_affected_rows(result.affected_rows, result.elapsed_ms, locale)
                );
            }
        }
        return;
    }

    let headers: Vec<String> = result.columns.iter().map(|c| c.display_header()).collect();
    println!(
        "{}",
        format_tabular(ctx.format, &headers, &result.rows, None)
    );

    if ctx.format == OutputFormat::Table
        && let Some(insights) = result.insights.as_ref().filter(|v| !v.is_empty())
    {
        println!("\n{}", CliMsg::SqlInsightsHeading.get(locale));
        for ins in insights {
            let sev = if ins.severity.is_empty() {
                "INFO".to_string()
            } else {
                ins.severity.to_ascii_uppercase()
            };
            if ins.detail.is_empty() {
                println!("  [{sev}] {}", ins.title);
            } else {
                println!("  [{sev}] {}: {}", ins.title, ins.detail);
            }
        }
    }

    // Never swallow truncation warnings even in `--quiet` mode.
    if result.is_truncated() {
        eprintln!("{}", CliMsg::WarnQueryTruncated.get(locale));
    }
    if ctx.format == OutputFormat::Table && !ctx.quiet {
        eprintln!(
            "{}",
            i18n::format_sql_row_count(result.rows.len(), result.elapsed_ms, locale)
        );
    }
}

pub fn render_sql_script_result(
    ctx: &CommandContext,
    script: &SqlScriptResultDto,
    unwrap_single_result: bool,
) -> CliResult<()> {
    let locale = ctx.locale();
    if !ctx.quiet {
        for notice in &script.notices {
            eprintln!("{notice}");
        }
        if let Some(msg) = &script.transaction_message {
            eprintln!("{msg}");
        }
    }

    if script.status == "SUCCESS" && unwrap_single_result && script.results.len() == 1 {
        render_sql_result(ctx, &script.results[0].result);
        return Ok(());
    }

    let any_truncated = script.results.iter().any(|s| s.result.is_truncated());

    match ctx.format {
        OutputFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(script).unwrap_or_else(|_| "{}".to_string())
            );
            if any_truncated {
                eprintln!("{}", CliMsg::WarnQueryTruncated.get(locale));
            }
        }
        OutputFormat::Ndjson => {
            for stmt in &script.results {
                println!(
                    "{}",
                    serde_json::to_string(stmt).unwrap_or_else(|_| "{}".to_string())
                );
            }
            if any_truncated {
                eprintln!("{}", CliMsg::WarnQueryTruncated.get(locale));
            }
        }
        OutputFormat::Csv => {
            let headers = vec![
                "index".to_string(),
                "status".to_string(),
                "errorMessage".to_string(),
                "affectedRows".to_string(),
                "elapsedMs".to_string(),
            ];
            let rows: Vec<Vec<Value>> = script
                .results
                .iter()
                .map(|s| {
                    vec![
                        json!(s.index),
                        json!(s.status),
                        json!(s.error_message),
                        json!(s.result.affected_rows),
                        json!(s.result.elapsed_ms),
                    ]
                })
                .collect();
            println!(
                "{}",
                format_tabular(OutputFormat::Csv, &headers, &rows, None)
            );
            if any_truncated {
                eprintln!("{}", CliMsg::WarnQueryTruncated.get(locale));
            }
        }
        OutputFormat::Table => {
            for stmt in script.results.iter().filter(|s| s.status == "SUCCESS") {
                if script.results.len() > 1 {
                    println!("{}", i18n::format_statement_index(stmt.index, locale));
                }
                render_sql_result(ctx, &stmt.result);
            }
        }
    }

    if script.status != "SUCCESS" {
        let failed = script.results.iter().find(|s| s.status == "FAILED");
        let msg = if let Some(f) = failed {
            i18n::format_statement_failed(
                f.index,
                f.error_message
                    .as_deref()
                    .unwrap_or_else(|| CliMsg::UnknownError.get(locale)),
                locale,
            )
        } else {
            i18n::format_sql_script_ended_status(&script.status, locale)
        };
        return Err(CliError::execution("SQL_SCRIPT_FAILED", msg));
    }

    Ok(())
}

fn is_bare_tx_control(sql: &str) -> bool {
    let normalized = sql.trim().trim_end_matches(';').trim().to_ascii_uppercase();
    matches!(
        normalized.as_str(),
        "COMMIT" | "COMMIT WORK" | "ROLLBACK" | "ROLLBACK WORK"
    )
}
