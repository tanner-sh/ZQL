use crate::error::{ZqlError, ZqlResult};
use crate::models::{CellValue, ResultColumn};
use chrono::{Duration, NaiveDate, NaiveDateTime};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const XLSX_MAX_ROWS: usize = 1_048_576;
pub const XLSX_MAX_CELL_CHARS: usize = 32_767;
/// Excel IEEE-754 double precision holds at most 15 significant decimal digits reliably.
/// Integers exceeding 15 digits (e.g. 19-digit Snowflake IDs) MUST be serialized as strings!
const MAX_SAFE_EXCEL_INT: i64 = 999_999_999_999_999;

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;

const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;

/// Write a minimal single-worksheet OOXML `.xlsx` (inline strings, >15-digit ints forced to string,
/// XML 1.0 illegal control characters stripped while preserving supplementary Unicode planes).
pub fn write_xlsx(
    sheet_name: &str,
    columns: &[ResultColumn],
    rows: &[Vec<CellValue>],
) -> ZqlResult<Vec<u8>> {
    if rows.len() + 1 > XLSX_MAX_ROWS {
        return Err(ZqlError::bad_request("导出行数超过 Excel 单表上限。"));
    }
    let clean_name = sanitize_sheet_name(sheet_name);
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let write_part = |zip: &mut ZipWriter<&mut Cursor<Vec<u8>>>, name: &str, body: &str| -> ZqlResult<()> {
            zip.start_file(name, opts)
                .map_err(|e| ZqlError::internal(format!("写入 xlsx 失败：{e}")))?;
            zip.write_all(body.as_bytes())
                .map_err(|e| ZqlError::internal(format!("写入 xlsx 失败：{e}")))?;
            Ok(())
        };

        write_part(&mut zip, "[Content_Types].xml", CONTENT_TYPES)?;
        write_part(&mut zip, "_rels/.rels", ROOT_RELS)?;
        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            escape_xml_1_0(&clean_name)
        );
        write_part(&mut zip, "xl/workbook.xml", &workbook)?;
        write_part(&mut zip, "xl/_rels/workbook.xml.rels", WORKBOOK_RELS)?;

        zip.start_file("xl/worksheets/sheet1.xml", opts)
            .map_err(|e| ZqlError::internal(format!("写入 xlsx 工作表失败：{e}")))?;

        let mut sheet = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );

        // Header row (r=1)
        sheet.push_str("<row r=\"1\">");
        for (idx, col) in columns.iter().enumerate() {
            let cell_ref = cell_reference(idx + 1, 1);
            write_inline_string(&mut sheet, &cell_ref, &col.label);
        }
        sheet.push_str("</row>");

        // Data rows
        for (r_idx, row) in rows.iter().enumerate() {
            let row_num = r_idx + 2;
            sheet.push_str(&format!("<row r=\"{row_num}\">"));
            for c_idx in 0..columns.len() {
                if let Some(val) = row.get(c_idx) {
                    let cell_ref = cell_reference(c_idx + 1, row_num);
                    write_cell(&mut sheet, &cell_ref, val);
                }
            }
            sheet.push_str("</row>");
        }

        sheet.push_str("</sheetData></worksheet>");
        zip.write_all(sheet.as_bytes())
            .map_err(|e| ZqlError::internal(format!("写入 xlsx 数据失败：{e}")))?;
        zip.finish()
            .map_err(|e| ZqlError::internal(format!("封装 xlsx 失败：{e}")))?;
    }
    Ok(buf.into_inner())
}

fn write_cell(out: &mut String, cell_ref: &str, value: &CellValue) {
    match value {
        CellValue::Null => {}
        CellValue::Bool(b) => {
            out.push_str(&format!(
                "<c r=\"{cell_ref}\" t=\"b\"><v>{}</v></c>",
                if *b { 1 } else { 0 }
            ));
        }
        CellValue::Int(n) => {
            if n.abs() > MAX_SAFE_EXCEL_INT {
                // Preserve >15-digit integers (Snowflake IDs) as inline strings!
                write_inline_string(out, cell_ref, &n.to_string());
            } else {
                out.push_str(&format!("<c r=\"{cell_ref}\" t=\"n\"><v>{n}</v></c>"));
            }
        }
        CellValue::Float(f) if f.is_finite() => {
            out.push_str(&format!("<c r=\"{cell_ref}\" t=\"n\"><v>{f}</v></c>"));
        }
        CellValue::Float(f) => {
            write_inline_string(out, cell_ref, &f.to_string());
        }
        CellValue::String(s) => {
            write_inline_string(out, cell_ref, s);
        }
    }
}

