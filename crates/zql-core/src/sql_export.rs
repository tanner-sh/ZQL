use crate::enums::{DbType, ExportFormat};
use crate::error::{ErrorCode, ZqlError, ZqlResult};
use crate::i18n::{CoreMsg, messages};
use crate::models::{CellRowSource, CellValue, ResultColumn};
use crate::xlsx::{escape_xml_1_0_into, write_xlsx, write_xlsx_to_writer};
use std::collections::HashSet;
#[cfg(not(target_family = "wasm"))]
use std::fs::File;
#[cfg(not(target_family = "wasm"))]
use std::io::BufWriter;
use std::io::{Seek, Write};
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_family = "wasm"))]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(target_family = "wasm"))]
static EXPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub csv_bom: bool,
    pub target_table: Option<String>,
    pub sheet_name: Option<String>,
}

fn missing_target_table_error() -> ZqlError {
    ZqlError::new(
        400,
        ErrorCode::SqlExportTargetRequired,
        CoreMsg::SqlExportTargetRequired.text(),
    )
}

/// Encode bytes as uppercase hexadecimal string (e.g. for MySQL `_utf8mb4 X'...'` or binary literals).
pub fn encode_hex_upper(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Format an ISO-8601 date/timestamp text into an explicit NLS-independent Oracle/Dameng SQL literal:
/// - Date only (`YYYY-MM-DD`) -> `TO_DATE('...', 'YYYY-MM-DD')`
/// - Timestamp without TZ -> `TO_TIMESTAMP('...', 'YYYY-MM-DD HH24:MI:SS[.FF]')`
/// - Timestamp with numeric offset or `Z` -> `TO_TIMESTAMP_TZ('...', 'YYYY-MM-DD HH24:MI:SS[.FF] TZH:TZM')`
/// - Timestamp with named timezone -> `TO_TIMESTAMP_TZ('...', 'YYYY-MM-DD HH24:MI:SS[.FF] TZR')`
/// - Pure time without date -> plain single-quoted string literal
pub fn format_oracle_temporal_literal(iso_text: &str) -> String {
    let trimmed = iso_text.trim();
    let colon_pos = trimmed.find(':');
    let dash_before_time = match colon_pos {
        Some(c) => trimmed[..c].contains('-'),
        None => trimmed.find('-').is_some_and(|p| p > 0),
    };
    if !dash_before_time {
        return format!("'{}'", trimmed.replace('\'', "''"));
    }

    // Normalize ISO-8601 'T'/'t' date-time separator (after YYYY-MM-DD) to space
    let mut normalized = trimmed.to_string();
    let bytes = normalized.as_bytes();
    if bytes.len() > 11
        && matches!(bytes[10], b'T' | b't')
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[11].is_ascii_digit()
    {
        normalized.replace_range(10..11, " ");
    }

    let Some(time_colon) = normalized.find(':') else {
        return format!(
            "TO_DATE('{}', 'YYYY-MM-DD')",
            normalized.replace('\'', "''")
        );
    };

    let after_colon = &normalized[time_colon..];
    let ends_with_z = after_colon.ends_with('Z') || after_colon.ends_with('z');
    let has_sign_tz = after_colon.contains('+') || after_colon.contains('-');
    let mut has_numeric_tz = ends_with_z || has_sign_tz;
    let mut has_named_tz = false;

    if ends_with_z {
        normalized.pop();
        normalized.push_str("+00:00");
        has_numeric_tz = true;
    } else if !has_numeric_tz {
        // Check for trailing named timezone like `2026-09-09 12:34:56 UTC` or `Asia/Shanghai`
        if let Some(sp_rel) = after_colon.find(' ') {
            let tz_part = after_colon[sp_rel + 1..].trim();
            if !tz_part.is_empty()
                && tz_part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
                && tz_part.bytes().any(|b| b.is_ascii_alphabetic())
            {
                has_named_tz = true;
            }
        }
    }

    // Determine whether fractional seconds exist in the time portion (before any timezone suffix)
    let time_tail = &normalized[time_colon..];
    let tz_start = time_tail
        .find(['+', '-'])
        .or_else(|| {
            if has_named_tz {
                time_tail.find(' ')
            } else {
                None
            }
        })
        .unwrap_or(time_tail.len());
    let has_fraction = time_tail[..tz_start].contains('.');

    let base_fmt = if has_fraction {
        "YYYY-MM-DD HH24:MI:SS.FF"
    } else {
        "YYYY-MM-DD HH24:MI:SS"
    };
    let escaped = normalized.replace('\'', "''");
    if has_numeric_tz {
        format!("TO_TIMESTAMP_TZ('{escaped}', '{base_fmt} TZH:TZM')")
    } else if has_named_tz {
        format!("TO_TIMESTAMP_TZ('{escaped}', '{base_fmt} TZR')")
    } else {
        format!("TO_TIMESTAMP('{escaped}', '{base_fmt}')")
    }
}

/// Format query/table rows into any of the 6 supported ZQL export formats.
pub fn export_result<R: CellRowSource + ?Sized>(
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
) -> ZqlResult<Vec<u8>> {
    export_result_with_dialect(format, columns, rows, options, None)
}

/// Dialect-aware variant of [`export_result`] that quotes SQL identifiers (including `target_table`)
/// and escapes literals according to `db_type` when exporting [`ExportFormat::Sql`].
pub fn export_result_with_dialect<R: CellRowSource + ?Sized>(
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
) -> ZqlResult<Vec<u8>> {
    match format {
        ExportFormat::Csv => Ok(format_csv(columns, rows, options.csv_bom)),
        ExportFormat::Json => format_json(columns, rows),
        ExportFormat::Sql => {
            let table = options
                .target_table
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(missing_target_table_error)?;
            let sql = format_sql_inserts_quoted(db_type, table, columns, rows);
            Ok(sql.into_bytes())
        }
        ExportFormat::Xml => Ok(format_xml(columns, rows).into_bytes()),
        ExportFormat::Markdown => Ok(format_markdown(columns, rows).into_bytes()),
        ExportFormat::Xlsx => {
            let sheet = options.sheet_name.as_deref().unwrap_or("Result");
            write_xlsx(sheet, columns, rows)
        }
    }
}

/// Atomically stream query/table rows in any of the 6 formats directly to `destination` via a
/// same-directory `.part` temporary file and `BufWriter`, returning the final file size in bytes.
/// Peak formatter buffer overhead stays O(1) (~64 KiB) even for 100,000-row exports.
#[cfg(not(target_family = "wasm"))]
pub fn export_result_to_file<R: CellRowSource + ?Sized>(
    destination: &Path,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
) -> ZqlResult<u64> {
    export_result_to_file_with_dialect(destination, format, columns, rows, options, None)
}

/// Dialect-aware variant of [`export_result_to_file`].
#[cfg(not(target_family = "wasm"))]
pub fn export_result_to_file_with_dialect<R: CellRowSource + ?Sized>(
    destination: &Path,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
) -> ZqlResult<u64> {
    export_result_to_file_inner(
        destination,
        format,
        columns,
        rows,
        options,
        db_type,
        None,
        || {},
    )
    .map(|opt| opt.unwrap_or(0))
}

/// Cancellable variant of [`export_result_to_file_with_dialect`].
///
/// Checks `cancel` before creating the temporary `.part` file, periodically during row streaming,
/// and immediately before atomically renaming `.part` onto `destination`. If cancelled before
/// rename, only the temporary `.part` file is removed and any pre-existing `destination` remains
/// untouched; once rename completes, `Ok(Some(byte_len))` is returned and `destination` is never
/// deleted.
#[cfg(not(target_family = "wasm"))]
pub fn export_result_to_file_with_cancel<R: CellRowSource + ?Sized>(
    destination: &Path,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
    cancel: &AtomicBool,
) -> ZqlResult<Option<u64>> {
    export_result_to_file_inner(
        destination,
        format,
        columns,
        rows,
        options,
        db_type,
        Some(cancel),
        || {},
    )
}

#[cfg(not(target_family = "wasm"))]
#[allow(clippy::too_many_arguments)]
fn export_result_to_file_inner<R: CellRowSource + ?Sized, F: FnOnce()>(
    destination: &Path,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
    cancel: Option<&AtomicBool>,
    before_rename: F,
) -> ZqlResult<Option<u64>> {
    if format == ExportFormat::Sql
        && options
            .target_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(missing_target_table_error());
    }
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Ok(None);
    }
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ZqlError::internal(messages::format_export_create_dir_failed(e)))?;
    }
    let stem = destination
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    let seq = EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let part_path = parent.join(format!(".{stem}.{}.{nanos}.{seq}.part", std::process::id()));
    let write_outcome = (|| -> ZqlResult<Option<u64>> {
        let file = File::create(&part_path)
            .map_err(|e| ZqlError::internal(messages::format_export_create_tmp_failed(e)))?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let completed =
            write_export_to_writer(&mut writer, format, columns, rows, options, db_type, cancel)?;
        if !completed {
            drop(writer);
            let _ = std::fs::remove_file(&part_path);
            return Ok(None);
        }
        writer
            .flush()
            .map_err(|e| ZqlError::internal(messages::format_export_flush_failed(e)))?;
        let file = writer
            .into_inner()
            .map_err(|e| ZqlError::internal(messages::format_export_finalize_tmp_failed(e)))?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        drop(file);
        before_rename();
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            let _ = std::fs::remove_file(&part_path);
            return Ok(None);
        }
        std::fs::rename(&part_path, destination)
            .map_err(|e| ZqlError::internal(messages::format_export_rename_failed(e)))?;
        Ok(Some(len))
    })();
    if write_outcome.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    write_outcome
}

