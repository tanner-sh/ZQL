use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

use crate::errors::CliError;
use crate::i18n::CliMsg;
use crate::types::OutputFormat;

const MAX_COLUMN_WIDTH: usize = 80;

/// Resolve effective output format: explicit flag wins, otherwise `table` on TTY and `json` when piped.
pub fn resolve_output_format(explicit: Option<OutputFormat>, is_tty: bool) -> OutputFormat {
    explicit.unwrap_or(if is_tty {
        OutputFormat::Table
    } else {
        OutputFormat::Json
    })
}

/// Format a JSON cell value for human-readable table or CSV output.
pub fn format_cell_value(val: &Value, null_marker: &str) -> String {
    match val {
        Value::Null => null_marker.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(val).unwrap_or_default(),
    }
}

/// Terminal display width of a string (CJK wide characters occupy 2 cells).
pub fn display_width(text: &str) -> usize {
    let mut width = 0;
    for ch in text.chars() {
        width += char_display_width(ch);
    }
    width
}

fn char_display_width(ch: char) -> usize {
    let code = ch as u32;
    if (0x1100..=0x115F).contains(&code)
        || (0x2E80..=0xA4CF).contains(&code)
        || (0xAC00..=0xD7A3).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
        || (0xFE10..=0xFE6F).contains(&code)
        || (0xFF00..=0xFF60).contains(&code)
        || (0xFFE0..=0xFFE6).contains(&code)
        || (0x20000..=0x2FFFD).contains(&code)
    {
        2
    } else {
        1
    }
}

fn sanitize_single_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

fn truncate_display(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let w = char_display_width(ch);
        if width + w > max_width - 1 {
            break;
        }
        out.push(ch);
        width += w;
    }
    out.push('…');
    out
}

fn pad_end_display(text: &str, target_width: usize) -> String {
    let current = display_width(text);
    let pad = target_width.saturating_sub(current);
    let mut out = String::with_capacity(text.len() + pad);
    out.push_str(text);
    for _ in 0..pad {
        out.push(' ');
    }
    out
}

/// Render a crisp Unicode box-drawing table with CJK-aware column alignment.
pub fn format_table(headers: &[String], rows: &[Vec<Value>]) -> String {
    if headers.is_empty() {
        return String::new();
    }
    let clean_headers: Vec<String> = headers
        .iter()
        .map(|h| truncate_display(&sanitize_single_line(h), MAX_COLUMN_WIDTH))
        .collect();

    let clean_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            (0..headers.len())
                .map(|i| {
                    let raw = row
                        .get(i)
                        .map(|v| format_cell_value(v, "NULL"))
                        .unwrap_or_default();
                    truncate_display(&sanitize_single_line(&raw), MAX_COLUMN_WIDTH)
                })
                .collect()
        })
        .collect();

    let mut widths: Vec<usize> = clean_headers
        .iter()
        .map(|h| display_width(h).max(1))
        .collect();

    for row in &clean_rows {
        for (i, cell) in row.iter().enumerate() {
            let w = display_width(cell);
            if w > widths[i] {
                widths[i] = w.min(MAX_COLUMN_WIDTH);
            }
        }
    }

    let make_border = |left: &str, mid: &str, right: &str| -> String {
        let segments: Vec<String> = widths.iter().map(|&w| "─".repeat(w + 2)).collect();
        format!("{left}{}{right}", segments.join(mid))
    };

    let format_row = |cells: &[String]| -> String {
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| format!(" {} ", pad_end_display(cell, widths[i])))
            .collect();
        format!("│{}│", parts.join("│"))
    };

    let mut lines = Vec::with_capacity(clean_rows.len() + 4);
    lines.push(make_border("┌", "┬", "┐"));
    lines.push(format_row(&clean_headers));
    lines.push(make_border("├", "┼", "┤"));
    for row in &clean_rows {
        lines.push(format_row(row));
    }
    lines.push(make_border("└", "┴", "┘"));
    lines.join("\n")
}

/// Render RFC 4180 CSV output.
pub fn format_csv(headers: &[String], rows: &[Vec<Value>]) -> String {
    let mut wtr = csv::Writer::from_writer(Vec::new());
    let _ = wtr.write_record(headers);
    for row in rows {
        let fields: Vec<String> = (0..headers.len())
            .map(|i| {
                row.get(i)
                    .map(|v| format_cell_value(v, ""))
                    .unwrap_or_default()
            })
            .collect();
        let _ = wtr.write_record(&fields);
    }
    let bytes = wtr.into_inner().unwrap_or_default();
    String::from_utf8(bytes)
        .unwrap_or_default()
        .trim_end_matches(['\r', '\n'])
        .to_string()
}

fn deduplicate_headers(headers: &[String]) -> Vec<String> {
    let mut reserved: HashSet<String> = headers.iter().cloned().collect();
    let mut next_suffix: HashMap<&str, usize> = HashMap::new();
    headers
        .iter()
        .map(|h| {
            if let Some(suffix) = next_suffix.get_mut(h.as_str()) {
                let mut candidate = format!("{h}_{}", *suffix);
                *suffix += 1;
                while reserved.contains(&candidate) {
                    candidate = format!("{h}_{}", *suffix);
                    *suffix += 1;
                }
                reserved.insert(candidate.clone());
                candidate
            } else {
                next_suffix.insert(h.as_str(), 2);
                h.clone()
            }
        })
        .collect()
}

