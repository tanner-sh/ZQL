use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;
use uuid::Uuid;
use zql_core::i18n::Locale;
use zql_core::{DbType, SqlFormatOptions};

use crate::cli::{
    ScriptCommand, ScriptSubmitArgs, ScriptTxModeArg, SqlCommand, SqlExecArgs, SqlExplainArgs,
    SqlFmtArgs, SqlQueryArgs, TxCommand,
};
use crate::client::{ApiClient, RequestOptions, encode_query_component};
use crate::commands::{
    CommandContext, bind_sql_params_for_db, params_to_json_map, parse_sql_params,
    read_raw_sql_input, read_sql_input, resolve_conn_arg, resolve_connection,
};
use crate::errors::{CliError, CliResult};
use crate::format::{format_key_value, format_tabular};
use crate::i18n::{self, CliMsg};
use crate::types::{
    ActiveTransactionResponseDto, ConnectionDto, OutputFormat, SqlFileTaskDto,
    SqlFormatResponseDto, SqlResultDto, SqlScriptResultDto, SqlTransactionDto,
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
    handle_sql_command_with_format(ctx, action, None).await
}

pub async fn handle_sql_command_with_format(
    ctx: &CommandContext,
    action: &SqlCommand,
    explicit_format: Option<OutputFormat>,
) -> CliResult<()> {
    match action {
        SqlCommand::Query(args) => handle_sql_query(ctx, args).await,
        SqlCommand::Exec(args) => handle_sql_exec(ctx, args).await,
        SqlCommand::Explain(args) => handle_sql_explain(ctx, args).await,
        SqlCommand::Fmt(args) => handle_sql_fmt(ctx, args, explicit_format).await,
        SqlCommand::Tx { action } => handle_tx_command(ctx, action).await,
        SqlCommand::Script { action } => handle_script_command(ctx, action).await,
    }
}

/// Format SQL via `POST /api/sql/format`, supporting inline SQL, `--file`, and stdin.
///
/// In `--check` mode, compares normalized input and formatted output without modifying any file,
/// emitting a clear diff report and exiting with `ExitCode::DiffDetected (4)` on mismatch.
pub async fn handle_sql_fmt(
    ctx: &CommandContext,
    args: &SqlFmtArgs,
    explicit_format: Option<OutputFormat>,
) -> CliResult<()> {
    let locale = ctx.locale();
    if args.dialect.is_some() && args.connection.is_some() {
        return Err(CliError::usage(
            "CONFLICTING_DIALECT",
            CliMsg::ConflictingDialect.get(locale),
        ));
    }

    let (raw_sql, source_label) = read_raw_sql_input(
        args.inline_sql.as_deref(),
        args.sql.as_deref(),
        args.file.as_deref(),
        true,
        locale,
    )?;

    let db_type: Option<DbType> = if let Some(raw_dialect) = args.dialect.as_deref() {
        Some(parse_db_type_dialect(raw_dialect, locale)?)
    } else if let Some(conn_ref) = args.connection.as_deref() {
        let conn = resolve_connection(&ctx.client, conn_ref).await?;
        parse_db_type_dialect(&conn.db_type, locale).ok()
    } else {
        None
    };

    let options: Option<SqlFormatOptions> = if args.style.is_some()
        || args.indent.is_some()
        || args.keyword_case.is_some()
        || args.comma.is_some()
    {
        let mut opt = SqlFormatOptions::default();
        if let Some(s) = args.style {
            opt.style = s.into();
        }
        if let Some(i) = args.indent {
            opt.indent = i.into();
        }
        if let Some(kc) = args.keyword_case {
            opt.keyword_case = kc.into();
        }
        if let Some(c) = args.comma {
            opt.comma_position = c.into();
        }
        Some(opt)
    } else {
        None
    };

    let mut body = Map::new();
    body.insert("sql".into(), json!(raw_sql));
    if let Some(dt) = db_type {
        body.insert("dbType".into(), json!(dt));
    }
    if let Some(opt) = options {
        body.insert("options".into(), json!(opt));
    }

    let mut opts = RequestOptions::post();
    opts.json_body = Some(Value::Object(body));

    let resp: SqlFormatResponseDto = ctx.client.request_json("/api/sql/format", &opts).await?;

    let orig_norm = normalize_sql_for_format_check(&raw_sql);
    let fmt_norm = normalize_sql_for_format_check(&resp.sql);
    let changed = orig_norm != fmt_norm;

    if args.check {
        let diff_text = if changed {
            Some(build_unified_line_diff(&orig_norm, &fmt_norm, &source_label))
        } else {
            None
        };
        let rendered = render_sql_fmt_check_output(
            explicit_format,
            locale,
            ctx.quiet,
            &source_label,
            changed,
            diff_text.as_deref(),
            &resp.sql,
        );
        if !rendered.is_empty() {
            println!("{rendered}");
        }
        if changed {
            return Err(CliError::diff_detected(
                "SQL_FORMAT_DIFF",
                i18n::format_sql_fmt_diff_error(&source_label, locale),
            ));
        }
        return Ok(());
    }

    let rendered = render_sql_fmt_output(explicit_format, &resp.sql);
    println!("{rendered}");
    Ok(())
}

