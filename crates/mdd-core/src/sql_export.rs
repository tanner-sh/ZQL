use crate::enums::ExportFormat;
use crate::error::{ErrorCode, MddError, MddResult};
use crate::models::{CellValue, ResultColumn};
use crate::xlsx::write_xlsx;

#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub csv_bom: bool,
    pub target_table: Option<String>,
    pub sheet_name: Option<String>,
}

/// Format query/table rows into any of the 6 supported MyDataDev export formats.
pub fn export_result(
    format: ExportFormat,
    columns: &[ResultColumn],
    rows: &[Vec<CellValue>],
    options: &ExportOptions,
) -> MddResult<Vec<u8>> {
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
                    MddError::bad_request("导出为 SQL 时必须指定目标表名。")
                        .with_details(serde_json::json!({ "code": ErrorCode::SqlExportTargetRequired }))
                })?;
            Ok(format_sql_inserts(table, columns, rows).into_bytes())
        }
        ExportFormat::Xml => Ok(format_xml(columns, rows).into_bytes()),
        ExportFormat::Markdown => Ok(format_markdown(columns, rows).into_bytes()),
        ExportFormat::Xlsx => {
            let sheet = options.sheet_name.as_deref().unwrap_or("Result");
            write_xlsx(sheet, columns, rows)
        }
    }
}

pub fn format_csv(columns: &[ResultColumn], rows: &[Vec<CellValue>], with_bom: bool) -> Vec<u8> {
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

    for row in rows {
        line.clear();
        for i in 0..columns.len() {
            if i > 0 {
                line.push(',');
            }
            if let Some(cell) = row.get(i) {
                if !cell.is_null() {
                    push_csv_cell(&mut line, &cell.as_display_string());
                }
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

pub fn format_json(columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> MddResult<Vec<u8>> {
    let records: Vec<serde_json::Map<String, serde_json::Value>> = rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::with_capacity(columns.len());
            for (i, col) in columns.iter().enumerate() {
                let val = match row.get(i).unwrap_or(&CellValue::Null) {
                    CellValue::Null => serde_json::Value::Null,
                    CellValue::Bool(b) => serde_json::Value::Bool(*b),
                    CellValue::Int(n) => serde_json::Value::Number((*n).into()),
                    CellValue::Float(f) => serde_json::Number::from_f64(*f)
                        .map(serde_json::Value::Number)
                        .unwrap_or_else(|| serde_json::Value::String(f.to_string())),
                    CellValue::String(s) => serde_json::Value::String(s.clone()),
                };
                obj.insert(col.label.clone(), val);
            }
            obj
        })
        .collect();
    serde_json::to_vec_pretty(&records)
        .map_err(|e| MddError::internal(format!("JSON 导出序列化失败：{e}")))
}

pub fn format_sql_inserts(table: &str, columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> String {
    let col_list = columns
        .iter()
        .map(|c| format!("\"{}\"", c.label.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    for row in rows {
        out.push_str("INSERT INTO ");
        out.push_str(table);
        out.push_str(" (");
        out.push_str(&col_list);
        out.push_str(") VALUES (");
        for i in 0..columns.len() {
            if i > 0 {
                out.push_str(", ");
            }
            match row.get(i).unwrap_or(&CellValue::Null) {
                CellValue::Null => out.push_str("NULL"),
                CellValue::Bool(b) => out.push_str(if *b { "1" } else { "0" }),
                CellValue::Int(n) => out.push_str(&n.to_string()),
                CellValue::Float(f) if f.is_finite() => out.push_str(&f.to_string()),
                CellValue::Float(f) => {
                    out.push('\'');
                    out.push_str(&f.to_string());
                    out.push('\'');
                }
                CellValue::String(s) => {
                    out.push('\'');
                    out.push_str(&s.replace('\'', "''"));
                    out.push('\'');
                }
            }
        }
        out.push_str(");\n");
    }
    out
}

pub fn format_xml(columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
    for row in rows {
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

pub fn format_markdown(columns: &[ResultColumn], rows: &[Vec<CellValue>]) -> String {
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
    for _ in columns {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in rows {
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

fn escape_md(s: &str) -> String {
    s.replace('|', "\\|")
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
            ResultColumn { key: "id".into(), label: "id".into(), type_name: Some("BIGINT".into()), nullable: false, source_table: None, source_column: None, editable: false },
            ResultColumn { key: "name".into(), label: "name".into(), type_name: Some("VARCHAR".into()), nullable: true, source_table: None, source_column: None, editable: false },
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
    }
}