/// Escape a cell string for safe rendering inside a GitHub Flavored Markdown table.
pub fn escape_markdown_cell(text: &str) -> String {
    sanitize_single_line(text).replace('|', "\\|")
}

/// Render a GitHub Flavored Markdown table suitable for PR comments and CI summaries.
pub fn format_markdown_table(headers: &[String], rows: &[Vec<Value>]) -> String {
    if headers.is_empty() {
        return String::new();
    }
    let header_line = format!(
        "| {} |",
        headers
            .iter()
            .map(|h| escape_markdown_cell(h))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let sep_line = format!(
        "| {} |",
        headers.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")
    );
    let mut lines = Vec::with_capacity(rows.len() + 2);
    lines.push(header_line);
    lines.push(sep_line);
    for row in rows {
        let cells: Vec<String> = (0..headers.len())
            .map(|i| {
                let raw = row
                    .get(i)
                    .map(|v| format_cell_value(v, "NULL"))
                    .unwrap_or_default();
                escape_markdown_cell(&raw)
            })
            .collect();
        lines.push(format!("| {} |", cells.join(" | ")));
    }
    lines.join("\n")
}

/// Format tabular rows in any of the 5 output formats (`table`, `json`, `ndjson`, `csv`, `markdown`).
pub fn format_tabular(
    format: OutputFormat,
    headers: &[String],
    rows: &[Vec<Value>],
    raw_json: Option<&Value>,
) -> String {
    match format {
        OutputFormat::Json => {
            if let Some(raw) = raw_json {
                return serde_json::to_string_pretty(raw).unwrap_or_else(|_| "null".to_string());
            }
            let keys = deduplicate_headers(headers);
            let objects: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let mut map = Map::new();
                    for (i, key) in keys.iter().enumerate() {
                        map.insert(key.clone(), row.get(i).cloned().unwrap_or(Value::Null));
                    }
                    Value::Object(map)
                })
                .collect();
            serde_json::to_string_pretty(&objects).unwrap_or_else(|_| "[]".to_string())
        }
        OutputFormat::Ndjson => {
            let keys = deduplicate_headers(headers);
            rows.iter()
                .map(|row| {
                    let mut map = Map::new();
                    for (i, key) in keys.iter().enumerate() {
                        map.insert(key.clone(), row.get(i).cloned().unwrap_or(Value::Null));
                    }
                    serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".to_string())
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        OutputFormat::Csv => format_csv(headers, rows),
        OutputFormat::Table => format_table(headers, rows),
        OutputFormat::Markdown => format_markdown_table(headers, rows),
    }
}

/// Format key-value pairs in any of the 5 output formats.
pub fn format_key_value(
    format: OutputFormat,
    entries: &[(String, Value)],
    raw_json: Option<&Value>,
) -> String {
    match format {
        OutputFormat::Json => {
            if let Some(raw) = raw_json {
                return serde_json::to_string_pretty(raw).unwrap_or_else(|_| "null".to_string());
            }
            let mut map = Map::new();
            for (k, v) in entries {
                map.insert(k.clone(), v.clone());
            }
            serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Ndjson => {
            if let Some(raw) = raw_json {
                return serde_json::to_string(raw).unwrap_or_else(|_| "null".to_string());
            }
            let mut map = Map::new();
            for (k, v) in entries {
                map.insert(k.clone(), v.clone());
            }
            serde_json::to_string(&Value::Object(map)).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Csv => {
            let headers = vec!["key".to_string(), "value".to_string()];
            let rows: Vec<Vec<Value>> = entries
                .iter()
                .map(|(k, v)| vec![Value::String(k.clone()), v.clone()])
                .collect();
            format_csv(&headers, &rows)
        }
        OutputFormat::Markdown => {
            let headers = vec![
                CliMsg::ColField.text().to_string(),
                CliMsg::ColValue.text().to_string(),
            ];
            let rows: Vec<Vec<Value>> = entries
                .iter()
                .map(|(k, v)| {
                    let rendered = format_cell_value(v, "-");
                    vec![Value::String(k.clone()), Value::String(rendered)]
                })
                .collect();
            format_markdown_table(&headers, &rows)
        }
        OutputFormat::Table => {
            let key_width = entries
                .iter()
                .map(|(k, _)| display_width(k))
                .max()
                .unwrap_or(4)
                .max(4);
            entries
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}  {}",
                        pad_end_display(k, key_width),
                        format_cell_value(v, "-")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

/// Format a structured CLI error (`[CODE] message` in text/table/csv/markdown or JSON envelope in json/ndjson).
pub fn format_error_output(err: &CliError, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json | OutputFormat::Ndjson => {
            let mut map = Map::new();
            map.insert("ok".to_string(), Value::Bool(false));
            map.insert("code".to_string(), Value::String(err.code.clone()));
            map.insert("message".to_string(), Value::String(err.message.clone()));
            if let Some(details) = &err.details {
                map.insert("details".to_string(), details.clone());
            }
            serde_json::to_string(&Value::Object(map))
                .unwrap_or_else(|_| format!(r#"{{"ok":false,"code":"{}"}}"#, err.code))
        }
        OutputFormat::Table | OutputFormat::Csv | OutputFormat::Markdown => {
            format!("[{}] {}", err.code, err.message)
        }
    }
}