fn write_inline_string(out: &mut String, cell_ref: &str, text: &str) {
    let truncated: String = if text.chars().count() > XLSX_MAX_CELL_CHARS {
        text.chars().take(XLSX_MAX_CELL_CHARS).collect()
    } else {
        text.to_string()
    };
    out.push_str(&format!(
        "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
        escape_xml_1_0(&truncated)
    ));
}

pub fn sanitize_sheet_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "Sheet1".into();
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| match c {
            '\\' | '/' | '*' | '?' | '[' | ']' | ':' => '_',
            _ => c,
        })
        .take(31)
        .collect();
    if cleaned.is_empty() { "Sheet1".into() } else { cleaned }
}

/// 1 -> "A", 26 -> "Z", 27 -> "AA".
pub fn cell_reference(col_one_based: usize, row_one_based: usize) -> String {
    let mut letters = Vec::new();
    let mut rem = col_one_based;
    while rem > 0 {
        let digit = (rem - 1) % 26;
        letters.push((b'A' + digit as u8) as char);
        rem = (rem - 1) / 26;
    }
    letters.reverse();
    let col_str: String = letters.into_iter().collect();
    format!("{col_str}{row_one_based}")
}

/// Parse column letters from cell ref (e.g. `"AA12"` -> 0-based col index `26`).
fn parse_col_index(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut seen = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            seen = true;
            col = col.saturating_mul(26).saturating_add((b.to_ascii_uppercase() - b'A') as usize + 1);
        } else {
            break;
        }
    }
    if seen && col > 0 { Some(col - 1) } else { None }
}

/// XML 1.0 escape that strips forbidden control chars while preserving supplementary Unicode codepoints.
pub fn escape_xml_1_0(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);
    for ch in value.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if is_allowed_xml_char(c as u32) => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_allowed_xml_char(cp: u32) -> bool {
    cp == 0x09
        || cp == 0x0A
        || cp == 0x0D
        || (0x20..=0xD7FF).contains(&cp)
        || (0xE000..=0xFFFD).contains(&cp)
        || (0x10000..=0x10FFFF).contains(&cp)
}

