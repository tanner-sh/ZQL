use crate::error::{ZqlError, ZqlResult};
use crate::i18n::{CoreMsg, messages};
use crate::models::{CellRowSource, CellValue, ResultColumn};
use chrono::{Duration, NaiveDate, NaiveDateTime};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, Write};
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
pub fn write_xlsx<R: CellRowSource + ?Sized>(
    sheet_name: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> ZqlResult<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    write_xlsx_to_writer(&mut buf, sheet_name, columns, rows)?;
    Ok(buf.into_inner())
}

/// Streaming OOXML `.xlsx` writer that encodes rows directly into an 8 KiB DEFLATE chunk
/// buffer without per-cell temporary `String` allocations or full-result RAM materialization.
pub struct XlsxStreamWriter<W: Write + Seek> {
    zip: ZipWriter<W>,
    col_letters: Vec<String>,
    chunk_buf: String,
    cell_ref_buf: String,
    row_count: usize,
}

impl<W: Write + Seek> XlsxStreamWriter<W> {
    pub fn new(writer: W, sheet_name: &str, columns: &[ResultColumn]) -> ZqlResult<Self> {
        let clean_name = sanitize_sheet_name(sheet_name);
        let mut zip = ZipWriter::new(writer);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        fn write_part<W: Write + Seek>(
            zip: &mut ZipWriter<W>,
            opts: SimpleFileOptions,
            name: &str,
            body: &str,
        ) -> ZqlResult<()> {
            zip.start_file(name, opts)
                .map_err(|e| ZqlError::internal(messages::format_xlsx_write_failed(e)))?;
            zip.write_all(body.as_bytes())
                .map_err(|e| ZqlError::internal(messages::format_xlsx_write_failed(e)))?;
            Ok(())
        }

        write_part(&mut zip, opts, "[Content_Types].xml", CONTENT_TYPES)?;
        write_part(&mut zip, opts, "_rels/.rels", ROOT_RELS)?;
        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            escape_xml_1_0(&clean_name)
        );
        write_part(&mut zip, opts, "xl/workbook.xml", &workbook)?;
        write_part(&mut zip, opts, "xl/_rels/workbook.xml.rels", WORKBOOK_RELS)?;

        zip.start_file("xl/worksheets/sheet1.xml", opts)
            .map_err(|e| ZqlError::internal(messages::format_xlsx_write_sheet_failed(e)))?;

        // Precompute column letter prefixes ("A", "B", ..., "AA") once instead of per-cell allocation
        let col_letters: Vec<String> = (1..=columns.len()).map(column_letters).collect();
        let mut chunk_buf = String::with_capacity(16 * 1024);
        let mut cell_ref_buf = String::with_capacity(24);
        chunk_buf.push_str(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );

        // Header row (r=1)
        chunk_buf.push_str("<row r=\"1\">");
        for (idx, col) in columns.iter().enumerate() {
            cell_ref_buf.clear();
            cell_ref_buf.push_str(&col_letters[idx]);
            cell_ref_buf.push('1');
            write_inline_string(&mut chunk_buf, &cell_ref_buf, &col.label);
        }
        chunk_buf.push_str("</row>");

