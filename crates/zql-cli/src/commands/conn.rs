use serde_json::{Value, json};

use crate::client::RequestOptions;
use crate::commands::{CommandContext, resolve_connection};
use crate::errors::{CliError, CliResult};
use crate::format::{format_key_value, format_tabular};
use crate::types::{
    ConnectionDto, ConnectionTestResponseDto, DatabaseServerInfoDto, OutputFormat,
};

pub async fn handle_conn_ls(ctx: &CommandContext) -> CliResult<()> {
    let connections: Vec<ConnectionDto> = ctx
        .client
        .request_json("/api/connections", &RequestOptions::get())
        .await?;

    let headers = vec![
        "ID".to_string(),
        "Name".to_string(),
        "Type".to_string(),
        "Env".to_string(),
        "Mode".to_string(),
        "JDBC URL".to_string(),
    ];

    let rows: Vec<Vec<Value>> = connections
        .iter()
        .map(|c| {
            vec![
                Value::Number(c.id.into()),
                Value::String(c.name.clone()),
                Value::String(c.db_type.clone()),
                Value::String(c.environment.clone()),
                Value::String(if c.readonly { "readonly" } else { "readwrite" }.into()),
                Value::String(c.jdbc_url.clone()),
            ]
        })
        .collect();

    let raw = serde_json::to_value(&connections).ok();
    println!("{}", format_tabular(ctx.format, &headers, &rows, raw.as_ref()));
    Ok(())
}

pub async fn handle_conn_info(ctx: &CommandContext, conn_ref: &str) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let server_info: Option<DatabaseServerInfoDto> = ctx
        .client
        .request_json(
            &format!("/api/connections/{}/server-info", connection.id),
            &RequestOptions::get(),
        )
        .await
        .ok();

    let mut entries: Vec<(String, Value)> = vec![
        ("ID".into(), Value::Number(connection.id.into())),
        ("Name".into(), Value::String(connection.name.clone())),
        ("Type".into(), Value::String(connection.db_type.clone())),
        ("Env".into(), Value::String(connection.environment.clone())),
        ("Readonly".into(), Value::Bool(connection.readonly)),
        ("JDBC URL".into(), Value::String(connection.jdbc_url.clone())),
    ];

    if let Some(info) = &server_info {
        let product = info.product.as_deref().or(info.product_name.as_deref());
        let version = info.version.as_deref().or(info.product_version.as_deref());
        if product.is_some() || version.is_some() {
            let label = format!("{} {}", product.unwrap_or(""), version.unwrap_or(""))
                .trim()
                .to_string();
            entries.push(("Server".into(), Value::String(label)));
        }
        if let Some(db) = &info.database_name {
            entries.push(("Database".into(), Value::String(db.clone())));
        }
        if let Some(schema) = &info.current_schema {
            entries.push(("Current Schema".into(), Value::String(schema.clone())));
        }
        if let Some(user) = &info.current_user {
            entries.push(("DB User".into(), Value::String(user.clone())));
        }
    }

    let raw = json!({
        "connection": connection,
        "serverInfo": server_info,
    });
    println!("{}", format_key_value(ctx.format, &entries, Some(&raw)));
    Ok(())
}

pub async fn handle_conn_test(ctx: &CommandContext, conn_ref: &str) -> CliResult<()> {
    let connection = resolve_connection(&ctx.client, conn_ref).await?;
    let result: ConnectionTestResponseDto = ctx
        .client
        .request_json(
            &format!("/api/connections/{}/test", connection.id),
            &RequestOptions::post(),
        )
        .await?;

    match ctx.format {
        OutputFormat::Json | OutputFormat::Ndjson => {
            let payload = json!({
                "connection": { "id": connection.id, "name": connection.name },
                "ok": result.ok,
                "message": result.message,
                "steps": result.steps,
            });
            if ctx.format == OutputFormat::Json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_default()
                );
            } else {
                println!("{}", serde_json::to_string(&payload).unwrap_or_default());
            }
        }
        OutputFormat::Table | OutputFormat::Csv => {
            let icon = if result.ok { "OK" } else { "FAIL" };
            let msg = if result.message.is_empty() {
                if result.ok {
                    "Connection succeeded"
                } else {
                    "Connection failed"
                }
            } else {
                result.message.as_str()
            };
            println!("[{icon}] {}: {msg}", connection.name);
            for step in &result.steps {
                let mark = if step.ok == Some(false) { "x" } else { "-" };
                let label = step
                    .stage
                    .as_deref()
                    .or(step.label.as_deref())
                    .or(step.name.as_deref())
                    .unwrap_or("step");
                let timing = step
                    .elapsed_ms
                    .map(|ms| format!(" ({ms}ms)"))
                    .unwrap_or_default();
                let detail = step
                    .detail
                    .as_deref()
                    .or(step.message.as_deref())
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(": {s}"))
                    .unwrap_or_default();
                println!("  {mark} {label}{timing}{detail}");
            }
        }
    }

    if !result.ok {
        let details = json!({ "steps": result.steps });
        return Err(CliError::execution(
            "CONNECTION_TEST_FAILED",
            if result.message.is_empty() {
                "Connection test failed.".to_string()
            } else {
                result.message
            },
        )
        .with_details(details));
    }

    Ok(())
}