fn is_export_cancelled(cancel: Option<&AtomicBool>, row_idx: usize) -> bool {
    row_idx.is_multiple_of(256) && cancel.is_some_and(|c| c.load(Ordering::SeqCst))
}

/// Stream query/table rows in any of the 6 supported formats into an arbitrary `Write + Seek`
/// sink (e.g. a file `BufWriter` on native targets or `std::io::Cursor<Vec<u8>>` on WASM).
/// Returns `Ok(true)` if export completed or `Ok(false)` if interrupted via `cancel`.
pub fn write_export_to_writer<W: Write + Seek, R: CellRowSource + ?Sized>(
    writer: &mut W,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
    cancel: Option<&AtomicBool>,
) -> ZqlResult<bool> {
    let map_io =
        |e: std::io::Error| ZqlError::internal(messages::format_export_write_data_failed(e));
    match format {
        ExportFormat::Csv => {
            if options.csv_bom {
                writer.write_all(&[0xEF, 0xBB, 0xBF]).map_err(map_io)?;
            }
            let mut line = String::with_capacity(256);
            for (i, col) in columns.iter().enumerate() {
                if i > 0 {
                    line.push(',');
                }
                push_csv_cell(&mut line, &col.label);
            }
            line.push_str("\r\n");
            writer.write_all(line.as_bytes()).map_err(map_io)?;
            for row_idx in 0..rows.row_len() {
                if is_export_cancelled(cancel, row_idx) {
                    return Ok(false);
                }
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                for i in 0..columns.len() {
                    if i > 0 {
                        line.push(',');
                    }
                    if let Some(cell) = row.get(i)
                        && !cell.is_null()
                    {
                        push_csv_cell(&mut line, &cell.as_display_string());
                    }
                }
                line.push_str("\r\n");
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            Ok(true)
        }
        ExportFormat::Json => write_json_stream(writer, columns, rows, cancel),
        ExportFormat::Sql => {
            let table = options
                .target_table
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(missing_target_table_error)?;
            let quoted_table = quote_sql_target_table(db_type, table);
            let col_list = columns
                .iter()
                .map(|c| quote_sql_identifier_for_db(db_type, &c.label))
                .collect::<Vec<_>>()
                .join(", ");
            let mut line = String::with_capacity(256);
            for row_idx in 0..rows.row_len() {
                if is_export_cancelled(cancel, row_idx) {
                    return Ok(false);
                }
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                line.push_str("INSERT INTO ");
                line.push_str(&quoted_table);
                line.push_str(" (");
                line.push_str(&col_list);
                line.push_str(") VALUES (");
                for (i, col) in columns.iter().enumerate() {
                    if i > 0 {
                        line.push_str(", ");
                    }
                    let cell = row.get(i).unwrap_or(&CellValue::Null);
                    let lit = match db_type {
                        Some(db) => {
                            dialect_sql_literal_for_column(db, col.type_name.as_deref(), cell)
                        }
                        None => default_sql_literal(cell),
                    };
                    line.push_str(&lit);
                }
                line.push_str(");\n");
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            Ok(true)
        }
        ExportFormat::Xml => {
            writer
                .write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n")
                .map_err(map_io)?;
            let tags = unique_xml_tags(columns);
            let mut line = String::with_capacity(256);
            for row_idx in 0..rows.row_len() {
                if is_export_cancelled(cancel, row_idx) {
                    return Ok(false);
                }
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                write_xml_row_into(&mut line, &tags, columns, row);
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            writer.write_all(b"</rows>\n").map_err(map_io)?;
            Ok(true)
        }
        ExportFormat::Markdown => {
            if columns.is_empty() {
                return Ok(true);
            }
            let mut line = String::with_capacity(256);
            line.push('|');
            for c in columns {
                line.push(' ');
                line.push_str(&escape_md(&c.label));
                line.push_str(" |");
            }
            line.push('\n');
            line.push('|');
            for (idx, col) in columns.iter().enumerate() {
                if is_numeric_column(col, idx, rows) {
                    line.push_str(" ---: |");
                } else {
                    line.push_str(" --- |");
                }
            }
            line.push('\n');
            writer.write_all(line.as_bytes()).map_err(map_io)?;
            for row_idx in 0..rows.row_len() {
                if is_export_cancelled(cancel, row_idx) {
                    return Ok(false);
                }
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                line.push('|');
                for i in 0..columns.len() {
                    line.push(' ');
                    match row.get(i).unwrap_or(&CellValue::Null) {
                        CellValue::Null => line.push_str("NULL"),
                        v => line.push_str(&escape_md(&v.as_display_string())),
                    }
                    line.push_str(" |");
                }
                line.push('\n');
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            Ok(true)
        }
        ExportFormat::Xlsx => {
            let sheet = options.sheet_name.as_deref().unwrap_or("Result");
            if let Some(flag) = cancel {
                if rows.row_len() + 1 > crate::xlsx::XLSX_MAX_ROWS {
                    return Err(ZqlError::bad_request(
                        CoreMsg::XlsxExportRowsExceeded.text(),
                    ));
                }
                let mut stream = crate::xlsx::XlsxStreamWriter::new(writer, sheet, columns)?;
                for row_idx in 0..rows.row_len() {
                    if row_idx.is_multiple_of(256) && flag.load(Ordering::SeqCst) {
                        return Ok(false);
                    }
                    let row = rows.row_at(row_idx).unwrap_or(&[]);
                    stream.write_row(row)?;
                }
                let _ = stream.finish()?;
                Ok(true)
            } else {
                write_xlsx_to_writer(writer, sheet, columns, rows)?;
                Ok(true)
            }
        }
    }
}

fn write_json_stream<W: Write, R: CellRowSource + ?Sized>(
    writer: &mut W,
    columns: &[ResultColumn],
    rows: &R,
    cancel: Option<&AtomicBool>,
) -> ZqlResult<bool> {
    let map_io =
        |e: std::io::Error| ZqlError::internal(messages::format_export_json_write_failed(e));
    if rows.is_empty_rows() {
        writer.write_all(b"[]").map_err(map_io)?;
        return Ok(true);
    }
    let keys = unique_json_keys(columns);
    writer.write_all(b"[\n").map_err(map_io)?;
    let mut key_literals = Vec::with_capacity(keys.len());
    for key in &keys {
        let encoded = serde_json::to_string(key)
            .map_err(|e| ZqlError::internal(messages::format_export_json_key_failed(e)))?;
        key_literals.push(encoded);
    }
    let mut row_buf = Vec::with_capacity(256);
    for row_idx in 0..rows.row_len() {
        if is_export_cancelled(cancel, row_idx) {
            return Ok(false);
        }
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        row_buf.clear();
        if row_idx > 0 {
            row_buf.extend_from_slice(b",\n");
        }
        if key_literals.is_empty() {
            row_buf.extend_from_slice(b"  {}");
        } else {
            row_buf.extend_from_slice(b"  {\n");
            for (col_idx, key_lit) in key_literals.iter().enumerate() {
                if col_idx > 0 {
                    row_buf.extend_from_slice(b",\n");
                }
                row_buf.extend_from_slice(b"    ");
                row_buf.extend_from_slice(key_lit.as_bytes());
                row_buf.extend_from_slice(b": ");
                match row.get(col_idx).unwrap_or(&CellValue::Null) {
                    CellValue::Null => row_buf.extend_from_slice(b"null"),
                    CellValue::Bool(true) => row_buf.extend_from_slice(b"true"),
                    CellValue::Bool(false) => row_buf.extend_from_slice(b"false"),
                    CellValue::Int(n) => {
                        serde_json::to_writer(&mut row_buf, n).map_err(|e| {
                            ZqlError::internal(messages::format_export_json_num_failed(e))
                        })?;
                    }
                    CellValue::Float(f) => {
                        if let Some(num) = serde_json::Number::from_f64(*f) {
                            serde_json::to_writer(&mut row_buf, &num).map_err(|e| {
                                ZqlError::internal(messages::format_export_json_float_failed(e))
                            })?;
                        } else {
                            serde_json::to_writer(&mut row_buf, &f.to_string()).map_err(|e| {
                                ZqlError::internal(messages::format_export_json_float_failed(e))
                            })?;
                        }
                    }
                    CellValue::String(s) => {
                        serde_json::to_writer(&mut row_buf, s).map_err(|e| {
                            ZqlError::internal(messages::format_export_json_str_failed(e))
                        })?;
                    }
                }
            }
            row_buf.extend_from_slice(b"\n  }");
        }
        writer.write_all(&row_buf).map_err(map_io)?;
    }
    writer.write_all(b"\n]").map_err(map_io)?;
    Ok(true)
}

pub fn format_csv<R: CellRowSource + ?Sized>(
    columns: &[ResultColumn],
    rows: &R,
    with_bom: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    if with_bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    let mut line = String::new();
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        push_csv_cell(&mut line, &col.label);
    }
    line.push_str("\r\n");
    out.extend_from_slice(line.as_bytes());

    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        line.clear();
        for i in 0..columns.len() {
            if i > 0 {
                line.push(',');
            }
            if let Some(cell) = row.get(i)
                && !cell.is_null()
            {
                push_csv_cell(&mut line, &cell.as_display_string());
            }
        }
        line.push_str("\r\n");
        out.extend_from_slice(line.as_bytes());
    }
    out
}

fn push_csv_cell(out: &mut String, text: &str) {
    if text.contains([',', '"', '\r', '\n']) {
        out.push('"');
        for ch in text.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
    } else {
        out.push_str(text);
    }
}

/// 为 JSON 导出生成去重后的唯一列键名，防止同名列互相覆盖丢列。
fn unique_json_keys(columns: &[ResultColumn]) -> Vec<String> {
    let raw_names: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let trimmed = col.label.trim();
            if trimmed.is_empty() {
                format!("col_{}", idx + 1)
            } else {
                col.label.clone()
            }
        })
        .collect();

    let all_originals: HashSet<&str> = raw_names.iter().map(String::as_str).collect();
    let mut used: HashSet<String> = HashSet::with_capacity(columns.len());
    let mut keys = Vec::with_capacity(columns.len());

    for base in &raw_names {
        if used.insert(base.clone()) {
            keys.push(base.clone());
        } else {
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{base}_{suffix}");
                if !used.contains(&candidate) && !all_originals.contains(candidate.as_str()) {
                    used.insert(candidate.clone());
                    keys.push(candidate);
                    break;
                }
                suffix += 1;
            }
        }
    }
    keys
}

