use crate::enums::{DbType, ExportFormat};
use crate::error::{ErrorCode, ZqlError, ZqlResult};
use crate::i18n::{CoreMsg, messages};
use crate::models::{CellRowSource, CellValue, ResultColumn};
use crate::xlsx::{write_xlsx, write_xlsx_to_writer};
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static EXPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub csv_bom: bool,
    pub target_table: Option<String>,
    pub sheet_name: Option<String>,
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

/// Dialect-aware variant of [`export_result`] that quotes SQL identifiers and escapes literals
/// according to `db_type` when exporting [`ExportFormat::Sql`].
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
                .ok_or_else(|| {
                    ZqlError::bad_request(CoreMsg::SqlExportTargetRequired.text())
                        .with_details(serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired }))
                })?;
            let sql = match db_type {
                Some(db) => format_sql_inserts_for_db(db, table, columns, rows),
                None => format_sql_inserts(table, columns, rows),
            };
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
pub fn export_result_to_file_with_dialect<R: CellRowSource + ?Sized>(
    destination: &Path,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
) -> ZqlResult<u64> {
    if format == ExportFormat::Sql
        && options
            .target_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Err(ZqlError::bad_request(CoreMsg::SqlExportTargetRequired.text())
            .with_details(serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired })));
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
    let part_path = parent.join(format!(
        ".{stem}.{}.{nanos}.{seq}.part",
        std::process::id()
    ));
    let write_outcome = (|| -> ZqlResult<u64> {
        let file = File::create(&part_path)
            .map_err(|e| ZqlError::internal(messages::format_export_create_tmp_failed(e)))?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        write_export_to_writer(&mut writer, format, columns, rows, options, db_type)?;
        writer
            .flush()
            .map_err(|e| ZqlError::internal(messages::format_export_flush_failed(e)))?;
        let file = writer
            .into_inner()
            .map_err(|e| ZqlError::internal(messages::format_export_finalize_tmp_failed(e)))?;
        let len = file
            .metadata()
            .map(|m| m.len())
            .unwrap_or(0);
        drop(file);
        std::fs::rename(&part_path, destination)
            .map_err(|e| ZqlError::internal(messages::format_export_rename_failed(e)))?;
        Ok(len)
    })();
    if write_outcome.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    write_outcome
}