        Ok(Self {
            zip,
            col_letters,
            chunk_buf,
            cell_ref_buf,
            row_count: 0,
        })
    }

    pub fn write_row(&mut self, row: &[CellValue]) -> ZqlResult<()> {
        if self.row_count + 2 > XLSX_MAX_ROWS {
            return Err(ZqlError::bad_request(
                CoreMsg::XlsxExportRowsExceeded.text(),
            ));
        }
        let row_num = self.row_count + 2;
        self.row_count += 1;

        use std::fmt::Write as _;
        let _ = write!(self.chunk_buf, "<row r=\"{row_num}\">");
        for (c_idx, col_prefix) in self.col_letters.iter().enumerate() {
            if let Some(val) = row.get(c_idx)
                && !val.is_null()
            {
                self.cell_ref_buf.clear();
                self.cell_ref_buf.push_str(col_prefix);
                let _ = write!(self.cell_ref_buf, "{row_num}");
                write_cell(&mut self.chunk_buf, &self.cell_ref_buf, val);
            }
        }
        self.chunk_buf.push_str("</row>");
        if self.chunk_buf.len() >= 8192 {
            self.zip
                .write_all(self.chunk_buf.as_bytes())
                .map_err(|e| ZqlError::internal(messages::format_xlsx_write_data_failed(e)))?;
            self.chunk_buf.clear();
        }
        Ok(())
    }

    pub fn write_batch<R: CellRowSource + ?Sized>(&mut self, rows: &R) -> ZqlResult<()> {
        for row_idx in 0..rows.row_len() {
            let row = rows.row_at(row_idx).unwrap_or(&[]);
            self.write_row(row)?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> ZqlResult<W> {
        self.chunk_buf.push_str("</sheetData></worksheet>");
        self.zip
            .write_all(self.chunk_buf.as_bytes())
            .map_err(|e| ZqlError::internal(messages::format_xlsx_write_data_failed(e)))?;
        self.zip
            .finish()
            .map_err(|e| ZqlError::internal(messages::format_xlsx_finish_failed(e)))
    }
}

/// Stream a single-worksheet OOXML `.xlsx` directly into any `Write + Seek` sink (such as a file
/// or in-memory cursor) row-by-row without buffering the entire uncompressed worksheet XML in RAM.
pub fn write_xlsx_to_writer<W: Write + Seek, R: CellRowSource + ?Sized>(
    writer: W,
    sheet_name: &str,
    columns: &[ResultColumn],
    rows: &R,
) -> ZqlResult<()> {
    if rows.row_len() + 1 > XLSX_MAX_ROWS {
        return Err(ZqlError::bad_request(
            CoreMsg::XlsxExportRowsExceeded.text(),
        ));
    }
    let mut stream = XlsxStreamWriter::new(writer, sheet_name, columns)?;
    stream.write_batch(rows)?;
    let _ = stream.finish()?;
    Ok(())
}

fn write_cell(out: &mut String, cell_ref: &str, value: &CellValue) {
    use std::fmt::Write as _;
    match value {
        CellValue::Null => {}
        CellValue::Bool(b) => {
            let _ = write!(
                out,
                "<c r=\"{cell_ref}\" t=\"b\"><v>{}</v></c>",
                u8::from(*b)
            );
        }
        CellValue::Int(n) => {
            if n.unsigned_abs() > MAX_SAFE_EXCEL_INT as u64 {
                // Preserve >15-digit integers (including i64::MIN / Snowflake IDs) as inline strings without intermediate allocations!
                let _ = write!(
                    out,
                    "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{n}</t></is></c>"
                );
            } else {
                let _ = write!(out, "<c r=\"{cell_ref}\" t=\"n\"><v>{n}</v></c>");
            }
        }
        CellValue::Float(f) if f.is_finite() => {
            let _ = write!(out, "<c r=\"{cell_ref}\" t=\"n\"><v>{f}</v></c>");
        }
        CellValue::Float(f) => {
            let _ = write!(
                out,
                "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{f}</t></is></c>"
            );
        }
        CellValue::String(s) => {
            write_inline_string(out, cell_ref, s);
        }
    }
}

fn write_inline_string(out: &mut String, cell_ref: &str, text: &str) {
    // Fast path: UTF-8 byte length >= char count, so strings <= XLSX_MAX_CELL_CHARS bytes never truncate.
    let slice = if text.len() <= XLSX_MAX_CELL_CHARS {
        text
    } else {
        match text.char_indices().nth(XLSX_MAX_CELL_CHARS) {
            Some((byte_idx, _)) => &text[..byte_idx],
            None => text,
        }
    };
    out.push_str("<c r=\"");
    out.push_str(cell_ref);
    out.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
    escape_xml_1_0_into(out, slice);
    out.push_str("</t></is></c>");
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
    if cleaned.is_empty() {
        "Sheet1".into()
    } else {
        cleaned
    }
}

fn column_letters(col_one_based: usize) -> String {
    let mut letters = Vec::new();
    let mut rem = col_one_based;
    while rem > 0 {
        let digit = (rem - 1) % 26;
        letters.push((b'A' + digit as u8) as char);
        rem = (rem - 1) / 26;
    }
    letters.reverse();
    letters.into_iter().collect()
}

/// 1 -> "A1", 26 -> "Z1", 27 -> "AA1".
pub fn cell_reference(col_one_based: usize, row_one_based: usize) -> String {
    let col_str = column_letters(col_one_based);
    format!("{col_str}{row_one_based}")
}

/// Parse column letters from cell ref (e.g. `"AA12"` -> 0-based col index `26`).
fn parse_col_index(cell_ref: &str) -> Option<usize> {
    let mut col: usize = 0;
    let mut seen = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            seen = true;
            col = col
                .saturating_mul(26)
                .saturating_add((b.to_ascii_uppercase() - b'A') as usize + 1);
        } else {
            break;
        }
    }
    if seen && col > 0 { Some(col - 1) } else { None }
}

/// Append XML 1.0 escaped `value` directly into `out` without allocating an intermediate `String`,
/// stripping forbidden control characters while preserving supplementary Unicode codepoints.
pub fn escape_xml_1_0_into(out: &mut String, value: &str) {
    // Fast contiguous-slice scan: copy clean runs in bulk via `push_str` instead of char-by-char.
    let mut last = 0usize;
    for (idx, ch) in value.char_indices() {
        let replacement = match ch {
            '<' => Some("&lt;"),
            '>' => Some("&gt;"),
            '&' => Some("&amp;"),
            '"' => Some("&quot;"),
            '\'' => Some("&apos;"),
            c if is_allowed_xml_char(c as u32) => None,
            _ => Some(""),
        };
        if let Some(rep) = replacement {
            if idx > last {
                out.push_str(&value[last..idx]);
            }
            out.push_str(rep);
            last = idx + ch.len_utf8();
        }
    }
    if last < value.len() {
        out.push_str(&value[last..]);
    }
}

/// XML 1.0 escape that strips forbidden control chars while preserving supplementary Unicode codepoints.
pub fn escape_xml_1_0(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 16);
    escape_xml_1_0_into(&mut out, value);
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