pub fn format_json<R: CellRowSource + ?Sized>(
    columns: &[ResultColumn],
    rows: &R,
) -> ZqlResult<Vec<u8>> {
    let mut out = Vec::with_capacity(
        rows.row_len()
            .saturating_mul(columns.len())
            .saturating_mul(16),
    );
    let _ = write_json_stream(&mut out, columns, rows, None)?;
    Ok(out)
}

fn default_quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn default_sql_literal(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => if *b { "1" } else { "0" }.into(),
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(f) if f.is_finite() => f.to_string(),
        CellValue::Float(f) => format!("'{}'", f.to_string().replace('\'', "''")),
        CellValue::String(s) => format!("'{}'", s.replace('\'', "''")),
    }
}

fn dialect_quote_ident(db_type: DbType, ident: &str) -> String {
    match db_type {
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql | DbType::ClickHouse => {
            format!("`{}`", ident.replace('`', "``"))
        }
        DbType::SqlServer => format!("[{}]", ident.replace(']', "]]")),
        _ => default_quote_ident(ident),
    }
}

/// Quote a single SQL identifier according to optional `db_type` (defaults to ANSI double quotes).
pub fn quote_sql_identifier_for_db(db_type: Option<DbType>, ident: &str) -> String {
    match db_type {
        Some(db) => dialect_quote_ident(db, ident),
        None => default_quote_ident(ident),
    }
}

