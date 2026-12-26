use futures::StreamExt;
use serde_json::{Map, Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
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
const MAX_SYMLINK_DEPTH: usize = 40;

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

    if args.max_rows == Some(0) {
        return Err(CliError::usage(
            "INVALID_MAX_ROWS",
            CliMsg::InvalidMaxRows.get(locale),
        ));
    }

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

        let mut payload = Map::new();
        payload.insert("query".into(), Value::Object(query));
        payload.insert("format".into(), json!(export_format.as_str()));
        if let Some(mr) = args.max_rows {
            payload.insert("maxRows".into(), json!(mr));
        }
        ("/api/data/table/export", Value::Object(payload))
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
        if let Some(mr) = args.max_rows {
            payload.insert("maxRows".into(), json!(mr));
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
        write_export_stream_to_path(out_path, &mut stream, need_bom, locale).await?;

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

    // Never swallow truncation warnings even in `--quiet` mode.
    if truncated {
        eprintln!("{}", CliMsg::WarnExportTruncated.get(locale));
    }

    Ok(())
}

/// Resolve the real destination path for an atomic export write: if `out_path` is a symlink
/// (including a dangling symlink), follow the symlink chain so atomic replacement updates the
/// target file without destroying the symlink itself.
pub fn resolve_export_target_path(out_path: &Path, locale: Locale) -> CliResult<PathBuf> {
    let mut current = out_path.to_path_buf();
    for _ in 0..MAX_SYMLINK_DEPTH {
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                if let Ok(canon) = fs::canonicalize(&current) {
                    return Ok(canon);
                }
                let link_target = fs::read_link(&current).map_err(|err| {
                    CliError::execution(
                        "EXPORT_WRITE_FAILED",
                        i18n::format_export_symlink_failed(current.display(), err, locale),
                    )
                })?;
                current = if link_target.is_absolute() {
                    link_target
                } else {
                    let base = current
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    base.join(link_target)
                };
            }
            Ok(_) => return Ok(current),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(current),
            Err(err) => {
                return Err(CliError::execution(
                    "EXPORT_WRITE_FAILED",
                    i18n::format_export_symlink_failed(current.display(), err, locale),
                ));
            }
        }
    }
    Err(CliError::execution(
        "EXPORT_WRITE_FAILED",
        i18n::format_export_symlink_loop(out_path.display(), locale),
    ))
}

/// Atomically write an export byte stream to `out_path`, resolving symlinks to preserve the
/// symlink entry, creating temp files with `0600` on Unix, and preserving existing target
/// permissions when overwriting an existing file.
pub async fn write_export_stream_to_path<S>(
    out_path: &Path,
    stream: &mut S,
    need_bom: bool,
    locale: Locale,
) -> CliResult<()>
where
    S: futures::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    let target_path = resolve_export_target_path(out_path, locale)?;
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        CliError::execution(
            "EXPORT_WRITE_FAILED",
            i18n::format_export_create_dir_failed(parent.display(), err, locale),
        )
    })?;

    #[cfg(unix)]
    let existing_perms = fs::metadata(&target_path).ok().map(|m| m.permissions());

    let temp_path = parent.join(format!(".zql-export-{}.tmp", Uuid::new_v4()));
    let write_result = async {
        let mut open_opts = OpenOptions::new();
        open_opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open_opts.mode(0o600);
        }
        let mut file = open_opts.open(&temp_path).map_err(|err| {
            CliError::execution(
                "EXPORT_WRITE_FAILED",
                i18n::format_export_create_tmp_failed(err, locale),
            )
        })?;
        write_stream_with_optional_bom(stream, &mut file, need_bom, locale).await?;
        file.sync_all().map_err(|err| {
            CliError::execution(
                "EXPORT_WRITE_FAILED",
                i18n::format_export_sync_failed(err, locale),
            )
        })?;
        drop(file);

        #[cfg(unix)]
        if let Some(perms) = existing_perms {
            let _ = fs::set_permissions(&temp_path, perms);
        }

        fs::rename(&temp_path, &target_path).map_err(|err| {
            CliError::execution(
                "EXPORT_WRITE_FAILED",
                i18n::format_export_move_failed(target_path.display(), err, locale),
            )
        })?;
        Ok::<(), CliError>(())
    }
    .await;

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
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