/// XXE-safe OOXML `.xlsx` reader supporting `workbook.xml` + `workbook.xml.rels` first-sheet resolution,
/// `sharedStrings.xml`, `inlineStr`, booleans, `styles.xml` date `numFmtId` serial-date decoding,
/// integer-like float normalization, and trailing empty-row trimming.
/// Note: `quick-xml` does NOT resolve DTDs or external entities by design (safe against XXE).
pub fn read_xlsx(bytes: &[u8]) -> ZqlResult<XlsxTable> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| ZqlError::bad_request(messages::format_xlsx_open_failed(e)))?;

    for name in [
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/sharedStrings.xml",
        "xl/styles.xml",
    ] {
        check_zip_entry_size(&mut archive, name)?;
    }

    let workbook_meta = read_zip_text(&mut archive, "xl/workbook.xml")
        .map(|xml| parse_workbook_meta(&xml))
        .transpose()?;
    let use_1904_date_system = workbook_meta
        .as_ref()
        .is_some_and(|m| m.use_1904_date_system);

    let sheet_path = resolve_first_sheet_path(
        &mut archive,
        workbook_meta
            .as_ref()
            .and_then(|m| m.first_sheet_rel_id.as_deref()),
    )?;
    check_zip_entry_size(&mut archive, &sheet_path)?;

    let shared_strings = read_zip_text(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_shared_strings(&xml))
        .transpose()?
        .unwrap_or_default();

    let date_styles = read_zip_text(&mut archive, "xl/styles.xml")
        .map(|xml| parse_date_style_indices(&xml))
        .transpose()?
        .unwrap_or_default();

    let sheet_xml = read_zip_text(&mut archive, &sheet_path)
        .ok_or_else(|| ZqlError::bad_request(messages::format_xlsx_missing_sheet(&sheet_path)))?;

    let mut raw_rows = parse_sheet_rows(
        &sheet_xml,
        &shared_strings,
        &date_styles,
        use_1904_date_system,
    )?;
    // 跳过末尾全空行
    while raw_rows.last().is_some_and(|r| is_empty_row(r)) {
        raw_rows.pop();
    }
    if raw_rows.is_empty() {
        return Ok(XlsxTable {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    }

    let width = raw_rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if width.saturating_mul(raw_rows.len()) > 4_000_000 {
        return Err(ZqlError::bad_request(CoreMsg::XlsxDataRangeTooLarge.text()));
    }
    let headers: Vec<String> = (0..width)
        .map(|i| {
            raw_rows[0]
                .get(i)
                .and_then(|v| v.clone())
                .unwrap_or_else(|| format!("col_{}", i + 1))
        })
        .collect();

    let mut rows: Vec<Vec<Option<String>>> = raw_rows
        .into_iter()
        .skip(1)
        .map(|mut r| {
            r.resize(width, None);
            r
        })
        .collect();
    while rows.last().is_some_and(|r| is_empty_row(r)) {
        rows.pop();
    }

    Ok(XlsxTable { headers, rows })
}

fn is_empty_row(row: &[Option<String>]) -> bool {
    row.iter()
        .all(|cell| cell.as_deref().is_none_or(str::is_empty))
}

fn check_zip_entry_size(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> ZqlResult<()> {
    if archive
        .by_name(name)
        .is_ok_and(|f| f.size() > 64 * 1024 * 1024)
    {
        return Err(ZqlError::bad_request(CoreMsg::XlsxXmlEntryTooLarge.text()));
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct WorkbookMeta {
    first_sheet_rel_id: Option<String>,
    use_1904_date_system: bool,
}

/// 解析 `xl/workbook.xml` 与 `xl/_rels/workbook.xml.rels` 定位首个工作表路径；
/// 缺失 workbook/rels 时回退到 `xl/worksheets/sheet1.xml` 或首个 `xl/worksheets/*.xml`。
fn resolve_first_sheet_path(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    first_sheet_rel_id: Option<&str>,
) -> ZqlResult<String> {
    if let (Some(rel_id), Some(rels_xml)) = (
        first_sheet_rel_id,
        read_zip_text(archive, "xl/_rels/workbook.xml.rels"),
    ) {
        let rels = parse_workbook_rels(&rels_xml)?;
        if let Some(target) = rels.get(rel_id) {
            let normalized = normalize_ooxml_target("xl", target)?;
            if archive.by_name(&normalized).is_ok() {
                return Ok(normalized);
            }
        }
    }

    if archive.by_name("xl/worksheets/sheet1.xml").is_ok() {
        return Ok("xl/worksheets/sheet1.xml".into());
    }

    let mut fallback: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
        .filter(|n| n.starts_with("xl/worksheets/") && n.ends_with(".xml"))
        .collect();
    fallback.sort();
    fallback
        .into_iter()
        .next()
        .ok_or_else(|| ZqlError::bad_request(CoreMsg::XlsxNoUsableWorksheet.text()))
}

fn parse_workbook_meta(xml: &str) -> ZqlResult<WorkbookMeta> {
    let mut reader = Reader::from_str(xml);
    let mut meta = WorkbookMeta::default();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                b"workbookPr" => {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == b"date1904"
                            && let Ok(val) = attr.unescape_value()
                        {
                            let trimmed = val.trim();
                            meta.use_1904_date_system =
                                trimmed == "1" || trimmed.eq_ignore_ascii_case("true");
                        }
                    }
                }
                b"sheet" if meta.first_sheet_rel_id.is_none() => {
                    let mut rel_id = None;
                    for attr in e.attributes().flatten() {
                        let key = attr.key.as_ref();
                        if key == b"r:id" || key.ends_with(b":id") || key == b"id" {
                            rel_id = attr.unescape_value().ok().map(|v| v.into_owned());
                            if key == b"r:id" {
                                break;
                            }
                        }
                    }
                    if rel_id.is_some() {
                        meta.first_sheet_rel_id = rel_id;
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(ZqlError::bad_request(
                    messages::format_xlsx_parse_workbook_failed(e),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(meta)
}

fn parse_workbook_rels(xml: &str) -> ZqlResult<HashMap<String, String>> {
    let mut reader = Reader::from_str(xml);
    let mut rels = HashMap::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e))
                if e.local_name().as_ref() == b"Relationship" =>
            {
                let mut id = None;
                let mut target = None;
                for attr in e.attributes().flatten() {
                    match attr.key.as_ref() {
                        b"Id" => id = attr.unescape_value().ok().map(|v| v.into_owned()),
                        b"Target" => target = attr.unescape_value().ok().map(|v| v.into_owned()),
                        _ => {}
                    }
                }
                if let (Some(id), Some(target)) = (id, target) {
                    rels.insert(id, target);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(ZqlError::bad_request(
                    messages::format_xlsx_parse_rels_failed(e),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(rels)
}

fn normalize_ooxml_target(base_dir: &str, target: &str) -> ZqlResult<String> {
    let cleaned = target.trim().replace('\\', "/");
    if cleaned.is_empty() {
        return Err(ZqlError::bad_request(CoreMsg::XlsxRelPathEmpty.text()));
    }
    let raw_path = if let Some(abs) = cleaned.strip_prefix('/') {
        abs.to_string()
    } else if base_dir.is_empty() {
        cleaned
    } else {
        format!("{base_dir}/{cleaned}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(ZqlError::bad_request(CoreMsg::XlsxPathTraversal.text()));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(ZqlError::bad_request(CoreMsg::XlsxRelPathInvalid.text()));
    }
    Ok(parts.join("/"))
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
    let mut in_rph = false;
    let mut current = String::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    in_rph = false;
                    current.clear();
                }
                b"rPh" if in_si => in_rph = true,
                b"t" if in_si && !in_rph => in_t = true,
                _ => {}
            },
            Ok(Event::Text(e)) if in_si && in_t && !in_rph => {
                let text = e.unescape().map_err(|err| {
                    ZqlError::bad_request(messages::format_xlsx_parse_shared_strings_failed(err))
                })?;
                current.push_str(&text);
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"rPh" => in_rph = false,
                b"si" => {
                    in_si = false;
                    in_rph = false;
                    strings.push(std::mem::take(&mut current));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(ZqlError::bad_request(
                    messages::format_xlsx_parse_shared_strings_xml_failed(e),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExcelDateStyle {
    DateOrDateTime,
    TimeOnly,
}

/// Built-in Excel date/time number format IDs:
/// - 14–17, 22: date / date+time
/// - 18–21, 45–47: pure time / elapsed time
fn builtin_date_style_kind(id: u32) -> Option<ExcelDateStyle> {
    match id {
        14..=17 | 22 => Some(ExcelDateStyle::DateOrDateTime),
        18..=21 | 45..=47 => Some(ExcelDateStyle::TimeOnly),
        _ => None,
    }
}

fn classify_custom_date_format_code(code: &str) -> Option<ExcelDateStyle> {
    let mut chars = code.chars().peekable();
    let mut in_quotes = false;
    let mut cleaned = String::new();
    let mut has_elapsed_time = false;

    while let Some(ch) = chars.next() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        // 分号分隔正/负/零/文本段，仅检查主格式段
        if ch == ';' {
            break;
        }
        // 反斜杠、下划线、星号修饰紧随其后的单个字面字符
        if matches!(ch, '\\' | '_' | '*') {
            let _ = chars.next();
            continue;
        }
        if ch == '[' {
            let mut bracket = String::new();
            for bch in chars.by_ref() {
                if bch == ']' {
                    break;
                }
                bracket.push(bch.to_ascii_lowercase());
            }
            // Excel 经过时间格式如 [h]:mm:ss / [m]:ss / [s]
            if !bracket.is_empty()
                && (bracket.chars().all(|c| c == 'h')
                    || bracket.chars().all(|c| c == 'm')
                    || bracket.chars().all(|c| c == 's'))
            {
                has_elapsed_time = true;
            }
            continue;
        }
        cleaned.push(ch.to_ascii_lowercase());
    }

    let cleaned = cleaned
        .replace("general", "")
        .replace("am/pm", "")
        .replace("a/p", "");
    let has_date = cleaned.contains('y') || cleaned.contains('d');
    let has_time = has_elapsed_time || cleaned.contains('h') || cleaned.contains('s');
    if has_date {
        Some(ExcelDateStyle::DateOrDateTime)
    } else if has_time {
        Some(ExcelDateStyle::TimeOnly)
    } else if cleaned.contains('m') {
        Some(ExcelDateStyle::DateOrDateTime)
    } else {
        None
    }
}

#[cfg(test)]
fn is_custom_date_format_code(code: &str) -> bool {
    classify_custom_date_format_code(code).is_some()
}

fn parse_date_style_indices(xml: &str) -> ZqlResult<HashMap<usize, ExcelDateStyle>> {
    let mut reader = Reader::from_str(xml);
    let mut custom_date_fmts: HashMap<u32, Option<ExcelDateStyle>> = HashMap::new();
    let mut date_xf_indices: HashMap<usize, ExcelDateStyle> = HashMap::new();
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
                                id = std::str::from_utf8(&attr.value)
                                    .ok()
                                    .and_then(|v| v.parse::<u32>().ok());
                            }
                            b"formatCode" => {
                                code = attr.unescape_value().ok().map(|v| v.into_owned());
                            }
                            _ => {}
                        }
                    }
                    if let (Some(id), Some(code)) = (id, code) {
                        custom_date_fmts.insert(id, classify_custom_date_format_code(&code));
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
                    if let Some(fid) = num_fmt_id {
                        let style = custom_date_fmts
                            .get(&fid)
                            .copied()
                            .flatten()
                            .or_else(|| builtin_date_style_kind(fid));
                        if let Some(kind) = style {
                            date_xf_indices.insert(xf_index, kind);
                        }
                    }
                    xf_index += 1;
                }
                _ => {}
            },
            Ok(Event::End(e)) if e.local_name().as_ref() == b"cellXfs" => {
                in_cell_xfs = false;
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(ZqlError::bad_request(
                    messages::format_xlsx_parse_styles_failed(e),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(date_xf_indices)
}

/// Excel 1900 date system upper bound (9999-12-31 is serial 2_958_465; cap conservatively
/// well within `chrono::Duration::try_days` and `NaiveDate` range to prevent overflow panics).
const MAX_EXCEL_SERIAL_DAYS: f64 = 2_958_466.0;
/// Excel 1904 date system upper bound (9999-12-31 is serial 2_957_003).
const MAX_EXCEL_1904_SERIAL_DAYS: f64 = 2_957_004.0;

/// Convert Excel 1900-epoch serial date number (accounting for Excel's 1900 leap-year bug
/// across days 1..=59 and midnight rollover when rounded seconds >= 86400) into ISO text.
pub fn excel_serial_to_iso(serial: f64) -> Option<String> {
    excel_serial_to_iso_with_date_system(serial, false)
}

/// Convert Excel serial date number under either the 1900 (`use_1904 = false`) or 1904
/// (`use_1904 = true`, `workbookPr date1904="1"`) date system into ISO text.
pub fn excel_serial_to_iso_with_date_system(serial: f64, use_1904: bool) -> Option<String> {
    let max_days = if use_1904 {
        MAX_EXCEL_1904_SERIAL_DAYS
    } else {
        MAX_EXCEL_SERIAL_DAYS
    };
    if !serial.is_finite() || serial < 0.0 || serial > max_days {
        return None;
    }
    let days = serial.floor() as i64;
    let frac = (serial - (days as f64)).clamp(0.0, 1.0);
    if !use_1904 && days == 0 && frac >= 1e-9 {
        return excel_serial_to_time_iso(serial);
    }
    let day_delta = Duration::try_days(days)?;
    let base_date = if use_1904 {
        // Excel 1904 日期系统：序号 0 = 1904-01-01，无 1900 虚构闰日偏移（1904 本身是真实闰年）
        NaiveDate::from_ymd_opt(1904, 1, 1)?.checked_add_signed(day_delta)?
    } else if (1..60).contains(&days) {
        // Excel 1900 日期系统：
        // - 1..=59 为 1900-01-01 .. 1900-02-28（基准 1899-12-31 + days）
        // - 60 为 Excel 虚构的 1900-02-29，映射到 1900-02-28；>=61 基准 1899-12-30 + days（61 = 1900-03-01）
        NaiveDate::from_ymd_opt(1899, 12, 31)?.checked_add_signed(day_delta)?
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_signed(day_delta)?
    };

    if frac.abs() < 1e-9 {
        return Some(base_date.format("%Y-%m-%d").to_string());
    }

    let total_secs = (frac * 86_400.0).round() as i64;
    let extra_days = total_secs / 86_400;
    let rem_secs = total_secs % 86_400;
    let extra_delta = Duration::try_days(extra_days)?;
    let final_date = base_date.checked_add_signed(extra_delta)?;
    if extra_days == 0 && rem_secs == 0 {
        return Some(final_date.format("%Y-%m-%d").to_string());
    }
    let time = chrono::NaiveTime::from_num_seconds_from_midnight_opt(rem_secs as u32, 0)?;
    let dt = NaiveDateTime::new(final_date, time);
    Some(dt.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// Convert a pure-time Excel fractional serial (`0.0 <= serial < 1.0`) into `HH:MM:SS`.
fn excel_serial_to_time_iso(serial: f64) -> Option<String> {
    if !serial.is_finite() || serial < 0.0 || serial >= 1.0 {
        return None;
    }
    let total_secs = (serial * 86_400.0).round() as i64;
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    Some(format!("{hours:02}:{mins:02}:{secs:02}"))
}

fn decode_excel_date_cell(serial: f64, style: ExcelDateStyle, use_1904: bool) -> Option<String> {
    match style {
        ExcelDateStyle::TimeOnly if (0.0..1.0).contains(&serial) => {
            excel_serial_to_time_iso(serial)
        }
        _ => excel_serial_to_iso_with_date_system(serial, use_1904),
    }
}

/// 归一化 Excel 数值单元格中的纯整数浮点表示（如 `1.0` -> `1`、`42.00` -> `42`、`-0.0` -> `0`）。
/// 不修改含非零小数部分的数字或超出 15 位安全整数精度的科学计数法。
fn normalize_numeric_cell(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((int_part, frac_part)) = trimmed.split_once('.')
        && !frac_part.is_empty()
        && !frac_part.contains(['e', 'E'])
        && frac_part.bytes().all(|b| b == b'0')
    {
        let digits = int_part
            .strip_prefix('-')
            .or_else(|| int_part.strip_prefix('+'))
            .unwrap_or(int_part);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let normalized = int_part.strip_prefix('+').unwrap_or(int_part);
            if digits.bytes().all(|b| b == b'0') {
                return "0".into();
            }
            return normalized.to_string();
        }
    }
    if trimmed.contains(['e', 'E'])
        && let Ok(v) = trimmed.parse::<f64>()
        && v.is_finite()
        && v.fract() == 0.0
        && v.abs() <= MAX_SAFE_EXCEL_INT as f64
    {
        let n = v as i64;
        return n.to_string();
    }
    trimmed.to_string()
}

fn parse_sheet_rows(
    xml: &str,
    shared_strings: &[String],
    date_styles: &HashMap<usize, ExcelDateStyle>,
    use_1904: bool,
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
                let text = e.unescape().map_err(|err| {
                    ZqlError::bad_request(messages::format_xlsx_parse_cell_failed(err))
                })?;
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
                        "b" => Some(if cur_val.trim() == "1" {
                            "true".into()
                        } else {
                            "false".into()
                        }),
                        "inlineStr" | "str" => Some(cur_val.clone()),
                        _ => {
                            if cur_val.is_empty() {
                                None
                            } else if let Some(&date_style) =
                                cur_cell_style.and_then(|s| date_styles.get(&s))
                            {
                                cur_val
                                    .trim()
                                    .parse::<f64>()
                                    .ok()
                                    .and_then(|serial| {
                                        decode_excel_date_cell(serial, date_style, use_1904)
                                    })
                                    .or_else(|| Some(cur_val.clone()))
                            } else {
                                Some(normalize_numeric_cell(&cur_val))
                            }
                        }
                    };
                    cells = cells.saturating_add(
                        cur_col_idx.saturating_add(1).saturating_sub(cur_row.len()),
                    );
                    text_bytes =
                        text_bytes.saturating_add(resolved.as_ref().map_or(0, String::len));
                    if cur_col_idx >= 16_384 || cells > 4_000_000 || text_bytes > 64 * 1024 * 1024 {
                        return Err(ZqlError::bad_request(
                            CoreMsg::XlsxImportLimitExceeded.text(),
                        ));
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
                        return Err(ZqlError::bad_request(CoreMsg::XlsxMaxRowsExceeded.text()));
                    }
                    rows.push(std::mem::take(&mut cur_row));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(ZqlError::bad_request(
                    messages::format_xlsx_parse_sheet_xml_failed(e),
                ));
            }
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
            remarks: None,
        }
    }

    #[test]
    fn oversized_column_reference_is_rejected_before_allocation() {
        let xml = r#"<worksheet><row><c r="ZZZZZZZZZZZZZZZZ1"><v>1</v></c></row></worksheet>"#;
        assert!(parse_sheet_rows(xml, &[], &HashMap::new(), false).is_err());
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
        assert!(sheet_xml.contains(&format!(
            "<c r=\"A2\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{snowflake}</t></is></c>"
        )));

        let table = read_xlsx(&bytes).unwrap();
        assert_eq!(
            table.headers,
            vec!["snowflake_id", "title", "flag", "empty"]
        );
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

    #[test]
    fn resolves_first_sheet_via_workbook_rels_and_normalizes_numbers_dates_and_trailing_empty_rows()
    {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file("xl/workbook.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Orders" sheetId="2" r:id="rId2"/></sheets></workbook>"#,
            )
            .unwrap();
            zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#,
            )
            .unwrap();
            zip.start_file("xl/styles.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?><styleSheet><numFmts><numFmt numFmtId="165" formatCode="yyyy-m-d"/><numFmt numFmtId="166" formatCode="[Red]#,##0.00 &quot;USD&quot;"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="165"/><xf numFmtId="166"/></cellXfs></styleSheet>"#,
            )
            .unwrap();
            zip.start_file("xl/worksheets/sheet2.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0"?><worksheet><sheetData>
                    <row r="1"><c r="A1" t="inlineStr"><is><t>id</t></is></c><c r="B1" t="inlineStr"><is><t>amount</t></is></c><c r="C1" t="inlineStr"><is><t>biz_date</t></is></c><c r="D1" t="inlineStr"><is><t>code_text</t></is></c></row>
                    <row r="2"><c r="A2"><v>1.0</v></c><c r="B2" s="2"><v>12.50</v></c><c r="C2" s="1"><v>45292</v></c><c r="D2" t="inlineStr"><is><t>1.0</t></is></c></row>
                    <row r="3"><c r="A3"><v>42.000</v></c><c r="B3"><v>-0.0</v></c><c r="C3" s="1"><v>59</v></c><c r="D3"><v>1E+3</v></c></row>
                    <row r="4"></row>
                    <row r="5"><c r="A5"><v></v></c></row>
                </sheetData></worksheet>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let parsed = read_xlsx(&buf.into_inner()).unwrap();
        assert_eq!(
            parsed.headers,
            vec!["id", "amount", "biz_date", "code_text"]
        );
        assert_eq!(parsed.rows.len(), 2, "trailing empty rows must be trimmed");
        assert_eq!(parsed.rows[0][0].as_deref(), Some("1"));
        assert_eq!(parsed.rows[0][1].as_deref(), Some("12.50"));
        assert_eq!(parsed.rows[0][2].as_deref(), Some("2024-01-01"));
        // 字符串类型 `1.0` 不应被误归一化
        assert_eq!(parsed.rows[0][3].as_deref(), Some("1.0"));
        assert_eq!(parsed.rows[1][0].as_deref(), Some("42"));
        assert_eq!(parsed.rows[1][1].as_deref(), Some("0"));
        assert_eq!(parsed.rows[1][2].as_deref(), Some("1900-02-28"));
        assert_eq!(parsed.rows[1][3].as_deref(), Some("1000"));
    }

    #[test]
    fn excel_serial_1900_leap_boundary_and_midnight_rollover() {
        assert_eq!(excel_serial_to_iso(1.0).as_deref(), Some("1900-01-01"));
        assert_eq!(excel_serial_to_iso(59.0).as_deref(), Some("1900-02-28"));
        assert_eq!(excel_serial_to_iso(61.0).as_deref(), Some("1900-03-01"));
        // 45292.999999 -> seconds 进位到次日 00:00:00
        assert_eq!(
            excel_serial_to_iso(45292.999999).as_deref(),
            Some("2024-01-02 00:00:00")
        );
        // 59.999999 -> 跨过不存在的 1900-02-29 直接到 1900-03-01 00:00:00
        assert_eq!(
            excel_serial_to_iso(59.999999).as_deref(),
            Some("1900-03-01 00:00:00")
        );
    }

    #[test]
    fn custom_date_format_detection_handles_single_letters_and_excludes_numeric_formats() {
        assert!(is_custom_date_format_code("yyyy-m-d"));
        assert!(is_custom_date_format_code("m/d/yy"));
        assert!(is_custom_date_format_code("h:m:s"));
        assert!(is_custom_date_format_code("yyyy\"年\"m\"月\"d\"日\""));
        assert!(is_custom_date_format_code("[h]:mm:ss"));
        assert!(!is_custom_date_format_code("General"));
        assert!(!is_custom_date_format_code("#,##0.00"));
        assert!(!is_custom_date_format_code("0.00 \"USD\""));
        assert!(!is_custom_date_format_code("[Red]#,##0.00"));
        assert!(!is_custom_date_format_code("0.00\\m"));
    }

    #[test]
    fn streaming_xlsx_writer_zero_alloc_escape_truncation_and_roundtrip() {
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
                key: "flag".into(),
                label: "flag".into(),
                type_name: Some("BOOLEAN".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
            ResultColumn {
                key: "note".into(),
                label: "note".into(),
                type_name: Some("TEXT".into()),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            },
        ];

        let over_long = "A".repeat(XLSX_MAX_CELL_CHARS + 50);
        let batch1 = vec![
            vec![
                CellValue::Int(1234567890123456789), // >15-digit Snowflake ID
                CellValue::Bool(true),
                CellValue::String("a<b&c>d\"e'f\u{0001}🚀".into()),
            ],
            vec![
                CellValue::Float(f64::NAN),
                CellValue::Null,
                CellValue::String(over_long.into()),
            ],
        ];
        let batch2 = vec![vec![
            CellValue::Int(42),
            CellValue::Bool(false),
            CellValue::String("plain-fast-path".into()),
        ]];

        let mut cursor = Cursor::new(Vec::new());
        let mut sw = XlsxStreamWriter::new(&mut cursor, "Streamed", &cols).unwrap();
        sw.write_batch(&batch1).unwrap();
        sw.write_batch(&batch2).unwrap();
        let _ = sw.finish().unwrap();

        let parsed = read_xlsx(&cursor.into_inner()).unwrap();
        assert_eq!(parsed.headers, vec!["id", "flag", "note"]);
        assert_eq!(parsed.rows.len(), 3);
        assert_eq!(parsed.rows[0][0].as_deref(), Some("1234567890123456789"));
        assert_eq!(parsed.rows[0][1].as_deref(), Some("true"));
        assert_eq!(parsed.rows[0][2].as_deref(), Some("a<b&c>d\"e'f🚀"));
        assert_eq!(parsed.rows[1][0].as_deref(), Some("NaN"));
        assert_eq!(parsed.rows[1][1], None);
        assert_eq!(
            parsed.rows[1][2].as_deref().map(|s| s.chars().count()),
            Some(XLSX_MAX_CELL_CHARS)
        );
        assert_eq!(parsed.rows[2][0].as_deref(), Some("42"));
        assert_eq!(parsed.rows[2][1].as_deref(), Some("false"));
        assert_eq!(parsed.rows[2][2].as_deref(), Some("plain-fast-path"));
    }

    #[test]
    fn p1_3_huge_excel_serial_and_i64_min_never_panic_or_lose_precision() {
        // Huge or non-finite serials must return None without panicking Duration::days
        assert_eq!(excel_serial_to_iso(1e20), None);
        assert_eq!(excel_serial_to_iso(f64::MAX), None);
        assert_eq!(excel_serial_to_iso(f64::INFINITY), None);
        assert_eq!(excel_serial_to_iso(f64::NAN), None);
        assert_eq!(excel_serial_to_iso(-5.0), None);
        assert_eq!(
            excel_serial_to_iso(2_958_465.0).as_deref(),
            Some("9999-12-31")
        );

        // Malicious worksheet with date-styled `<v>1e20</v>` gracefully falls back to raw text
        let mut date_styles = HashMap::new();
        date_styles.insert(1, ExcelDateStyle::DateOrDateTime);
        let xml = r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>1e20</v></c></row></sheetData></worksheet>"#;
        let rows = parse_sheet_rows(xml, &[], &date_styles, false).unwrap();
        assert_eq!(rows[0][0].as_deref(), Some("1e20"));

        // i64::MIN must not panic on abs() and must be serialized as inlineStr to preserve exact value
        let cols = vec![col("min_val"), col("max_val")];
        let data = vec![vec![CellValue::Int(i64::MIN), CellValue::Int(i64::MAX)]];
        let bytes = write_xlsx("IntBounds", &cols, &data).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        let sheet_xml = read_zip_text(&mut archive, "xl/worksheets/sheet1.xml").unwrap();
        assert!(sheet_xml.contains(&format!(
            "<c r=\"A2\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
            i64::MIN
        )));
        let parsed = read_xlsx(&bytes).unwrap();
        assert_eq!(parsed.rows[0][0].as_deref(), Some("-9223372036854775808"));
        assert_eq!(parsed.rows[0][1].as_deref(), Some("9223372036854775807"));

        // Phonetic <rPh><t> runs inside <si> must not pollute shared string values
        let sst = r#"<sst><si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si></sst>"#;
        assert_eq!(parse_shared_strings(sst).unwrap(), vec!["東京"]);
    }

    #[test]
    fn workbook_date1904_system_datetime_pure_time_and_leap_boundaries() {
        fn build_date_workbook(
            date1904_attr: Option<&str>,
            day_serial: &str,
            dt_serial: &str,
            time_serial: &str,
        ) -> Vec<u8> {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let wb_pr = match date1904_attr {
                Some(v) => format!(r#"<workbookPr date1904="{v}"/>"#),
                None => String::new(),
            };
            let workbook_xml = format!(
                r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{wb_pr}<sheets><sheet name="Sheet" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            );
            let entries = [
                ("xl/_rels/workbook.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#.to_string()),
                ("xl/workbook.xml", workbook_xml),
                ("xl/styles.xml", r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/><xf numFmtId="22" applyNumberFormat="1"/><xf numFmtId="21" applyNumberFormat="1"/></cellXfs></styleSheet>"#.to_string()),
                ("xl/worksheets/sheet1.xml", format!(
                    r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
                        <row r="1"><c r="A1" t="inlineStr"><is><t>d</t></is></c><c r="B1" t="inlineStr"><is><t>dt</t></is></c><c r="C1" t="inlineStr"><is><t>t</t></is></c></row>
                        <row r="2"><c r="A2" s="1"><v>{day_serial}</v></c><c r="B2" s="2"><v>{dt_serial}</v></c><c r="C2" s="3"><v>{time_serial}</v></c></row>
                    </sheetData></worksheet>"#
                )),
            ];
            for (name, body) in entries {
                zip.start_file(name, opts).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.finish().unwrap().into_inner()
        }

        let wb_1900 =
            read_xlsx(&build_date_workbook(Some("0"), "45292", "45292.5", "0.25")).unwrap();
        let wb_1904_num =
            read_xlsx(&build_date_workbook(Some("1"), "43830", "43830.5", "0.25")).unwrap();
        let wb_1904_bool = read_xlsx(&build_date_workbook(
            Some("true"),
            "43830",
            "43830.5",
            "0.25",
        ))
        .unwrap();
        let wb_default = read_xlsx(&build_date_workbook(None, "45292", "45292.5", "0.25")).unwrap();

        assert_eq!(wb_1900.rows[0][0].as_deref(), Some("2024-01-01"));
        assert_eq!(wb_1900.rows[0][1].as_deref(), Some("2024-01-01 12:00:00"));
        assert_eq!(wb_1900.rows[0][2].as_deref(), Some("06:00:00"));
        assert_eq!(wb_1904_num.rows, wb_1900.rows);
        assert_eq!(wb_1904_bool.rows, wb_1900.rows);
        assert_eq!(wb_default.rows, wb_1900.rows);

        // 1904 epoch start & real 1904 leap day vs 1900 boundary
        assert_eq!(
            excel_serial_to_iso_with_date_system(0.0, true).as_deref(),
            Some("1904-01-01")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(59.0, true).as_deref(),
            Some("1904-02-29")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(60.0, true).as_deref(),
            Some("1904-03-01")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(43830.999999, true).as_deref(),
            Some("2024-01-02 00:00:00")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(59.0, false).as_deref(),
            Some("1900-02-28")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(61.0, false).as_deref(),
            Some("1900-03-01")
        );
        assert_eq!(
            excel_serial_to_iso_with_date_system(0.5, false).as_deref(),
            Some("12:00:00")
        );
    }
}