fn fold_unquoted_ident(db_type: Option<DbType>, ident: &str) -> String {
    match db_type {
        Some(DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng | DbType::H2) => {
            ident.to_ascii_uppercase()
        }
        Some(DbType::PostgreSql) => ident.to_ascii_lowercase(),
        _ => ident.to_string(),
    }
}

/// Parse an optional qualified table name (`table`, `schema.table`, `catalog.schema.table`) into
/// `(segment, was_quoted)` pairs. Returns `None` on malformed quotes, empty segments, or injection
/// characters so callers safely fall back to quoting the entire raw string as a single identifier.
fn parse_qualified_table_segments(raw: &str) -> Option<Vec<(String, bool)>> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return None;
    }
    let mut i = 0usize;
    let mut segments = Vec::new();
    while i < len {
        let b = bytes[i];
        if matches!(b, b'"' | b'`' | b'[') {
            let close = if b == b'[' { b']' } else { b };
            i += 1;
            let mut seg = String::new();
            let mut closed = false;
            while i < len {
                if bytes[i] == close {
                    if i + 1 < len && bytes[i + 1] == close {
                        seg.push(close as char);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                let ch = raw[i..].chars().next()?;
                seg.push(ch);
                i += ch.len_utf8();
            }
            if !closed || seg.is_empty() {
                return None;
            }
            segments.push((seg, true));
            if i < len {
                if bytes[i] != b'.' || i + 1 >= len {
                    return None;
                }
                i += 1;
            }
        } else {
            let start = i;
            while i < len && bytes[i] != b'.' {
                let ch = raw[i..].chars().next()?;
                // Reject quote/comment/statement-break characters inside an unquoted segment
                if matches!(ch, '"' | '`' | '[' | ']' | '\'' | ';' | '\r' | '\n' | '\0') {
                    return None;
                }
                if (ch == '-' && i + 1 < len && bytes[i + 1] == b'-')
                    || (ch == '/' && i + 1 < len && bytes[i + 1] == b'*')
                {
                    return None;
                }
                i += ch.len_utf8();
            }
            let seg = raw[start..i].trim();
            if seg.is_empty() {
                return None;
            }
            segments.push((seg.to_string(), false));
            if i < len {
                // Must have another segment after '.'
                if i + 1 >= len {
                    return None;
                }
                i += 1;
            }
        }
        if segments.len() > 3 {
            return None;
        }
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments)
    }
}

/// Safely quote a target table reference (bare or `schema.table`, already-quoted or raw user input)
/// according to `db_type`, applying dialect unquoted-identifier case folding (Oracle/DM/H2 uppercase,
/// PostgreSQL lowercase) while preserving already-quoted segments and neutralizing SQL injection.
pub fn quote_sql_target_table(db_type: Option<DbType>, table: &str) -> String {
    let raw = table.trim();
    if let Some(segments) = parse_qualified_table_segments(raw) {
        segments
            .into_iter()
            .map(|(seg, was_quoted)| {
                let effective = if was_quoted {
                    seg
                } else {
                    fold_unquoted_ident(db_type, &seg)
                };
                quote_sql_identifier_for_db(db_type, &effective)
            })
            .collect::<Vec<_>>()
            .join(".")
    } else {
        quote_sql_identifier_for_db(db_type, raw)
    }
}

fn dialect_sql_literal(db_type: DbType, val: &CellValue) -> String {
    match val {
        CellValue::String(s) => {
            if db_type.is_mysql_compatible() {
                // Avoid backslash escaping ambiguity under NO_BACKSLASH_ESCAPES:
                // emit _utf8mb4 X'...' hex literal whenever the string contains '\' or NUL.
                if s.contains('\\') || s.contains('\0') {
                    format!("_utf8mb4 X'{}'", encode_hex_upper(s.as_bytes()))
                } else {
                    format!("'{}'", s.replace('\'', "''"))
                }
            } else if db_type == DbType::ClickHouse {
                format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
            } else if db_type == DbType::SqlServer && !s.is_ascii() {
                format!("N'{}'", s.replace('\'', "''"))
            } else {
                format!("'{}'", s.replace('\'', "''"))
            }
        }
        CellValue::Bool(b) if db_type == DbType::PostgreSql => {
            if *b { "TRUE" } else { "FALSE" }.into()
        }
        _ => default_sql_literal(val),
    }
}