fn write_export_to_writer<W: Write + Seek, R: CellRowSource + ?Sized>(
    writer: &mut W,
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &R,
    options: &ExportOptions,
    db_type: Option<DbType>,
) -> ZqlResult<()> {
    let map_io = |e: std::io::Error| ZqlError::internal(messages::format_export_write_data_failed(e));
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
            Ok(())
        }
        ExportFormat::Json => write_json_stream(writer, columns, rows),
        ExportFormat::Sql => {
            let table = options
                .target_table
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ZqlError::bad_request(CoreMsg::SqlExportTargetRequired.text())
                        .with_details(serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired }))
                })?;
            let col_list = columns
                .iter()
                .map(|c| match db_type {
                    Some(db) => dialect_quote_ident(db, &c.label),
                    None => default_quote_ident(&c.label),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut line = String::with_capacity(256);
            for row_idx in 0..rows.row_len() {
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                line.push_str("INSERT INTO ");
                line.push_str(table);
                line.push_str(" (");
                line.push_str(&col_list);
                line.push_str(") VALUES (");
                for i in 0..columns.len() {
                    if i > 0 {
                        line.push_str(", ");
                    }
                    let cell = row.get(i).unwrap_or(&CellValue::Null);
                    let lit = match db_type {
                        Some(db) => dialect_sql_literal(db, cell),
                        None => default_sql_literal(cell),
                    };
                    line.push_str(&lit);
                }
                line.push_str(");\n");
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            Ok(())
        }
        ExportFormat::Xml => {
            writer
                .write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n")
                .map_err(map_io)?;
            let tags: Vec<String> = columns.iter().map(|c| sanitize_xml_tag(&c.label)).collect();
            let mut line = String::with_capacity(256);
            for row_idx in 0..rows.row_len() {
                let row = rows.row_at(row_idx).unwrap_or(&[]);
                line.clear();
                line.push_str("  <row>\n");
                for (i, tag) in tags.iter().enumerate() {
                    match row.get(i).unwrap_or(&CellValue::Null) {
                        CellValue::Null => {
                            line.push_str("    <");
                            line.push_str(tag);
                            line.push_str(" nil=\"true\"/>\n");
                        }
                        val => {
                            line.push_str("    <");
                            line.push_str(tag);
                            line.push('>');
                            line.push_str(&escape_xml(&val.as_display_string()));
                            line.push_str("</");
                            line.push_str(tag);
                            line.push_str(">\n");
                        }
                    }
                }
                line.push_str("  </row>\n");
                writer.write_all(line.as_bytes()).map_err(map_io)?;
            }
            writer.write_all(b"</rows>\n").map_err(map_io)?;
            Ok(())
        }
        ExportFormat::Markdown => {
            if columns.is_empty() {
                return Ok(());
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
            Ok(())
        }
        ExportFormat::Xlsx => {
            let sheet = options.sheet_name.as_deref().unwrap_or("Result");
            write_xlsx_to_writer(writer, sheet, columns, rows)
        }
    }
}

fn write_json_stream<W: Write, R: CellRowSource + ?Sized>(
    writer: &mut W,
    columns: &[ResultColumn],
    rows: &R,
) -> ZqlResult<()> {
    let map_io = |e: std::io::Error| ZqlError::internal(messages::format_export_json_write_failed(e));
    if rows.is_empty_rows() {
        writer.write_all(b"[]").map_err(map_io)?;
        return Ok(());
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
                        serde_json::to_writer(&mut row_buf, n)
                            .map_err(|e| ZqlError::internal(messages::format_export_json_num_failed(e)))?;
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
    Ok(())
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
                && !cell.is_null() {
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
    let mut out = Vec::with_capacity(rows.row_len().saturating_mul(columns.len()).saturating_mul(16));
    write_json_stream(&mut out, columns, rows)?;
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

fn dialect_sql_literal(db_type: DbType, val: &CellValue) -> String {
    match val {
        CellValue::String(s) => {
            if db_type.is_mysql_compatible() || db_type == DbType::ClickHouse {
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

pub fn format_sql_inserts<R: CellRowSource + ?Sized>(
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> String {
    format_sql_inserts_with(table, columns, rows, default_quote_ident, default_sql_literal)
}

/// 按指定数据库方言的标识符引用与字面量转义规则生成 `INSERT INTO` 语句。
/// 调用方可传入已限定并引用好的 `table`（如 `dialect.qualified_name(...)`）。
pub fn format_sql_inserts_for_db<R: CellRowSource + ?Sized>(
    db_type: DbType,
    table: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> String {
    format_sql_inserts_with(
        table,
        columns,
        rows,
        |ident| dialect_quote_ident(db_type, ident),
        |val| dialect_sql_literal(db_type, val),
    )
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
    for row_idx in 0..rows.row_len() {
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        out.push_str("  <row>\n");
        for (i, col) in columns.iter().enumerate() {
            let tag = sanitize_xml_tag(&col.label);
            match row.get(i).unwrap_or(&CellValue::Null) {
                CellValue::Null => out.push_str(&format!("    <{tag} nil=\"true\"/>\n")),
                val => out.push_str(&format!(
                    "    <{tag}>{}</{tag}>\n",
                    escape_xml(&val.as_display_string())
                )),
            }
        }
        out.push_str("  </row>\n");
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

fn sanitize_xml_tag(name: &str) -> String {
    let mut out = String::new();
    for (idx, ch) in name.chars().enumerate() {
        let valid = if idx == 0 {
            ch.is_ascii_alphabetic() || ch == '_'
        } else {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
        };
        out.push(if valid { ch } else { '_' });
    }
    if out.is_empty() { "col".into() } else { out }
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cols() -> Vec<ResultColumn> {
        vec![
            ResultColumn { key: "id".into(), label: "id".into(), type_name: Some("BIGINT".into()), nullable: false, source_table: None, source_column: None, editable: false, remarks: None },
            ResultColumn { key: "name".into(), label: "name".into(), type_name: Some("VARCHAR".into()), nullable: true, source_table: None, source_column: None, editable: false, remarks: None },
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
            ResultColumn { key: "id".into(), label: "id".into(), type_name: Some("BIGINT".into()), nullable: false, source_table: None, source_column: None, editable: false, remarks: None },
            ResultColumn { key: "id_dup".into(), label: "id".into(), type_name: None, nullable: true, source_table: None, source_column: None, editable: false, remarks: None },
            ResultColumn { key: "id_2".into(), label: "id_2".into(), type_name: Some("VARCHAR".into()), nullable: true, source_table: None, source_column: None, editable: false, remarks: None },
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
        assert_eq!(obj.get("id_2").and_then(|v| v.as_str()), Some(r"C:\tmp\|a'b 中文"));

        // Markdown 数值列右对齐（含无 type_name 但值全为整数的列）与反斜杠先于管道符转义
        let md = format_markdown(&cols, &rows);
        assert!(md.contains("| ---: | ---: | --- |"), "md:\n{md}");
        assert!(md.contains(r"C:\\tmp\\\|a'b 中文"), "md:\n{md}");

        // MySQL 方言感知导出：反引号 + 反斜杠转义
        let mysql_sql = format_sql_inserts_for_db(DbType::MySql, "`orders`", &cols, &rows);
        assert!(mysql_sql.contains("INSERT INTO `orders` (`id`, `id`, `id_2`) VALUES (10, 20, 'C:\\\\tmp\\\\|a''b 中文');"));

        // SQL Server 方言感知导出：方括号 + Unicode N'...'
        let mssql_sql = format_sql_inserts_for_db(DbType::SqlServer, "[dbo].[orders]", &cols, &rows);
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
}