/// Normalize line endings (`CRLF`/`CR` -> `LF`) and a single POSIX trailing newline (plus leading
/// UTF-8 BOM if present) so files formatted with a standard final newline match formatter output.
pub fn normalize_sql_for_format_check(raw: &str) -> String {
    let without_bom = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let lf = without_bom.replace("\r\n", "\n").replace('\r', "\n");
    lf.strip_suffix('\n').unwrap_or(&lf).to_string()
}

/// Parse a user-supplied dialect name (canonical code or common alias) into [`DbType`].
pub fn parse_db_type_dialect(raw: &str, locale: Locale) -> CliResult<DbType> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "postgresql" | "postgres" | "pg" => Ok(DbType::PostgreSql),
        "mysql" => Ok(DbType::MySql),
        "mariadb" => Ok(DbType::MariaDb),
        "sqlite" | "sqlite3" => Ok(DbType::Sqlite),
        "sqlserver" | "mssql" => Ok(DbType::SqlServer),
        "oracle" | "ora" => Ok(DbType::Oracle),
        "dm" | "dameng" | "dm8" => Ok(DbType::Dameng),
        "oceanbase-mysql" | "oceanbase_mysql" | "ob-mysql" => Ok(DbType::OceanBaseMySql),
        "oceanbase-oracle" | "oceanbase_oracle" | "ob-oracle" => Ok(DbType::OceanBaseOracle),
        "clickhouse" | "ch" => Ok(DbType::ClickHouse),
        "h2" => Ok(DbType::H2),
        other => Err(CliError::usage(
            "INVALID_DIALECT",
            i18n::format_invalid_dialect(other, locale),
        )),
    }
}

/// Render non-`--check` `zql sql fmt` output. Defaults to raw formatted SQL when `--format` is not
/// explicitly specified so shell redirection (`zql sql fmt -f a.sql > b.sql`) works cleanly.
pub fn render_sql_fmt_output(explicit_format: Option<OutputFormat>, formatted_sql: &str) -> String {
    let trimmed = formatted_sql.trim_end_matches(['\r', '\n']);
    match explicit_format {
        Some(OutputFormat::Json) => {
            serde_json::to_string_pretty(&json!({ "sql": trimmed })).unwrap_or_default()
        }
        Some(OutputFormat::Ndjson) => {
            serde_json::to_string(&json!({ "sql": trimmed })).unwrap_or_default()
        }
        Some(OutputFormat::Csv) => format_tabular(
            OutputFormat::Csv,
            &["sql".to_string()],
            &[vec![Value::String(trimmed.to_string())]],
            None,
        ),
        Some(OutputFormat::Markdown) => format!("```sql\n{trimmed}\n```"),
        None | Some(OutputFormat::Table) => trimmed.to_string(),
    }
}