fn is_oracle_temporal_type_name(type_name: Option<&str>) -> bool {
    let Some(t) = type_name else {
        return false;
    };
    let upper = t.trim().to_ascii_uppercase();
    upper.contains("TIMESTAMP")
        || upper == "DATE"
        || upper.starts_with("DATE(")
        || upper.starts_with("DATE ")
}

fn looks_like_iso_date_prefix(s: &str) -> bool {
    let b = s.trim().as_bytes();
    b.len() >= 10
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4] == b'-'
        && b[5].is_ascii_digit()
        && b[6].is_ascii_digit()
        && b[7] == b'-'
        && b[8].is_ascii_digit()
        && b[9].is_ascii_digit()
}

fn dialect_sql_literal_for_column(
    db_type: DbType,
    type_name: Option<&str>,
    val: &CellValue,
) -> String {
    if db_type.is_oracle_family()
        && let CellValue::String(s) = val
        && is_oracle_temporal_type_name(type_name)
        && looks_like_iso_date_prefix(s)
    {
        return format_oracle_temporal_literal(s);
    }
    dialect_sql_literal(db_type, val)
}

pub fn format_sql_inserts<R: CellRowSource + ?Sized>(
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> String {
    format_sql_inserts_with(
        table,
        columns,
        rows,
        default_quote_ident,
        default_sql_literal,
    )
}

/// 按指定数据库方言的标识符引用与字面量转义规则生成 `INSERT INTO` 语句。
/// 调用方可传入已限定并引用好的 `table`（如 `dialect.qualified_name(...)`）；
/// 若需要同时自动按方言转义与大小写折叠原始表名，请使用 [`format_sql_inserts_quoted`]。
pub fn format_sql_inserts_for_db<R: CellRowSource + ?Sized>(
    db_type: DbType,
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> String {
    let col_list = columns
        .iter()
        .map(|c| dialect_quote_ident(db_type, &c.label))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        out.push_str("INSERT INTO ");
        out.push_str(table);
        out.push_str(" (");
        out.push_str(&col_list);
        out.push_str(") VALUES (");
        for (i, col) in columns.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let cell = row.get(i).unwrap_or(&CellValue::Null);
            out.push_str(&dialect_sql_literal_for_column(
                db_type,
                col.type_name.as_deref(),
                cell,
            ));
        }
        out.push_str(");\n");
    }
    out
}

/// 按方言安全引用目标表（含 `schema.table` 与未引号标识符大小写折叠）及列名/字面量生成 `INSERT INTO` 语句。
pub fn format_sql_inserts_quoted<R: CellRowSource + ?Sized>(
    db_type: Option<DbType>,
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> String {
    let quoted_table = quote_sql_target_table(db_type, table);
    match db_type {
        Some(db) => format_sql_inserts_for_db(db, &quoted_table, columns, rows),
        None => format_sql_inserts(&quoted_table, columns, rows),
    }
}

/// 支持自定义标识符引用函数与字面量转义函数的 `INSERT INTO` 生成器。
pub fn format_sql_inserts_with<R: CellRowSource + ?Sized, FI, FL>(
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
    quote_ident: FI,
    format_literal: FL,
) -> String
where
    FI: Fn(&str) -> String,
    FL: Fn(&CellValue) -> String,
{
    let col_list = columns
        .iter()
        .map(|c| quote_ident(&c.label))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        out.push_str("INSERT INTO ");
        out.push_str(table);
        out.push_str(" (");
        out.push_str(&col_list);
        out.push_str(") VALUES (");
        for i in 0..columns.len() {
            if i > 0 {
                out.push_str(", ");
            }
            let cell = row.get(i).unwrap_or(&CellValue::Null);
            out.push_str(&format_literal(cell));
        }
        out.push_str(");\n");
    }
    out
}

pub fn format_xml<R: CellRowSource + ?Sized>(columns: &[ResultColumn], rows: &R) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
    let tags = unique_xml_tags(columns);
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        write_xml_row_into(&mut out, &tags, columns, row);
    }
    out.push_str("</rows>\n");
    out
}