#[derive(Clone, Debug, PartialEq)]
pub struct XlsxTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// XXE-safe OOXML `.xlsx` reader supporting `sharedStrings.xml`, `inlineStr`, booleans,
/// and `styles.xml` date `numFmtId` serial-date decoding.
/// Note: `quick-xml` does NOT resolve DTDs or external entities by design (safe against XXE).
pub fn read_xlsx(bytes: &[u8]) -> ZqlResult<XlsxTable> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| ZqlError::bad_request(format!("无法打开 Excel 文件：{e}")))?;

    for name in ["xl/sharedStrings.xml", "xl/styles.xml", "xl/worksheets/sheet1.xml"] {
        if archive.by_name(name).is_ok_and(|f| f.size() > 64 * 1024 * 1024) {
            return Err(ZqlError::bad_request("Excel 解压后的单个 XML 文件超过 64 MiB。"));
        }
    }
    let shared_strings = read_zip_text(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_shared_strings(&xml))
        .transpose()?
        .unwrap_or_default();

    let date_styles = read_zip_text(&mut archive, "xl/styles.xml")
        .map(|xml| parse_date_style_indices(&xml))
        .transpose()?
        .unwrap_or_default();

    let sheet_xml = read_zip_text(&mut archive, "xl/worksheets/sheet1.xml")
        .ok_or_else(|| ZqlError::bad_request("Excel 文件缺少工作表 xl/worksheets/sheet1.xml。"))?;

    let raw_rows = parse_sheet_rows(&sheet_xml, &shared_strings, &date_styles)?;
    if raw_rows.is_empty() {
        return Ok(XlsxTable {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    }

    let width = raw_rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if width.saturating_mul(raw_rows.len()) > 4_000_000 {
        return Err(ZqlError::bad_request("Excel 数据区域超过 400 万个单元格。"));
    }
    let headers: Vec<String> = (0..width)
        .map(|i| {
            raw_rows[0]
                .get(i)
                .and_then(|v| v.clone())
                .unwrap_or_else(|| format!("col_{}", i + 1))
        })
        .collect();

    let rows: Vec<Vec<Option<String>>> = raw_rows
        .into_iter()
        .skip(1)
        .map(|mut r| {
            r.resize(width, None);
            r
        })
        .collect();

    Ok(XlsxTable { headers, rows })
}

fn read_zip_text(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let file = archive.by_name(name).ok()?;
    let mut file = file.take(64 * 1024 * 1024 + 1);
    let mut s = String::new();
    file.read_to_string(&mut s).ok()?;
    (s.len() <= 64 * 1024 * 1024).then_some(s)
}

fn parse_shared_strings(xml: &str) -> ZqlResult<Vec<String>> {
    let mut reader = Reader::from_str(xml);
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    current.clear();
                }
                b"t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Text(e)) if in_si && in_t => {
                let text = e
                    .unescape()
                    .map_err(|err| ZqlError::bad_request(format!("解析 sharedStrings 失败：{err}")))?;
                current.push_str(&text);
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"si" => {
                    in_si = false;
                    strings.push(std::mem::take(&mut current));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(ZqlError::bad_request(format!("解析 sharedStrings XML 失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

/// Built-in Excel date/time number format IDs (14–22, 45–47) plus custom formats containing y/m/d/h/s.
fn is_builtin_date_num_fmt(id: u32) -> bool {
    matches!(id, 14..=22 | 45..=47)
}

fn is_custom_date_format_code(code: &str) -> bool {
    let mut in_quotes = false;
    let mut in_brackets = false;
    let mut cleaned = String::new();
    for ch in code.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes {
            if ch == '[' {
                in_brackets = true;
                continue;
            }
            if ch == ']' {
                in_brackets = false;
                continue;
            }
            if !in_brackets {
                cleaned.push(ch.to_ascii_lowercase());
            }
        }
    }
    cleaned.contains("yy") || cleaned.contains("mm") || cleaned.contains("dd") || cleaned.contains("hh")
}

fn parse_date_style_indices(xml: &str) -> ZqlResult<HashSet<usize>> {
    let mut reader = Reader::from_str(xml);
    let mut custom_date_fmts: HashMap<u32, bool> = HashMap::new();
    let mut date_xf_indices: HashSet<usize> = HashSet::new();
    let mut in_cell_xfs = false;
    let mut xf_index = 0usize;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                b"numFmt" => {
                    let mut id = None;
                    let mut code = None;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"numFmtId" => {
                                id = std::str::from_utf8(&attr.value).ok().and_then(|v| v.parse::<u32>().ok());
                            }
                            b"formatCode" => {
                                code = attr.unescape_value().ok().map(|v| v.into_owned());
                            }
                            _ => {}
                        }
                    }
                    if let (Some(id), Some(code)) = (id, code) {
                        custom_date_fmts.insert(id, is_custom_date_format_code(&code));
                    }
                }
                b"cellXfs" => {
                    in_cell_xfs = true;
                    xf_index = 0;
                }
                b"xf" if in_cell_xfs => {
                    let mut num_fmt_id = None;
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"numFmtId" {
                            num_fmt_id = std::str::from_utf8(&attr.value)
                                .ok()
                                .and_then(|v| v.parse::<u32>().ok());
                        }
                    }
                    if let Some(fid) = num_fmt_id
                        && (is_builtin_date_num_fmt(fid)
                            || custom_date_fmts.get(&fid).copied().unwrap_or(false))
                        {
                            date_xf_indices.insert(xf_index);
                        }
                    xf_index += 1;
                }
                _ => {}
            },
            Ok(Event::End(e)) if e.local_name().as_ref() == b"cellXfs" => {
                in_cell_xfs = false;
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(ZqlError::bad_request(format!("解析 styles.xml 失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(date_xf_indices)
}

/// Convert Excel 1900-epoch serial date number (accounting for Excel's 1900 leap-year bug) into ISO text.
pub fn excel_serial_to_iso(serial: f64) -> Option<String> {
    if !serial.is_finite() || serial < 0.0 {
        return None;
    }
    // Excel epoch: day 0 = 1899-12-30 (accounts for the 1900-02-29 Lotus 1-2-3 bug for dates >= 60)
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let days = serial.floor() as i64;
    let frac = serial - (days as f64);
    let date = epoch.checked_add_signed(Duration::days(days))?;
    if frac.abs() < 1e-9 {
        Some(date.format("%Y-%m-%d").to_string())
    } else {
        let total_secs = (frac * 86_400.0).round() as i64;
        let dt = NaiveDateTime::new(date, chrono::NaiveTime::from_hms_opt(0, 0, 0)?)
            + Duration::seconds(total_secs);
        Some(dt.format("%Y-%m-%d %H:%M:%S").to_string())
    }
}

fn parse_sheet_rows(
    xml: &str,
    shared_strings: &[String],
    date_styles: &HashSet<usize>,
) -> ZqlResult<Vec<Vec<Option<String>>>> {
    let mut reader = Reader::from_str(xml);
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut cells = 0usize;
    let mut text_bytes = 0usize;
    let mut cur_row: Vec<Option<String>> = Vec::new();
    let mut in_row = false;
    let mut cur_col_idx: usize = 0;
    let mut cur_cell_type = String::new();
    let mut cur_cell_style: Option<usize> = None;
    let mut in_v = false;
    let mut in_is_t = false;
    let mut cur_val = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"row" => {
                    in_row = true;
                    cur_row.clear();
                    cur_col_idx = 0;
                }
                b"c" if in_row => {
                    cur_cell_type.clear();
                    cur_cell_style = None;
                    cur_val.clear();
                    let mut explicit_col = None;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"r" => {
                                if let Ok(r) = std::str::from_utf8(&attr.value) {
                                    explicit_col = parse_col_index(r);
                                }
                            }
                            b"t" => {
                                if let Ok(t) = std::str::from_utf8(&attr.value) {
                                    cur_cell_type = t.to_string();
                                }
                            }
                            b"s" => {
                                cur_cell_style = std::str::from_utf8(&attr.value)
                                    .ok()
                                    .and_then(|v| v.parse::<usize>().ok());
                            }
                            _ => {}
                        }
                    }
                    if let Some(idx) = explicit_col {
                        cur_col_idx = idx;
                    }
                }
                b"v" if in_row => in_v = true,
                b"t" if in_row && cur_cell_type == "inlineStr" => in_is_t = true,
                _ => {}
            },
            Ok(Event::Text(e)) if in_row && (in_v || in_is_t) => {
                let text = e
                    .unescape()
                    .map_err(|err| ZqlError::bad_request(format!("解析工作表单元格失败：{err}")))?;
                cur_val.push_str(&text);
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"v" => in_v = false,
                b"t" => in_is_t = false,
                b"c" if in_row => {
                    let resolved = match cur_cell_type.as_str() {
                        "s" => cur_val
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|idx| shared_strings.get(idx).cloned()),
                        "b" => Some(if cur_val.trim() == "1" { "true".into() } else { "false".into() }),
                        "inlineStr" | "str" => Some(cur_val.clone()),
                        _ => {
                            if cur_val.is_empty() {
                                None
                            } else if cur_cell_style.is_some_and(|s| date_styles.contains(&s)) {
                                cur_val
                                    .trim()
                                    .parse::<f64>()
                                    .ok()
                                    .and_then(excel_serial_to_iso)
                                    .or_else(|| Some(cur_val.clone()))
                            } else {
                                Some(cur_val.clone())
                            }
                        }
                    };
                    cells = cells.saturating_add(cur_col_idx.saturating_add(1).saturating_sub(cur_row.len()));
                    text_bytes = text_bytes.saturating_add(resolved.as_ref().map_or(0,String::len));
                    if cur_col_idx >= 16_384 || cells > 4_000_000 || text_bytes > 64 * 1024 * 1024 {
                        return Err(ZqlError::bad_request("Excel 列号或单元格内容超过导入限制。"));
                    }
                    if cur_row.len() <= cur_col_idx {
                        cur_row.resize(cur_col_idx + 1, None);
                    }
                    cur_row[cur_col_idx] = resolved;
                    cur_col_idx += 1;
                }
                b"row" if in_row => {
                    in_row = false;
                    if rows.len() >= XLSX_MAX_ROWS {
                        return Err(ZqlError::bad_request("Excel 超过单表行数上限。"));
                    }
                    rows.push(std::mem::take(&mut cur_row));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(ZqlError::bad_request(format!("解析工作表 XML 失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str) -> ResultColumn {
        ResultColumn {
            key: name.into(),
            label: name.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
        }
    }

    #[test]
    fn oversized_column_reference_is_rejected_before_allocation() {
        let xml = r#"<worksheet><row><c r="ZZZZZZZZZZZZZZZZ1"><v>1</v></c></row></worksheet>"#;
        assert!(parse_sheet_rows(xml, &[], &HashSet::new()).is_err());
    }

    #[test]
    fn write_and_read_preserves_snowflake_ids_unicode_and_strips_control_chars() {
        let cols = vec![col("snowflake_id"), col("title"), col("flag"), col("empty")];
        let snowflake: i64 = 1_823_456_789_012_345_678; // 19 digits > 15
        let rows = vec![vec![
            CellValue::Int(snowflake),
            CellValue::String("订单😀\u{0000}𠀀".into()),
            CellValue::Bool(true),
            CellValue::Null,
        ]];
        let bytes = write_xlsx("Demo/Sheet*1", &cols, &rows).unwrap();

        // Confirm snowflake integer was written as inlineStr (not numeric `t="n"`)
        let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        let sheet_xml = read_zip_text(&mut archive, "xl/worksheets/sheet1.xml").unwrap();
        assert!(sheet_xml.contains(&format!("<c r=\"A2\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{snowflake}</t></is></c>")));

        let table = read_xlsx(&bytes).unwrap();
        assert_eq!(table.headers, vec!["snowflake_id", "title", "flag", "empty"]);
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0][0].as_deref(), Some("1823456789012345678"));
        assert_eq!(table.rows[0][1].as_deref(), Some("订单😀𠀀"));
        assert_eq!(table.rows[0][2].as_deref(), Some("true"));
        assert_eq!(table.rows[0][3], None);
    }

    #[test]
    fn excel_serial_date_decoding() {
        // 45292 = 2024-01-01
        assert_eq!(excel_serial_to_iso(45292.0).as_deref(), Some("2024-01-01"));
        assert_eq!(
            excel_serial_to_iso(45292.5).as_deref(),
            Some("2024-01-01 12:00:00")
        );
    }

    #[test]
    fn cell_reference_letters() {
        assert_eq!(cell_reference(1, 1), "A1");
        assert_eq!(cell_reference(26, 2), "Z2");
        assert_eq!(cell_reference(27, 3), "AA3");
    }

    #[test]
    fn reads_shared_strings_and_styles_date_numfmt() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file("xl/sharedStrings.xml", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><sst><si><t>created_at</t></si><si><t>title</t></si><si><t>hello</t></si></sst>"#).unwrap();
            zip.start_file("xl/styles.xml", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><styleSheet><numFmts><numFmt numFmtId="164" formatCode="yyyy-mm-dd hh:mm:ss"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/></cellXfs></styleSheet>"#).unwrap();
            zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" s="2"><v>45292.5</v></c><c r="B2" t="s"><v>2</v></c></row></sheetData></worksheet>"#).unwrap();
            zip.finish().unwrap();
        }
        let parsed = read_xlsx(&buf.into_inner()).unwrap();
        assert_eq!(parsed.headers, vec!["created_at", "title"]);
        assert_eq!(parsed.rows[0][0].as_deref(), Some("2024-01-01 12:00:00"));
        assert_eq!(parsed.rows[0][1].as_deref(), Some("hello"));
    }
}