/// Render `zql sql fmt --check` output across all formats.
pub fn render_sql_fmt_check_output(
    explicit_format: Option<OutputFormat>,
    locale: Locale,
    quiet: bool,
    source_label: &str,
    changed: bool,
    diff_text: Option<&str>,
    formatted_sql: &str,
) -> String {
    match explicit_format {
        Some(OutputFormat::Json) => serde_json::to_string_pretty(&json!({
            "source": source_label,
            "formatted": !changed,
            "changed": changed,
            "diff": diff_text,
            "sql": formatted_sql,
        }))
        .unwrap_or_default(),
        Some(OutputFormat::Ndjson) => serde_json::to_string(&json!({
            "source": source_label,
            "formatted": !changed,
            "changed": changed,
            "diff": diff_text,
        }))
        .unwrap_or_default(),
        Some(OutputFormat::Csv) => format_tabular(
            OutputFormat::Csv,
            &[
                "source".to_string(),
                "formatted".to_string(),
                "changed".to_string(),
            ],
            &[vec![
                Value::String(source_label.to_string()),
                Value::Bool(!changed),
                Value::Bool(changed),
            ]],
            None,
        ),
        Some(OutputFormat::Markdown) => {
            if !changed {
                format!(
                    "**{}**: `{source_label}`",
                    CliMsg::LabelSqlFmtCheckPassed.get(locale)
                )
            } else {
                let diff = diff_text.unwrap_or_default();
                format!(
                    "### {}: `{source_label}`\n\n```diff\n{diff}\n```",
                    CliMsg::LabelSqlFmtCheckFailedHeading.get(locale)
                )
            }
        }
        None | Some(OutputFormat::Table) => {
            if !changed {
                if quiet {
                    String::new()
                } else {
                    CliMsg::LabelSqlFmtCheckPassed.get(locale).to_string()
                }
            } else {
                diff_text.unwrap_or_default().to_string()
            }
        }
    }
}

/// Build a concise unified-style line diff between `original` and `formatted` SQL text.
pub fn build_unified_line_diff(original: &str, formatted: &str, source_label: &str) -> String {
    let orig_lines: Vec<&str> = original.split('\n').collect();
    let fmt_lines: Vec<&str> = formatted.split('\n').collect();

    let mut out = Vec::new();
    out.push(format!("--- {source_label} (original)"));
    out.push(format!("+++ {source_label} (formatted)"));
    out.push(format!(
        "@@ -1,{} +1,{} @@",
        orig_lines.len(),
        fmt_lines.len()
    ));

    let m = orig_lines.len();
    let n = fmt_lines.len();
    // Guard memory for unusually large scripts by falling back to linear comparison.
    if m.saturating_mul(n) > 2_000_000 {
        for line in &orig_lines {
            out.push(format!("-{line}"));
        }
        for line in &fmt_lines {
            out.push(format!("+{line}"));
        }
        return out.join("\n");
    }

    // Standard DP LCS table for minimal line diff
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if orig_lines[i] == fmt_lines[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut i = 0;
    let mut j = 0;
    while i < m && j < n {
        if orig_lines[i] == fmt_lines[j] {
            out.push(format!(" {}", orig_lines[i]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            out.push(format!("-{}", orig_lines[i]));
            i += 1;
        } else {
            out.push(format!("+{}", fmt_lines[j]));
            j += 1;
        }
    }
    while i < m {
        out.push(format!("-{}", orig_lines[i]));
        i += 1;
    }
    while j < n {
        out.push(format!("+{}", fmt_lines[j]));
        j += 1;
    }

    out.join("\n")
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
        if ctx.format.is_human() {
            println!("{}", CliMsg::NoActiveTransaction.get(locale));
        } else {
            let raw = json!({ "transaction": null });
            println!("{}", format_key_value(ctx.format, &[], Some(&raw)));
        }
        return;
    };

    let is_human = ctx.format.is_human();
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_human {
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
    let is_human = ctx.format.is_human();
    let key = |msg: CliMsg, machine: &str| -> String {
        if is_human {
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
            OutputFormat::Table | OutputFormat::Markdown | OutputFormat::Json => {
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
        OutputFormat::Table | OutputFormat::Markdown => {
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