pub fn format_markdown<R: CellRowSource + ?Sized>(columns: &[ResultColumn], rows: &R) -> String {
    if columns.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push('|');
    for c in columns {
        out.push(' ');
        out.push_str(&escape_md(&c.label));
        out.push_str(" |");
    }
    out.push('\n');
    out.push('|');
    for (idx, col) in columns.iter().enumerate() {
        if is_numeric_column(col, idx, rows) {
            out.push_str(" ---: |");
        } else {
            out.push_str(" --- |");
        }
    }
    out.push('\n');
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        out.push('|');
        for i in 0..columns.len() {
            out.push(' ');
            match row.get(i).unwrap_or(&CellValue::Null) {
                CellValue::Null => out.push_str("NULL"),
                v => out.push_str(&escape_md(&v.as_display_string())),
            }
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

fn is_numeric_column<R: CellRowSource + ?Sized>(
    col: &ResultColumn,
    col_idx: usize,
    rows: &R,
) -> bool {
    if let Some(type_name) = col.type_name.as_deref() {
        let base = type_name
            .trim()
            .split(['(', ' '])
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(
            base.as_str(),
            "INT"
                | "INTEGER"
                | "BIGINT"
                | "SMALLINT"
                | "TINYINT"
                | "MEDIUMINT"
                | "INT2"
                | "INT4"
                | "INT8"
                | "INT16"
                | "INT32"
                | "INT64"
                | "INT128"
                | "UINT8"
                | "UINT16"
                | "UINT32"
                | "UINT64"
                | "SERIAL"
                | "BIGSERIAL"
                | "SMALLSERIAL"
                | "FLOAT"
                | "FLOAT4"
                | "FLOAT8"
                | "FLOAT32"
                | "FLOAT64"
                | "DOUBLE"
                | "REAL"
                | "DECIMAL"
                | "NUMERIC"
                | "NUMBER"
                | "MONEY"
                | "SMALLMONEY"
                | "BINARY_FLOAT"
                | "BINARY_DOUBLE"
        ) {
            return true;
        }
    }
    let mut saw_value = false;
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        match row.get(col_idx) {
            None | Some(CellValue::Null) => {}
            Some(CellValue::Int(_)) | Some(CellValue::Float(_)) => saw_value = true,
            _ => return false,
        }
    }
    saw_value
}

fn escape_md(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', "<br/>")
}

/// W3C XML 1.0 (5th ed.) `NameStartChar` without `:` so exported element names never fail
/// namespace-aware XML parsers while preserving Unicode / CJK column labels.
fn is_xml_name_start_char(ch: char) -> bool {
    let cp = ch as u32;
    ch.is_ascii_alphabetic()
        || ch == '_'
        || (0xC0..=0xD6).contains(&cp)
        || (0xD8..=0xF6).contains(&cp)
        || (0xF8..=0x2FF).contains(&cp)
        || (0x370..=0x37D).contains(&cp)
        || (0x37F..=0x1FFF).contains(&cp)
        || (0x200C..=0x200D).contains(&cp)
        || (0x2070..=0x218F).contains(&cp)
        || (0x2C00..=0x2FEF).contains(&cp)
        || (0x3001..=0xD7FF).contains(&cp)
        || (0xF900..=0xFDCF).contains(&cp)
        || (0xFDF0..=0xFFFD).contains(&cp)
        || (0x10000..=0xEFFFF).contains(&cp)
}

/// W3C XML 1.0 (5th ed.) `NameChar` without `:`.
fn is_xml_name_char(ch: char) -> bool {
    let cp = ch as u32;
    is_xml_name_start_char(ch)
        || ch == '-'
        || ch == '.'
        || ch.is_ascii_digit()
        || cp == 0xB7
        || (0x0300..=0x036F).contains(&cp)
        || (0x203F..=0x2040).contains(&cp)
}

/// Sanitize a column label into a well-formed XML 1.0 element name, preserving valid Unicode
/// characters (such as CJK column names) and prefixing `_` when starting with a digit/dash/dot.
pub fn sanitize_xml_tag(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "col".into();
    }
    let mut out = String::with_capacity(trimmed.len() + 1);
    for (idx, ch) in trimmed.chars().enumerate() {
        if idx == 0 {
            if is_xml_name_start_char(ch) {
                out.push(ch);
            } else if is_xml_name_char(ch) {
                out.push('_');
                out.push(ch);
            } else {
                out.push('_');
            }
        } else if is_xml_name_char(ch) {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.chars().all(|c| c == '_') {
        "col".into()
    } else {
        out
    }
}

/// Build well-formed, deduplicated XML 1.0 element tag names for `columns`, preventing collisions
/// when multiple columns share the same label or sanitize to the same tag.
pub fn unique_xml_tags(columns: &[ResultColumn]) -> Vec<String> {
    let raw_tags: Vec<String> = columns
        .iter()
        .map(|col| sanitize_xml_tag(&col.label))
        .collect();
    let all_originals: HashSet<&str> = raw_tags.iter().map(String::as_str).collect();
    let mut used: HashSet<String> = HashSet::with_capacity(columns.len());
    let mut tags = Vec::with_capacity(columns.len());

    for base in &raw_tags {
        if used.insert(base.clone()) {
            tags.push(base.clone());
        } else {
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{base}_{suffix}");
                if !used.contains(&candidate) && !all_originals.contains(candidate.as_str()) {
                    used.insert(candidate.clone());
                    tags.push(candidate);
                    break;
                }
                suffix += 1;
            }
        }
    }
    tags
}

/// Append a single XML `<row>...</row>` block using precomputed [`unique_xml_tags`] and XML 1.0
/// escaping (stripping illegal XML 1.0 control characters).
pub fn write_xml_row_into(
    out: &mut String,
    tags: &[String],
    columns: &[ResultColumn],
    row: &[CellValue],
) {
    out.push_str("  <row>\n");
    for (i, tag) in tags.iter().enumerate() {
        let orig_label = columns.get(i).map(|c| c.label.as_str());
        let needs_name_attr = orig_label.is_some_and(|label| label != tag.as_str());
        match row.get(i).unwrap_or(&CellValue::Null) {
            CellValue::Null => {
                out.push_str("    <");
                out.push_str(tag);
                if let Some(label) = orig_label.filter(|_| needs_name_attr) {
                    out.push_str(" name=\"");
                    escape_xml_1_0_into(out, label);
                    out.push('"');
                }
                out.push_str(" nil=\"true\"/>\n");
            }
            val => {
                out.push_str("    <");
                out.push_str(tag);
                if let Some(label) = orig_label.filter(|_| needs_name_attr) {
                    out.push_str(" name=\"");
                    escape_xml_1_0_into(out, label);
                    out.push('"');
                }
                out.push('>');
                escape_xml_1_0_into(out, &val.as_display_string());
                out.push_str("</");
                out.push_str(tag);
                out.push_str(">\n");
            }
        }
    }
    out.push_str("  </row>\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cols() -> Vec<ResultColumn> {
        vec![
            ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("BIGINT".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "name".into(),
                label: "name".into(),
                type_name: Some("VARCHAR".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
        ]
    }

    #[test]
    fn csv_bom_json_sql_xml_markdown() {
        let cols = sample_cols();
        let rows = vec![
            vec![CellValue::Int(1), CellValue::String("a, \"b\"|c".into())],
            vec![CellValue::Int(2), CellValue::Null],
        ];
        let csv = format_csv(&cols, &rows, true);
        assert!(csv.starts_with(&[0xEF, 0xBB, 0xBF]));
        let csv_str = std::str::from_utf8(&csv[3..]).unwrap();
        assert!(csv_str.contains("\"a, \"\"b\"\"|c\""));

        let json = String::from_utf8(format_json(&cols, &rows).unwrap()).unwrap();
        assert!(json.contains("\"name\": null"));

        let sql = format_sql_inserts("users", &cols, &rows);
        assert!(sql.contains("INSERT INTO users (\"id\", \"name\") VALUES (1, 'a, \"b\"|c');"));
        assert!(sql.contains("VALUES (2, NULL);"));

        let xml = format_xml(&cols, &rows);
        assert!(xml.contains("<name nil=\"true\"/>"));

        let md = format_markdown(&cols, &rows);
        assert!(md.contains("a, \"b\"\\|c"));
        assert!(md.contains("| 2 | NULL |"));
        assert!(md.contains("| ---: | --- |"));
    }

    #[test]
    fn dialect_sql_inserts_markdown_backslash_and_json_duplicate_columns() {
        let cols = vec![
            ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("BIGINT".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "id_dup".into(),
                label: "id".into(),
                type_name: None,
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "id_2".into(),
                label: "id_2".into(),
                type_name: Some("VARCHAR".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
        ];
        let rows = vec![vec![
            CellValue::Int(10),
            CellValue::Int(20),
            CellValue::String(r"C:\tmp\|a'b 中文".into()),
        ]];

        // JSON 同名列去重且不撞已有列 `id_2`
        let json_bytes = format_json(&cols, &rows).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
        let obj = parsed[0].as_object().unwrap();
        assert_eq!(obj.len(), 3);
        assert_eq!(obj.get("id").and_then(|v| v.as_i64()), Some(10));
        assert_eq!(obj.get("id_3").and_then(|v| v.as_i64()), Some(20));
        assert_eq!(
            obj.get("id_2").and_then(|v| v.as_str()),
            Some(r"C:\tmp\|a'b 中文")
        );

        // Markdown 数值列右对齐（含无 type_name 但值全为整数的列）与反斜杠先于管道符转义
        let md = format_markdown(&cols, &rows);
        assert!(md.contains("| ---: | ---: | --- |"), "md:\n{md}");
        assert!(md.contains(r"C:\\tmp\\\|a'b 中文"), "md:\n{md}");

        // MySQL 方言感知导出：反引号 + NO_BACKSLASH_ESCAPES 安全的 _utf8mb4 X'...' 十六进制字面量
        let mysql_sql = format_sql_inserts_for_db(DbType::MySql, "`orders`", &cols, &rows);
        let expected_hex = encode_hex_upper(r"C:\tmp\|a'b 中文".as_bytes());
        assert!(
            mysql_sql.contains(&format!(
                "INSERT INTO `orders` (`id`, `id`, `id_2`) VALUES (10, 20, _utf8mb4 X'{expected_hex}');"
            )),
            "mysql_sql: {mysql_sql}"
        );

        // SQL Server 方言感知导出：方括号 + Unicode N'...'
        let mssql_sql =
            format_sql_inserts_for_db(DbType::SqlServer, "[dbo].[orders]", &cols, &rows);
        assert!(mssql_sql.contains("INSERT INTO [dbo].[orders] ([id], [id], [id_2]) VALUES (10, 20, N'C:\\tmp\\|a''b 中文');"));

        // 自定义闭包版本
        let custom = format_sql_inserts_with(
            "t",
            &cols[..1],
            &rows,
            |c| format!("<{c}>"),
            |v| format!("VAL({v})"),
        );
        assert_eq!(custom, "INSERT INTO t (<id>) VALUES (VAL(10));\n");
    }

    #[test]
    fn p1_13_ui11_r14_missing_target_error_code_table_quoting_and_oracle_temporal_literals() {
        let cols = sample_cols();
        let rows = vec![vec![CellValue::Int(1), CellValue::String("Alice".into())]];

        // Missing target_table returns top-level ErrorCode::SqlExportTargetRequired
        let err = export_result_with_dialect(
            ExportFormat::Sql,
            &cols,
            &rows,
            &ExportOptions::default(),
            Some(DbType::PostgreSql),
        )
        .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, ErrorCode::SqlExportTargetRequired);

        #[cfg(not(target_family = "wasm"))]
        {
            let tmp = std::env::temp_dir().join("zql_test_missing_target.sql");
            let file_err = export_result_to_file_with_dialect(
                &tmp,
                ExportFormat::Sql,
                &cols,
                &rows,
                &ExportOptions {
                    target_table: Some("   ".into()),
                    ..Default::default()
                },
                Some(DbType::MySql),
            )
            .unwrap_err();
            assert_eq!(file_err.status, 400);
            assert_eq!(file_err.code, ErrorCode::SqlExportTargetRequired);
        }

        // Dialect target_table quoting, unquoted case folding, already-quoted preservation & injection defense
        assert_eq!(
            quote_sql_target_table(Some(DbType::MySql), "orders"),
            "`orders`"
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::MySql), "`orders`"),
            "`orders`"
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::SqlServer), "dbo.order items"),
            "[dbo].[order items]"
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::SqlServer), "[dbo].[orders]"),
            "[dbo].[orders]"
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::Oracle), "sim_assetsprop"),
            "\"SIM_ASSETSPROP\""
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::Oracle), "\"sim_assetsprop\""),
            "\"sim_assetsprop\""
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::PostgreSql), "Public.Users"),
            "\"public\".\"users\""
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::PostgreSql), "users; DROP TABLE secrets; --"),
            "\"users; DROP TABLE secrets; --\""
        );
        assert_eq!(
            quote_sql_target_table(Some(DbType::MySql), "users`; DROP TABLE x"),
            "`users``; DROP TABLE x`"
        );

        // export_result_with_dialect quotes raw user target_table safely
        let bytes = export_result_with_dialect(
            ExportFormat::Sql,
            &cols,
            &rows,
            &ExportOptions {
                target_table: Some("hr.my_users".into()),
                ..Default::default()
            },
            Some(DbType::Oracle),
        )
        .unwrap();
        let sql_str = String::from_utf8(bytes).unwrap();
        assert!(sql_str.starts_with(
            "INSERT INTO \"HR\".\"MY_USERS\" (\"id\", \"name\") VALUES (1, 'Alice');"
        ));

        // Oracle temporal column literals in SQL export & helper
        assert_eq!(
            format_oracle_temporal_literal("2026-09-09"),
            "TO_DATE('2026-09-09', 'YYYY-MM-DD')"
        );
        assert_eq!(
            format_oracle_temporal_literal("2026-09-09 12:34:56"),
            "TO_TIMESTAMP('2026-09-09 12:34:56', 'YYYY-MM-DD HH24:MI:SS')"
        );
        assert_eq!(
            format_oracle_temporal_literal("2026-09-09 12:34:56.123456"),
            "TO_TIMESTAMP('2026-09-09 12:34:56.123456', 'YYYY-MM-DD HH24:MI:SS.FF')"
        );
        assert_eq!(
            format_oracle_temporal_literal("2026-09-09T12:34:56+08:00"),
            "TO_TIMESTAMP_TZ('2026-09-09 12:34:56+08:00', 'YYYY-MM-DD HH24:MI:SS TZH:TZM')"
        );
        assert_eq!(
            format_oracle_temporal_literal("2026-09-09T12:34:56.5Z"),
            "TO_TIMESTAMP_TZ('2026-09-09 12:34:56.5+00:00', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM')"
        );

        let ora_cols = vec![
            ResultColumn {
                key: "d".into(),
                label: "d".into(),
                type_name: Some("DATE".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "ts".into(),
                label: "ts".into(),
                type_name: Some("TIMESTAMP(6) WITH TIME ZONE".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
        ];
        let ora_rows = vec![vec![
            CellValue::String("2026-09-09".into()),
            CellValue::String("2026-09-09 12:34:56.123+08:00".into()),
        ]];
        let ora_sql =
            format_sql_inserts_quoted(Some(DbType::Oracle), "events", &ora_cols, &ora_rows);
        assert!(ora_sql.contains("INSERT INTO \"EVENTS\" (\"d\", \"ts\") VALUES (TO_DATE('2026-09-09', 'YYYY-MM-DD'), TO_TIMESTAMP_TZ('2026-09-09 12:34:56.123+08:00', 'YYYY-MM-DD HH24:MI:SS.FF TZH:TZM'));"), "got: {ora_sql}");

        // MySQL strings without backslash remain readable plain quoted strings
        let plain_mysql = format_sql_inserts_quoted(
            Some(DbType::MySql),
            "users",
            &cols,
            &[vec![CellValue::Int(1), CellValue::String("O'Brien".into())]],
        );
        assert_eq!(
            plain_mysql,
            "INSERT INTO `users` (`id`, `name`) VALUES (1, 'O''Brien');\n"
        );
    }

    #[test]
    fn xml_export_preserves_unicode_distinct_columns_and_strips_illegal_control_chars() {
        let cols = ["姓名", "地址", "a/b", "a b", "123", "!!!"].map(|s| ResultColumn {
            key: s.into(),
            label: s.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
        let rows = vec![vec![
            CellValue::from("A\u{0001}\u{0000}\u{000B}B\t\n😀"),
            CellValue::from("北京"),
            CellValue::from("v1"),
            CellValue::from("v2"),
            CellValue::Int(42),
            CellValue::Null,
        ]];

        let xml = format_xml(&cols, &rows);
        assert!(!xml.contains('\u{0001}'));
        assert!(!xml.contains('\u{0000}'));
        assert!(!xml.contains('\u{000B}'));
        assert!(xml.contains("<姓名>AB\t\n😀</姓名>"), "xml:\n{xml}");
        assert!(xml.contains("<地址>北京</地址>"), "xml:\n{xml}");
        assert!(xml.contains("<a_b name=\"a/b\">v1</a_b>"), "xml:\n{xml}");
        assert!(
            xml.contains("<a_b_2 name=\"a b\">v2</a_b_2>"),
            "xml:\n{xml}"
        );
        assert!(xml.contains("<_123 name=\"123\">42</_123>"), "xml:\n{xml}");
        assert!(
            xml.contains("<col name=\"!!!\" nil=\"true\"/>"),
            "xml:\n{xml}"
        );
        assert_eq!(xml.matches("<__>").count(), 0);

        // Must parse cleanly under strict quick-xml parser (memory & file export match)
        let mut reader = quick_xml::Reader::from_str(&xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => {}
                Err(e) => panic!("invalid XML produced: {e}\n{xml}"),
            }
            buf.clear();
        }

        #[cfg(not(target_family = "wasm"))]
        {
            let dir = std::env::temp_dir().join(format!(
                "zql-xml-exp-{}-{}",
                std::process::id(),
                EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let file_path = dir.join("out.xml");
            let len = export_result_to_file(
                &file_path,
                ExportFormat::Xml,
                &cols,
                &rows,
                &ExportOptions::default(),
            )
            .unwrap();
            let file_xml = std::fs::read_to_string(&file_path).unwrap();
            assert_eq!(len as usize, file_xml.len());
            assert_eq!(file_xml, xml);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn write_export_to_writer_streams_all_formats_in_memory_and_honors_cancel() {
        let cols = sample_cols();
        let rows = vec![
            vec![CellValue::Int(1), CellValue::from("Alice")],
            vec![CellValue::Int(2), CellValue::Null],
        ];
        let opts = ExportOptions {
            csv_bom: true,
            target_table: Some("users".into()),
            sheet_name: Some("Users".into()),
        };

        for format in [
            ExportFormat::Csv,
            ExportFormat::Json,
            ExportFormat::Sql,
            ExportFormat::Xml,
            ExportFormat::Markdown,
            ExportFormat::Xlsx,
        ] {
            let mut cursor = std::io::Cursor::new(Vec::new());
            let completed = write_export_to_writer(
                &mut cursor,
                format,
                &cols,
                &rows,
                &opts,
                Some(DbType::PostgreSql),
                None,
            )
            .unwrap();
            assert!(completed);
            assert!(!cursor.into_inner().is_empty(), "empty output for {format:?}");
        }

        let cancelled = AtomicBool::new(true);
        let mut cursor = std::io::Cursor::new(Vec::new());
        let completed = write_export_to_writer(
            &mut cursor,
            ExportFormat::Csv,
            &cols,
            &rows,
            &opts,
            None,
            Some(&cancelled),
        )
        .unwrap();
        assert!(!completed);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn cancellable_overwrite_export_never_loses_both_old_and_new_files() {
        let dir = std::env::temp_dir().join(format!(
            "zql-cancel-exp-{}-{}",
            std::process::id(),
            EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("existing.csv");
        let cols = sample_cols();
        let rows = vec![vec![CellValue::Int(1), CellValue::from("new_value")]];

        // 1. Cancel triggered immediately BEFORE rename -> original file stays intact, no .part left
        std::fs::write(&dest, b"ORIGINAL_CONTENT").unwrap();
        let flag = AtomicBool::new(false);
        let outcome = export_result_to_file_inner(
            &dest,
            ExportFormat::Csv,
            &cols,
            &rows,
            &ExportOptions::default(),
            None,
            Some(&flag),
            || flag.store(true, Ordering::SeqCst),
        )
        .unwrap();
        assert_eq!(outcome, None);
        assert_eq!(std::fs::read(&dest).unwrap(), b"ORIGINAL_CONTENT");
        let leftover_parts: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftover_parts.is_empty(), "temp .part file leaked");

        // 2. Cancel triggered AFTER publish -> returns completed and new file stays intact
        let flag_after = AtomicBool::new(false);
        let written = export_result_to_file_with_cancel(
            &dest,
            ExportFormat::Csv,
            &cols,
            &rows,
            &ExportOptions::default(),
            None,
            &flag_after,
        )
        .unwrap();
        flag_after.store(true, Ordering::SeqCst);
        assert!(written.is_some());
        let content = std::fs::read_to_string(&dest).unwrap();
        assert!(
            content.contains("new_value"),
            "published file lost: {content}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
