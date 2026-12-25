use futures::StreamExt;
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use uuid::Uuid;
use zql_core::i18n::Locale;

use crate::cli::ExportArgs;
use crate::client::RequestOptions;
use crate::commands::meta::split_object_name;
use crate::commands::{CommandContext, read_sql_input, resolve_conn_arg, resolve_connection};
use crate::errors::{CliError, CliResult};
use crate::i18n::{self, CliMsg};
use crate::types::CliExportFormat;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

pub async fn handle_export(
    ctx: &CommandContext,
    args: &ExportArgs,
    global_format: Option<&str>,
) -> CliResult<()> {
    let locale = ctx.locale();
    let raw_fmt = args
        .export_format
        .as_deref()
        .or(global_format)
        .unwrap_or("csv");
    let export_format = CliExportFormat::parse(raw_fmt)?;

    if args.table.is_some() && (args.sql.is_some() || args.file.is_some()) {
        return Err(CliError::usage(
            "CONFLICTING_EXPORT_SOURCE",
            CliMsg::ConflictingExportSource.get(locale),
        ));
    }

    let target_table_parts: Option<Vec<String>> = if let Some(tt) = args.target_table.as_deref() {
        let parts: Vec<String> = tt.split('.').map(|p| p.trim().to_string()).collect();
        if args.table.is_some()
            || export_format != CliExportFormat::Sql
            || parts.is_empty()
            || parts.len() > 3
            || parts.iter().any(|p| p.is_empty())
        {
            return Err(CliError::usage(
                "INVALID_EXPORT_TARGET",
                CliMsg::InvalidExportTarget.get(locale),
            ));
        }
        Some(parts)
    } else {
        None
    };

    let conn_ref = resolve_conn_arg(args.conn.as_deref(), args.connection.as_deref())?;
    let connection = resolve_connection(&ctx.client, &conn_ref).await?;

    let mut opts = RequestOptions::post();
    opts.production_confirmation = args.confirm_prod.clone();

    let (api_path, body) = if let Some(table_raw) = args.table.as_deref() {
        let (schema_name, table_name) = split_object_name(table_raw, args.schema.as_deref());
        let mut query = Map::new();
        query.insert("connectionId".into(), json!(connection.id));
        if let Some(s) = schema_name {
            query.insert("schemaName".into(), json!(s));
        }
        query.insert("tableName".into(), json!(table_name));
        query.insert("pageSize".into(), json!(100));

        let payload = json!({
            "query": Value::Object(query),
            "format": export_format.as_str(),
        });
        ("/api/data/table/export", payload)
    } else {
        let sql = read_sql_input(args.sql.as_deref(), args.file.as_deref(), true)?;
        let mut payload = Map::new();
        payload.insert("connectionId".into(), json!(connection.id));
        payload.insert("sql".into(), json!(sql));
        payload.insert("format".into(), json!(export_format.as_str()));
        if let Some(s) = &args.schema {
            payload.insert("schemaName".into(), json!(s));
        }
        if let Some(parts) = target_table_parts {
            payload.insert("targetTableParts".into(), json!(parts));
        }
        ("/api/sql/export", Value::Object(payload))
    };

    opts.json_body = Some(body);
    let response = ctx.client.request_stream(api_path, &opts).await?;

    if let Some(ct) = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let media_type = ct
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !media_type.is_empty()
            && !export_format
                .accepted_media_types()
                .contains(&media_type.as_str())
        {
            return Err(CliError::execution(
                "UNEXPECTED_EXPORT_CONTENT",
                i18n::format_unexpected_export_content(
                    &media_type,
                    export_format.as_str(),
                    locale,
                ),
            ));
        }
    }

    let truncated = response
        .headers()
        .get("x-export-truncated")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));

    let need_bom = args.bom && export_format == CliExportFormat::Csv;
    let mut stream = response.bytes_stream();

    if let Some(out_path_raw) = args.out.as_deref() {
        let out_path = Path::new(out_path_raw);
        let parent = out_path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                CliError::execution(
                    "EXPORT_WRITE_FAILED",
                    i18n::format_export_create_dir_failed(parent.display(), err, locale),
                )
            })?;
        }
        let temp_path = parent.join(format!(".zql-export-{}.tmp", Uuid::new_v4()));
        let write_result = async {
            let mut file = File::create(&temp_path).map_err(|err| {
                CliError::execution(
                    "EXPORT_WRITE_FAILED",
                    i18n::format_export_create_tmp_failed(err, locale),
                )
            })?;
            write_stream_with_optional_bom(&mut stream, &mut file, need_bom, locale).await?;
            file.sync_all().map_err(|err| {
                CliError::execution(
                    "EXPORT_WRITE_FAILED",
                    i18n::format_export_sync_failed(err, locale),
                )
            })?;
            fs::rename(&temp_path, out_path).map_err(|err| {
                CliError::execution(
                    "EXPORT_WRITE_FAILED",
                    i18n::format_export_move_failed(out_path.display(), err, locale),
                )
            })?;
            Ok::<(), CliError>(())
        }
        .await;

        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(err);
        }

        if !ctx.quiet {
            eprintln!(
                "{}",
                i18n::format_exported_to(export_format.as_str(), out_path.display(), locale)
            );
        }
    } else {
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        write_stream_with_optional_bom(&mut stream, &mut handle, need_bom, locale).await?;
        let _ = handle.flush();
    }

    if truncated && !ctx.quiet {
        eprintln!("{}", CliMsg::WarnExportTruncated.get(locale));
    }

    Ok(())
}

async fn write_stream_with_optional_bom<S, W>(
    stream: &mut S,
    writer: &mut W,
    prepend_bom: bool,
    locale: Locale,
) -> CliResult<()>
where
    S: futures::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
    W: Write,
{
    let mut prefix: Option<Vec<u8>> = if prepend_bom {
        Some(Vec::with_capacity(UTF8_BOM.len()))
    } else {
        None
    };

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|err| {
            CliError::unreachable(
                "EXPORT_STREAM_FAILED",
                i18n::format_export_stream_interrupted(err, locale),
            )
        })?;
        if let Some(buf) = prefix.as_mut() {
            buf.extend_from_slice(&chunk);
            if buf.len() < UTF8_BOM.len() {
                continue;
            }
            if !buf.starts_with(UTF8_BOM) {
                writer
                    .write_all(UTF8_BOM)
                    .map_err(|err| map_write_err(err, locale))?;
            }
            writer
                .write_all(buf)
                .map_err(|err| map_write_err(err, locale))?;
            prefix = None;
        } else {
            writer
                .write_all(&chunk)
                .map_err(|err| map_write_err(err, locale))?;
        }
    }

    if let Some(buf) = prefix {
        writer
            .write_all(UTF8_BOM)
            .map_err(|err| map_write_err(err, locale))?;
        if !buf.is_empty() {
            writer
                .write_all(&buf)
                .map_err(|err| map_write_err(err, locale))?;
        }
    }

    Ok(())
}

fn map_write_err(err: io::Error, locale: Locale) -> CliError {
    CliError::execution(
        "EXPORT_WRITE_FAILED",
        i18n::format_export_write_failed(err, locale),
    )
}
