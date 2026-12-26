//! `.zqlpkg` v1 ZIP container + `ZQLB` binary row format v1 writer and reader.
//!
//! Layout inside a `.zqlpkg` archive:
//! - `manifest.json` — package metadata, tables, row counts, and part descriptors
//! - `schema.json` — introspected table designs and schema metadata
//! - `verify/checksums.json` — SHA-256 checksums of `schema.json` and every `data/<table_id>/part-NNNNN.zqlb`
//! - `data/<table_id>/part-00001.zqlb` — binary framed rows (max 128 MiB or 200,000 rows per part)
//!
//! Binary `ZQLB` v1 format:
//! - Header: magic `b"ZQLB"` (4 bytes) + version `1u8` + `column_count: u32` (big-endian)
//! - Row loop: `0x01` (`ROW_PRESENT`) followed by `column_count` cells, terminated by `0x00` (`ROW_EOF`)
//! - 13 typed cell tags (`0..=12`):
//!   - `0`: NULL
//!   - `1`: INT64 (`i64` BE)
//!   - `2`: DOUBLE (`f64` BE)
//!   - `3`: DECIMAL_STRING (`u32` len + UTF-8)
//!   - `4`: BOOL (`u8`: 0 or 1)
//!   - `5`: STRING (`codec: u8` + `u32` len + payload)
//!   - `6`: BYTES (`codec: u8` + `u32` len + payload)
//!   - `7`: DATE (`u32` len + ISO-8601 UTF-8)
//!   - `8`: TIME (`u32` len + ISO-8601 UTF-8)
//!   - `9`: DATETIME / DATETIME_TZ (`u32` len + ISO-8601 UTF-8)
//!   - `10`: JSON (`codec: u8` + `u32` len + payload)
//!   - `11`: STREAM_BLOB (`codec: u8` + chunked `[u32 chunk_len][bytes]...[0u32]`)
//!   - `12`: STREAM_CLOB (`codec: u8` + chunked `[u32 chunk_len][bytes]...[0u32]`)
//!
//! Smart compression skips GZIP for payloads `< 512` bytes or already-compressed magic headers
//! (JPEG, PNG, GIF, ZIP, GZIP, PDF, MP4, ZSTD, 7z, XZ).

use crate::i18n::migration as i18n;
use crate::i18n::migration::MigrationMsg;
use base64::Engine as _;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};
use zql_core::{CellValue, ColumnInfo, DbType, ErrorCode, ObjectDetail, ZqlError, ZqlResult};

const PACKAGE_IO_BUF_BYTES: usize = 256 * 1024;
const PART_STREAM_BUF_BYTES: usize = 64 * 1024;

pub const ZQLB_MAGIC: &[u8; 4] = b"ZQLB";
pub const ZQLB_FORMAT_VERSION: u8 = 1;
pub const ROW_EOF: u8 = 0x00;
pub const ROW_PRESENT: u8 = 0x01;

pub const CODEC_RAW: u8 = 0;
pub const CODEC_GZIP: u8 = 1;

pub const SMART_GZIP_MIN_BYTES: usize = 512;
pub const INLINE_LOB_CAP_BYTES: usize = 64 * 1024;
pub const STREAM_CHUNK_SIZE: usize = 32 * 1024;
pub const MAX_PART_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_PART_ROWS: u64 = 200_000;
/// Maximum allowed column count in a single `.zqlb` part header.
pub const MAX_ZQLB_COLUMNS: u32 = 10_000;
/// Maximum raw or decompressed byte size of a single `.zqlb` cell/frame (64 MiB).
pub const MAX_ZQLB_CELL_BYTES: usize = 64 * 1024 * 1024;
/// Maximum cumulative decompressed bytes decoded from a single `.zqlb` part (512 MiB).
pub const MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
/// Writer rollover threshold for cumulative decompressed/decoded bytes per part (480 MiB < 512 MiB cap),
/// ensuring compressible tables roll over before any part can exceed the reader's 512 MiB budget.
pub const MAX_PART_DECOMPRESSED_BYTES: u64 = 480 * 1024 * 1024;
/// Maximum bytes read from a single `.zqlpkg` ZIP entry (256 MiB).
pub const MAX_ZIP_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

pub const TAG_NULL: u8 = 0;
pub const TAG_INT64: u8 = 1;
pub const TAG_DOUBLE: u8 = 2;
pub const TAG_DECIMAL: u8 = 3;
pub const TAG_BOOL: u8 = 4;
pub const TAG_STRING: u8 = 5;
pub const TAG_BYTES: u8 = 6;
pub const TAG_DATE: u8 = 7;
pub const TAG_TIME: u8 = 8;
pub const TAG_DATETIME: u8 = 9;
pub const TAG_JSON: u8 = 10;
pub const TAG_STREAM_BLOB: u8 = 11;
pub const TAG_STREAM_CLOB: u8 = 12;

/// Typed cell value stored inside a `.zqlb` data part.
#[derive(Debug, Clone, PartialEq)]
pub enum ZqlbCell {
    Null,
    Int64(i64),
    Double(f64),
    Decimal(String),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
    Date(String),
    Time(String),
    DateTime(String),
    Json(String),
    StreamBlob(Vec<u8>),
    StreamClob(String),
}

impl ZqlbCell {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Null => TAG_NULL,
            Self::Int64(_) => TAG_INT64,
            Self::Double(_) => TAG_DOUBLE,
            Self::Decimal(_) => TAG_DECIMAL,
            Self::Bool(_) => TAG_BOOL,
            Self::String(_) => TAG_STRING,
            Self::Bytes(_) => TAG_BYTES,
            Self::Date(_) => TAG_DATE,
            Self::Time(_) => TAG_TIME,
            Self::DateTime(_) => TAG_DATETIME,
            Self::Json(_) => TAG_JSON,
            Self::StreamBlob(_) => TAG_STREAM_BLOB,
            Self::StreamClob(_) => TAG_STREAM_CLOB,
        }
    }

    /// Approximate byte size of this cell in memory / payload.
    pub fn approx_bytes(&self) -> usize {
        match self {
            Self::Null => 1,
            Self::Int64(_) | Self::Double(_) => 8,
            Self::Bool(_) => 1,
            Self::Decimal(s)
            | Self::String(s)
            | Self::Date(s)
            | Self::Time(s)
            | Self::DateTime(s)
            | Self::Json(s)
            | Self::StreamClob(s) => s.len(),
            Self::Bytes(b) | Self::StreamBlob(b) => b.len(),
        }
    }

    /// Raw variable-length payload byte size validated against [`MAX_ZQLB_CELL_BYTES`].
    pub fn raw_payload_len(&self) -> usize {
        match self {
            Self::Null | Self::Int64(_) | Self::Double(_) | Self::Bool(_) => 0,
            Self::Decimal(s)
            | Self::String(s)
            | Self::Date(s)
            | Self::Time(s)
            | Self::DateTime(s)
            | Self::Json(s)
            | Self::StreamClob(s) => s.len(),
            Self::Bytes(b) | Self::StreamBlob(b) => b.len(),
        }
    }

    /// Exact byte count charged by [`ZqlbPartReader::account_decompressed`] when reading this cell.
    pub fn reader_decompressed_bytes(&self) -> u64 {
        match self {
            Self::Null => 0,
            Self::Bool(_) => 1,
            Self::Int64(_) | Self::Double(_) => 8,
            _ => self.raw_payload_len() as u64,
        }
    }

    /// Exact byte count charged by [`ZqlPackageReader::stream_part_rows`] decoded-bytes accounting.
    pub fn reader_decoded_bytes(&self) -> u64 {
        self.approx_bytes().max(std::mem::size_of::<ZqlbCell>()) as u64
    }

    /// Conservative upper bound on encoded wire bytes emitted for this cell in `.zqlb`.
    pub fn max_wire_bytes(&self) -> u64 {
        match self {
            Self::Null => 1,
            Self::Bool(_) => 2,
            Self::Int64(_) | Self::Double(_) => 9,
            Self::Decimal(s) | Self::Date(s) | Self::Time(s) | Self::DateTime(s) => {
                5u64.saturating_add(s.len() as u64)
            }
            Self::String(s) | Self::Json(s) => 6u64.saturating_add(s.len() as u64),
            Self::Bytes(b) => 6u64.saturating_add(b.len() as u64),
            Self::StreamBlob(b) => {
                let len = b.len() as u64;
                let chunks = len.div_ceil(STREAM_CHUNK_SIZE as u64);
                6u64.saturating_add(len)
                    .saturating_add(chunks.saturating_mul(4))
            }
            Self::StreamClob(s) => {
                let len = s.len() as u64;
                let chunks = len.div_ceil(STREAM_CHUNK_SIZE as u64);
                6u64.saturating_add(len)
                    .saturating_add(chunks.saturating_mul(4))
            }
        }
    }

    /// Convert a `CellValue` (as returned by `zql-engine`) into a typed `ZqlbCell`
    /// using an optional `ColumnInfo` type hint. Preserves `NULL` vs `""`.
    pub fn from_cell_value(value: &CellValue, col_hint: Option<&ColumnInfo>) -> Self {
        let is_binary = col_hint.is_some_and(|c| is_binary_type_name(&c.type_name));
        Self::from_cell_value_typed(value, col_hint, is_binary)
    }

    /// Convert a `CellValue` into a typed `ZqlbCell` using the driver's actual per-cell
    /// binary storage classification (`is_binary`), so SQLite `BLOB` columns storing text
    /// such as `'0xABCD'` remain `ZqlbCell::String` instead of being decoded as binary (#22).
    pub fn from_cell_value_typed(
        value: &CellValue,
        col_hint: Option<&ColumnInfo>,
        is_binary: bool,
    ) -> Self {
        let type_lower = col_hint
            .map(|c| c.type_name.to_ascii_lowercase())
            .unwrap_or_default();
        let is_boolean_hint = col_hint.is_some_and(|c| {
            zql_dialects::type_mapping::normalize_type(&c.type_name).kind
                == zql_dialects::type_mapping::CanonicalTypeKind::Boolean
        });

        match value {
            CellValue::Null => Self::Null,
            CellValue::Bool(b) => Self::Bool(*b),
            CellValue::Int(i) => {
                if is_boolean_hint && (*i == 0 || *i == 1) {
                    Self::Bool(*i != 0)
                } else if is_decimal_or_money_type(&type_lower) {
                    Self::Decimal(i.to_string())
                } else {
                    Self::Int64(*i)
                }
            }
            CellValue::Float(f) => {
                if is_decimal_or_money_type(&type_lower) {
                    Self::Decimal(f.to_string())
                } else {
                    Self::Double(*f)
                }
            }
            CellValue::String(s) => {
                if is_binary {
                    let bytes = decode_binary_string(s);
                    if bytes.len() > INLINE_LOB_CAP_BYTES {
                        Self::StreamBlob(bytes)
                    } else {
                        Self::Bytes(bytes)
                    }
                } else if type_lower.contains("json") {
                    Self::Json(s.to_string())
                } else if type_lower == "date" {
                    Self::Date(s.to_string())
                } else if type_lower == "time" || type_lower.starts_with("time ") {
                    Self::Time(s.to_string())
                } else if type_lower.contains("timestamp") || type_lower.contains("datetime") {
                    Self::DateTime(s.to_string())
                } else if is_decimal_or_money_type(&type_lower) {
                    Self::Decimal(s.to_string())
                } else if s.len() > INLINE_LOB_CAP_BYTES {
                    Self::StreamClob(s.to_string())
                } else {
                    Self::String(s.to_string())
                }
            }
        }
    }

    /// Convert back to a `CellValue` suitable for SQL binding / verification.
    pub fn to_cell_value(&self) -> CellValue {
        match self {
            Self::Null => CellValue::Null,
            Self::Int64(i) => CellValue::Int(*i),
            Self::Double(f) => CellValue::Float(*f),
            Self::Decimal(s)
            | Self::String(s)
            | Self::Date(s)
            | Self::Time(s)
            | Self::DateTime(s)
            | Self::Json(s)
            | Self::StreamClob(s) => CellValue::from(s.as_str()),
            Self::Bool(b) => CellValue::Bool(*b),
            Self::Bytes(b) | Self::StreamBlob(b) => CellValue::from(format!(
                "base64:{}",
                base64::engine::general_purpose::STANDARD.encode(b)
            )),
        }
    }
}

pub(crate) fn is_binary_type_name(type_name: &str) -> bool {
    let type_lower = type_name.trim().to_ascii_lowercase();
    if type_lower.is_empty() {
        return false;
    }
    if matches!(
        zql_dialects::type_mapping::normalize_type(&type_lower).kind,
        zql_dialects::type_mapping::CanonicalTypeKind::Binary
            | zql_dialects::type_mapping::CanonicalTypeKind::Varbinary
            | zql_dialects::type_mapping::CanonicalTypeKind::Blob
    ) {
        return true;
    }
    type_lower.contains("blob")
        || type_lower.contains("bytea")
        || type_lower.contains("binary")
        || type_lower.contains("raw")
        || type_lower.contains("image")
}

pub(crate) fn decode_binary_string(s: &str) -> Vec<u8> {
    if let Some(rest) = s.strip_prefix("base64:")
        && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(rest)
    {
        return bytes;
    }
    if let Some(hex) = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix("\\x"))
        .or_else(|| s.strip_prefix("\\X"))
        && hex.len().is_multiple_of(2)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let mut out = Vec::with_capacity(hex.len() / 2);
        for chunk in hex.as_bytes().as_chunks::<2>().0 {
            if let Ok(hex_str) = std::str::from_utf8(chunk)
                && let Ok(byte) = u8::from_str_radix(hex_str, 16)
            {
                out.push(byte);
            }
        }
        if out.len() == hex.len() / 2 {
            return out;
        }
    }
    s.as_bytes().to_vec()
}

/// Detect already-compressed binary payloads by magic header so we do not waste CPU re-GZIPping.
pub fn has_precompressed_magic(data: &[u8]) -> bool {
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return true; // JPEG
    }
    if data.len() >= 4 && &data[0..4] == b"\x89PNG" {
        return true; // PNG
    }
    if data.len() >= 4 && (&data[0..4] == b"GIF8") {
        return true; // GIF
    }
    if data.len() >= 4 && &data[0..4] == b"PK\x03\x04" {
        return true; // ZIP / DOCX / XLSX / JAR
    }
    if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
        return true; // GZIP
    }
    if data.len() >= 4 && &data[0..4] == b"%PDF" {
        return true; // PDF
    }
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        return true; // MP4 / MOV / HEIC
    }
    if data.len() >= 4 && data[0..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return true; // ZSTD
    }
    if data.len() >= 6 && data[0..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        return true; // 7z
    }
    if data.len() >= 6 && data[0..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return true; // XZ
    }
    false
}

/// Decide whether smart GZIP compression should be attempted for a payload.
pub fn should_compress_payload(data: &[u8]) -> bool {
    data.len() >= SMART_GZIP_MIN_BYTES && !has_precompressed_magic(data)
}

fn encode_smart_bytes(raw: &[u8]) -> ZqlResult<(u8, Vec<u8>)> {
    if should_compress_payload(raw) {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(raw).map_err(io_err)?;
        let compressed = enc.finish().map_err(io_err)?;
        if compressed.len() < raw.len() {
            return Ok((CODEC_GZIP, compressed));
        }
    }
    Ok((CODEC_RAW, raw.to_vec()))
}

fn decode_smart_bytes(codec: u8, payload: &[u8], max_out_bytes: usize) -> ZqlResult<Vec<u8>> {
    match codec {
        CODEC_RAW => {
            if payload.len() > max_out_bytes {
                return Err(ZqlError::bad_request(i18n::format_zqlb_cell_limit(
                    max_out_bytes,
                )));
            }
            Ok(payload.to_vec())
        }
        CODEC_GZIP => {
            let mut dec = GzDecoder::new(payload).take((max_out_bytes as u64).saturating_add(1));
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(io_err)?;
            if out.len() > max_out_bytes {
                return Err(ZqlError::bad_request(i18n::format_zqlb_gzip_bomb(
                    max_out_bytes,
                )));
            }
            Ok(out)
        }
        other => Err(ZqlError::bad_request(i18n::format_zqlb_unsupported_codec(
            other,
        ))),
    }
}

/// Streaming writer for a single `.zqlb` data part.
pub struct ZqlbPartWriter<W: Write> {
    writer: W,
    column_count: u32,
    row_count: u64,
    bytes_written: u64,
    decompressed_bytes: u64,
    decoded_bytes: u64,
    finished: bool,
}

impl<W: Write> ZqlbPartWriter<W> {
    pub fn new(mut writer: W, column_count: u32) -> ZqlResult<Self> {
        if column_count == 0 || column_count > MAX_ZQLB_COLUMNS {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_invalid_column_count(column_count, MAX_ZQLB_COLUMNS),
            ));
        }
        writer.write_all(ZQLB_MAGIC).map_err(io_err)?;
        writer.write_all(&[ZQLB_FORMAT_VERSION]).map_err(io_err)?;
        writer
            .write_all(&column_count.to_be_bytes())
            .map_err(io_err)?;
        Ok(Self {
            writer,
            column_count,
            row_count: 0,
            bytes_written: 9,
            decompressed_bytes: 0,
            decoded_bytes: 0,
            finished: false,
        })
    }

    pub fn write_row(&mut self, cells: &[ZqlbCell]) -> ZqlResult<()> {
        if cells.len() != self.column_count as usize {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_column_count_mismatch(self.column_count, cells.len()),
            ));
        }
        let mut row_decompressed = 0u64;
        let mut row_decoded = 0u64;
        for cell in cells {
            if cell.raw_payload_len() > MAX_ZQLB_CELL_BYTES {
                return Err(ZqlError::bad_request(i18n::format_zqlb_cell_limit(
                    MAX_ZQLB_CELL_BYTES,
                )));
            }
            row_decompressed = row_decompressed.saturating_add(cell.reader_decompressed_bytes());
            row_decoded = row_decoded.saturating_add(cell.reader_decoded_bytes());
        }
        let next_decompressed = self.decompressed_bytes.saturating_add(row_decompressed);
        let next_decoded = self.decoded_bytes.saturating_add(row_decoded);
        if next_decompressed > MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES
            || next_decoded > MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES
        {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_total_decompressed_limit(MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES),
            ));
        }
        self.write_bytes(&[ROW_PRESENT])?;
        for cell in cells {
            self.write_cell(cell)?;
        }
        self.decompressed_bytes = next_decompressed;
        self.decoded_bytes = next_decoded;
        self.row_count += 1;
        Ok(())
    }

    pub fn row_count(&self) -> u64 {
        self.row_count
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn decompressed_bytes(&self) -> u64 {
        self.decompressed_bytes
    }

    pub fn decoded_bytes(&self) -> u64 {
        self.decoded_bytes
    }

    pub fn should_rollover(&self, max_rows: u64, max_bytes: u64) -> bool {
        self.should_rollover_with_decompressed(max_rows, max_bytes, MAX_PART_DECOMPRESSED_BYTES)
    }

    pub fn should_rollover_with_decompressed(
        &self,
        max_rows: u64,
        max_bytes: u64,
        max_decompressed_bytes: u64,
    ) -> bool {
        let decomp_cap = max_decompressed_bytes.min(MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES);
        self.row_count >= max_rows
            || self.bytes_written >= max_bytes
            || self.decompressed_bytes >= decomp_cap
            || self.decoded_bytes >= decomp_cap
    }

    pub fn finish(mut self) -> ZqlResult<(W, u64, u64)> {
        if !self.finished {
            self.write_bytes(&[ROW_EOF])?;
            self.writer.flush().map_err(io_err)?;
            self.finished = true;
        }
        Ok((self.writer, self.row_count, self.bytes_written))
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> ZqlResult<()> {
        self.writer.write_all(bytes).map_err(io_err)?;
        self.bytes_written += bytes.len() as u64;
        Ok(())
    }

    fn write_u32(&mut self, v: u32) -> ZqlResult<()> {
        self.write_bytes(&v.to_be_bytes())
    }

    fn write_len_prefixed(&mut self, bytes: &[u8]) -> ZqlResult<()> {
        let len = u32::try_from(bytes.len())
            .map_err(|_| ZqlError::bad_request(MigrationMsg::ZqlbCellOverU32.text()))?;
        self.write_u32(len)?;
        self.write_bytes(bytes)
    }

    fn write_chunked_stream(&mut self, raw: &[u8]) -> ZqlResult<()> {
        let (codec, payload) = encode_smart_bytes(raw)?;
        self.write_bytes(&[codec])?;
        for chunk in payload.chunks(STREAM_CHUNK_SIZE) {
            self.write_u32(chunk.len() as u32)?;
            self.write_bytes(chunk)?;
        }
        self.write_u32(0)
    }

    fn write_cell(&mut self, cell: &ZqlbCell) -> ZqlResult<()> {
        self.write_bytes(&[cell.tag()])?;
        match cell {
            ZqlbCell::Null => Ok(()),
            ZqlbCell::Int64(v) => self.write_bytes(&v.to_be_bytes()),
            ZqlbCell::Double(v) => self.write_bytes(&v.to_be_bytes()),
            ZqlbCell::Decimal(s)
            | ZqlbCell::Date(s)
            | ZqlbCell::Time(s)
            | ZqlbCell::DateTime(s) => self.write_len_prefixed(s.as_bytes()),
            ZqlbCell::Bool(b) => self.write_bytes(&[u8::from(*b)]),
            ZqlbCell::String(s) | ZqlbCell::Json(s) => {
                let (codec, payload) = encode_smart_bytes(s.as_bytes())?;
                self.write_bytes(&[codec])?;
                self.write_len_prefixed(&payload)
            }
            ZqlbCell::Bytes(b) => {
                let (codec, payload) = encode_smart_bytes(b)?;
                self.write_bytes(&[codec])?;
                self.write_len_prefixed(&payload)
            }
            ZqlbCell::StreamBlob(b) => self.write_chunked_stream(b),
            ZqlbCell::StreamClob(s) => self.write_chunked_stream(s.as_bytes()),
        }
    }
}

/// Streaming reader for a single `.zqlb` data part.
pub struct ZqlbPartReader<R: Read> {
    reader: R,
    column_count: u32,
    total_decompressed_bytes: u64,
    eof: bool,
}

impl<R: Read> ZqlbPartReader<R> {
    pub fn new(mut reader: R) -> ZqlResult<Self> {
        let mut magic = [0u8; 4];
        reader.read_exact(&mut magic).map_err(io_err)?;
        if &magic != ZQLB_MAGIC {
            return Err(ZqlError::bad_request(MigrationMsg::ZqlbInvalidMagic.text()));
        }
        let mut ver = [0u8; 1];
        reader.read_exact(&mut ver).map_err(io_err)?;
        if ver[0] != ZQLB_FORMAT_VERSION {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_unsupported_version(ver[0]),
            ));
        }
        let mut col_buf = [0u8; 4];
        reader.read_exact(&mut col_buf).map_err(io_err)?;
        let column_count = u32::from_be_bytes(col_buf);
        if column_count == 0 || column_count > MAX_ZQLB_COLUMNS {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_invalid_column_count(column_count, MAX_ZQLB_COLUMNS),
            ));
        }
        Ok(Self {
            reader,
            column_count,
            total_decompressed_bytes: 0,
            eof: false,
        })
    }

    pub fn column_count(&self) -> u32 {
        self.column_count
    }

    fn account_decompressed(&mut self, bytes: usize) -> ZqlResult<()> {
        self.total_decompressed_bytes = self.total_decompressed_bytes.saturating_add(bytes as u64);
        if self.total_decompressed_bytes > MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_total_decompressed_limit(MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES),
            ));
        }
        Ok(())
    }

    pub fn next_row(&mut self) -> ZqlResult<Option<Vec<ZqlbCell>>> {
        if self.eof {
            return Ok(None);
        }
        let mut marker = [0u8; 1];
        self.reader.read_exact(&mut marker).map_err(io_err)?;
        match marker[0] {
            ROW_EOF => {
                self.eof = true;
                Ok(None)
            }
            ROW_PRESENT => {
                let mut row = Vec::with_capacity((self.column_count as usize).min(256));
                for _ in 0..self.column_count {
                    row.push(self.read_cell()?);
                }
                Ok(Some(row))
            }
            other => Err(ZqlError::bad_request(i18n::format_zqlb_invalid_row_marker(
                other,
            ))),
        }
    }

    fn read_u8(&mut self) -> ZqlResult<u8> {
        let mut buf = [0u8; 1];
        self.reader.read_exact(&mut buf).map_err(io_err)?;
        Ok(buf[0])
    }

    fn read_u32(&mut self) -> ZqlResult<u32> {
        let mut buf = [0u8; 4];
        self.reader.read_exact(&mut buf).map_err(io_err)?;
        Ok(u32::from_be_bytes(buf))
    }

    fn read_len_prefixed(&mut self) -> ZqlResult<Vec<u8>> {
        let len = self.read_u32()? as usize;
        if len > MAX_ZQLB_CELL_BYTES {
            return Err(ZqlError::bad_request(i18n::format_zqlb_frame_too_large(
                len,
                MAX_ZQLB_CELL_BYTES,
            )));
        }
        // Read incrementally via `.take()` so a corrupt length header never pre-allocates huge RAM.
        let mut buf = Vec::with_capacity(len.min(64 * 1024));
        self.reader
            .by_ref()
            .take(len as u64)
            .read_to_end(&mut buf)
            .map_err(io_err)?;
        if buf.len() != len {
            return Err(ZqlError::bad_request(i18n::format_zqlb_frame_truncated(
                len,
                buf.len(),
            )));
        }
        Ok(buf)
    }

    fn read_chunked_stream(&mut self) -> ZqlResult<Vec<u8>> {
        let codec = self.read_u8()?;
        let mut compressed = Vec::new();
        loop {
            let chunk_len = self.read_u32()? as usize;
            if chunk_len == 0 {
                break;
            }
            if chunk_len > MAX_ZQLB_CELL_BYTES
                || compressed.len().saturating_add(chunk_len) > MAX_ZQLB_CELL_BYTES
            {
                return Err(ZqlError::bad_request(i18n::format_zqlb_stream_too_large(
                    MAX_ZQLB_CELL_BYTES,
                )));
            }
            let before = compressed.len();
            self.reader
                .by_ref()
                .take(chunk_len as u64)
                .read_to_end(&mut compressed)
                .map_err(io_err)?;
            if compressed.len() - before != chunk_len {
                return Err(ZqlError::bad_request(
                    MigrationMsg::ZqlbChunkTruncated.text(),
                ));
            }
        }
        let raw = decode_smart_bytes(codec, &compressed, MAX_ZQLB_CELL_BYTES)?;
        self.account_decompressed(raw.len())?;
        Ok(raw)
    }

    fn read_cell(&mut self) -> ZqlResult<ZqlbCell> {
        let tag = self.read_u8()?;
        match tag {
            TAG_NULL => Ok(ZqlbCell::Null),
            TAG_INT64 => {
                let mut buf = [0u8; 8];
                self.reader.read_exact(&mut buf).map_err(io_err)?;
                self.account_decompressed(8)?;
                Ok(ZqlbCell::Int64(i64::from_be_bytes(buf)))
            }
            TAG_DOUBLE => {
                let mut buf = [0u8; 8];
                self.reader.read_exact(&mut buf).map_err(io_err)?;
                self.account_decompressed(8)?;
                Ok(ZqlbCell::Double(f64::from_be_bytes(buf)))
            }
            TAG_DECIMAL => {
                let b = self.read_len_prefixed()?;
                self.account_decompressed(b.len())?;
                Ok(ZqlbCell::Decimal(utf8_from_bytes(b)?))
            }
            TAG_BOOL => {
                self.account_decompressed(1)?;
                Ok(ZqlbCell::Bool(self.read_u8()? != 0))
            }
            TAG_STRING => {
                let codec = self.read_u8()?;
                let payload = self.read_len_prefixed()?;
                let raw = decode_smart_bytes(codec, &payload, MAX_ZQLB_CELL_BYTES)?;
                self.account_decompressed(raw.len())?;
                Ok(ZqlbCell::String(utf8_from_bytes(raw)?))
            }
            TAG_BYTES => {
                let codec = self.read_u8()?;
                let payload = self.read_len_prefixed()?;
                let raw = decode_smart_bytes(codec, &payload, MAX_ZQLB_CELL_BYTES)?;
                self.account_decompressed(raw.len())?;
                Ok(ZqlbCell::Bytes(raw))
            }
            TAG_DATE => {
                let b = self.read_len_prefixed()?;
                self.account_decompressed(b.len())?;
                Ok(ZqlbCell::Date(utf8_from_bytes(b)?))
            }
            TAG_TIME => {
                let b = self.read_len_prefixed()?;
                self.account_decompressed(b.len())?;
                Ok(ZqlbCell::Time(utf8_from_bytes(b)?))
            }
            TAG_DATETIME => {
                let b = self.read_len_prefixed()?;
                self.account_decompressed(b.len())?;
                Ok(ZqlbCell::DateTime(utf8_from_bytes(b)?))
            }
            TAG_JSON => {
                let codec = self.read_u8()?;
                let payload = self.read_len_prefixed()?;
                let raw = decode_smart_bytes(codec, &payload, MAX_ZQLB_CELL_BYTES)?;
                self.account_decompressed(raw.len())?;
                Ok(ZqlbCell::Json(utf8_from_bytes(raw)?))
            }
            TAG_STREAM_BLOB => Ok(ZqlbCell::StreamBlob(self.read_chunked_stream()?)),
            TAG_STREAM_CLOB => {
                let raw = self.read_chunked_stream()?;
                Ok(ZqlbCell::StreamClob(utf8_from_bytes(raw)?))
            }
            other => Err(ZqlError::bad_request(i18n::format_zqlb_unknown_cell_tag(
                other,
            ))),
        }
    }
}

/// Metadata for a single table inside a `.zqlpkg` archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageTableMeta {
    pub table_id: String,
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub row_count: u64,
    pub part_count: u32,
    pub data_bytes: u64,
}

/// Metadata for a single `.zqlb` data part inside a `.zqlpkg` archive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackagePartMeta {
    pub table_id: String,
    pub part_index: u32,
    pub path: String,
    pub row_count: u64,
    pub byte_size: u64,
    pub sha256: String,
}

/// `manifest.json` stored inside `.zqlpkg`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageManifest {
    pub format_version: i32,
    pub source_db_type: DbType,
    pub source_version: Option<String>,
    pub source_schema: Option<String>,
    pub created_at: String,
    pub table_count: usize,
    pub total_rows: u64,
    pub total_bytes: u64,
    pub tables: Vec<PackageTableMeta>,
    pub parts: Vec<PackagePartMeta>,
}

/// `schema.json` stored inside `.zqlpkg`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageSchema {
    pub source_db_type: DbType,
    pub source_schema: Option<String>,
    pub tables: Vec<ObjectDetail>,
}

/// `verify/checksums.json` stored inside `.zqlpkg`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageChecksums {
    pub algorithm: String,
    pub files: BTreeMap<String, String>,
}

/// Complete builder for creating a `.zqlpkg` ZIP package.
pub struct ZqlPackageWriter {
    zip: ZipWriter<BufWriter<File>>,
    checksums: BTreeMap<String, String>,
    tables: Vec<PackageTableMeta>,
    parts: Vec<PackagePartMeta>,
    source_db_type: DbType,
    source_version: Option<String>,
    source_schema: Option<String>,
    total_rows: u64,
    total_bytes: u64,
}

impl ZqlPackageWriter {
    pub fn create(
        path: &Path,
        source_db_type: DbType,
        source_version: Option<String>,
        source_schema: Option<String>,
    ) -> ZqlResult<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        let file = File::create(path).map_err(io_err)?;
        let zip = ZipWriter::new(BufWriter::with_capacity(PACKAGE_IO_BUF_BYTES, file));
        Ok(Self {
            zip,
            checksums: BTreeMap::new(),
            tables: Vec::new(),
            parts: Vec::new(),
            source_db_type,
            source_version,
            source_schema,
            total_rows: 0,
            total_bytes: 0,
        })
    }

    pub fn write_schema(&mut self, schema: &PackageSchema) -> ZqlResult<()> {
        let bytes = serde_json::to_vec_pretty(schema).map_err(json_err)?;
        self.write_entry("schema.json", &bytes, CompressionMethod::Deflated)?;
        Ok(())
    }

    /// Write all rows for a table, splitting automatically into `.zqlb` parts
    /// once `MAX_PART_ROWS` or `MAX_PART_BYTES` is reached.
    pub fn write_table_rows(
        &mut self,
        table_id: &str,
        schema: Option<String>,
        table_name: &str,
        columns: &[String],
        rows: &[Vec<ZqlbCell>],
    ) -> ZqlResult<PackageTableMeta> {
        self.write_table_rows_with_limits(
            table_id,
            schema,
            table_name,
            columns,
            rows,
            MAX_PART_ROWS,
            MAX_PART_BYTES,
        )
    }

    /// Begin streaming rows for a single table across `.zqlb` parts without buffering the full table in RAM.
    pub fn begin_table_stream<'a>(
        &'a mut self,
        table_id: impl Into<String>,
        schema: Option<String>,
        table_name: impl Into<String>,
        columns: Vec<String>,
        max_part_rows: u64,
        max_part_bytes: u64,
    ) -> ZqlResult<ZqlTableStream<'a>> {
        let col_count = u32::try_from(columns.len()).map_err(|_| {
            ZqlError::bad_request(i18n::format_zqlb_invalid_column_count(
                u32::MAX,
                MAX_ZQLB_COLUMNS,
            ))
        })?;
        Ok(ZqlTableStream {
            pkg: self,
            table_id: table_id.into(),
            schema,
            table_name: table_name.into(),
            columns,
            max_part_rows,
            max_part_bytes,
            max_part_decompressed_bytes: MAX_PART_DECOMPRESSED_BYTES,
            part_idx: 1,
            table_rows: 0,
            table_bytes: 0,
            part_writer: ZqlbPartWriter::new(Vec::<u8>::new(), col_count)?,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_table_rows_with_limits(
        &mut self,
        table_id: &str,
        schema: Option<String>,
        table_name: &str,
        columns: &[String],
        rows: &[Vec<ZqlbCell>],
        max_part_rows: u64,
        max_part_bytes: u64,
    ) -> ZqlResult<PackageTableMeta> {
        let mut stream = self.begin_table_stream(
            table_id,
            schema,
            table_name,
            columns.to_vec(),
            max_part_rows,
            max_part_bytes,
        )?;
        for row in rows {
            stream.write_row(row)?;
        }
        stream.finish()
    }

    /// Finalize the `.zqlpkg` archive by writing `verify/checksums.json` and `manifest.json`.
    pub fn finish(mut self) -> ZqlResult<PackageManifest> {
        let checksums = PackageChecksums {
            algorithm: "SHA-256".to_string(),
            files: self.checksums.clone(),
        };
        let cs_bytes = serde_json::to_vec_pretty(&checksums).map_err(json_err)?;
        self.write_entry(
            "verify/checksums.json",
            &cs_bytes,
            CompressionMethod::Deflated,
        )?;

        let manifest = PackageManifest {
            format_version: i32::from(ZQLB_FORMAT_VERSION),
            source_db_type: self.source_db_type,
            source_version: self.source_version.clone(),
            source_schema: self.source_schema.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            table_count: self.tables.len(),
            total_rows: self.total_rows,
            total_bytes: self.total_bytes,
            tables: self.tables.clone(),
            parts: self.parts.clone(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(json_err)?;
        self.write_entry(
            "manifest.json",
            &manifest_bytes,
            CompressionMethod::Deflated,
        )?;
        let mut inner = self.zip.finish().map_err(zip_err)?;
        inner.flush().map_err(io_err)?;
        Ok(manifest)
    }

    fn write_entry(
        &mut self,
        name: &str,
        bytes: &[u8],
        method: CompressionMethod,
    ) -> ZqlResult<String> {
        let opts = SimpleFileOptions::default().compression_method(method);
        self.zip.start_file(name, opts).map_err(zip_err)?;
        self.zip.write_all(bytes).map_err(io_err)?;
        let digest = hex_sha256(bytes);
        if name != "manifest.json" && name != "verify/checksums.json" {
            self.checksums.insert(name.to_string(), digest.clone());
        }
        Ok(digest)
    }
}

/// Streaming per-table writer feeding rows across `.zqlb` parts without full-table RAM buffering.
pub struct ZqlTableStream<'a> {
    pkg: &'a mut ZqlPackageWriter,
    table_id: String,
    schema: Option<String>,
    table_name: String,
    columns: Vec<String>,
    max_part_rows: u64,
    max_part_bytes: u64,
    max_part_decompressed_bytes: u64,
    part_idx: u32,
    table_rows: u64,
    table_bytes: u64,
    part_writer: ZqlbPartWriter<Vec<u8>>,
}

impl<'a> ZqlTableStream<'a> {
    /// Override the per-part uncompressed/decoded rollover threshold (clamped to the 512 MiB reader cap).
    pub fn with_max_part_decompressed_bytes(mut self, max_bytes: u64) -> Self {
        self.max_part_decompressed_bytes = max_bytes.clamp(1, MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES);
        self
    }

    fn rollover_part(&mut self) -> ZqlResult<()> {
        let col_count = self.columns.len() as u32;
        let finished = std::mem::replace(
            &mut self.part_writer,
            ZqlbPartWriter::new(Vec::<u8>::new(), col_count)?,
        );
        let (buf, part_rows, _) = finished.finish()?;
        let entry_path = format!("data/{}/part-{:05}.zqlb", self.table_id, self.part_idx);
        let sha = self
            .pkg
            .write_entry(&entry_path, &buf, CompressionMethod::Stored)?;
        self.table_bytes += buf.len() as u64;
        self.pkg.parts.push(PackagePartMeta {
            table_id: self.table_id.clone(),
            part_index: self.part_idx,
            path: entry_path,
            row_count: part_rows,
            byte_size: buf.len() as u64,
            sha256: sha,
        });
        self.part_idx += 1;
        Ok(())
    }

    pub fn write_row(&mut self, row: &[ZqlbCell]) -> ZqlResult<()> {
        if row.len() != self.columns.len() {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_column_count_mismatch(self.columns.len() as u32, row.len()),
            ));
        }

        let mut row_decompressed = 0u64;
        let mut row_decoded = 0u64;
        let mut row_max_wire = 1u64; // ROW_PRESENT marker
        for (idx, cell) in row.iter().enumerate() {
            let raw_len = cell.raw_payload_len();
            if raw_len > MAX_ZQLB_CELL_BYTES {
                let col_name = self.columns.get(idx).map(String::as_str).unwrap_or("?");
                return Err(ZqlError::bad_request(i18n::format_zqlb_table_cell_limit(
                    &self.table_name,
                    col_name,
                    raw_len,
                    MAX_ZQLB_CELL_BYTES,
                )));
            }
            row_decompressed = row_decompressed.saturating_add(cell.reader_decompressed_bytes());
            row_decoded = row_decoded.saturating_add(cell.reader_decoded_bytes());
            row_max_wire = row_max_wire.saturating_add(cell.max_wire_bytes());
        }

        let row_decoded_peak = row_decompressed.max(row_decoded);
        if row_decoded_peak > MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES {
            return Err(ZqlError::bad_request(i18n::format_zqlb_table_row_limit(
                &self.table_name,
                row_decoded_peak,
                MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES,
            )));
        }

        // Pre-rollover BEFORE writing this row whenever adding it would push the current part
        // past the reader's decompressed/decoded budget or ZIP entry size budget.
        let decomp_cap = self
            .max_part_decompressed_bytes
            .min(MAX_ZQLB_TOTAL_DECOMPRESSED_BYTES);
        if self.part_writer.row_count() > 0
            && (self
                .part_writer
                .decompressed_bytes()
                .saturating_add(row_decompressed)
                > decomp_cap
                || self.part_writer.decoded_bytes().saturating_add(row_decoded) > decomp_cap
                || self
                    .part_writer
                    .bytes_written()
                    .saturating_add(row_max_wire)
                    .saturating_add(1)
                    > MAX_ZIP_ENTRY_BYTES)
        {
            self.rollover_part()?;
        }

        self.part_writer.write_row(row)?;
        let projected_entry_bytes = self.part_writer.bytes_written().saturating_add(1);
        if projected_entry_bytes > MAX_ZIP_ENTRY_BYTES {
            return Err(ZqlError::bad_request(
                i18n::format_zqlb_table_part_wire_limit(
                    &self.table_name,
                    projected_entry_bytes,
                    MAX_ZIP_ENTRY_BYTES,
                ),
            ));
        }

        self.table_rows += 1;
        if self.part_writer.should_rollover_with_decompressed(
            self.max_part_rows,
            self.max_part_bytes,
            decomp_cap,
        ) {
            self.rollover_part()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> ZqlResult<PackageTableMeta> {
        let final_part_count = if self.part_writer.row_count() > 0 || self.part_idx == 1 {
            let (buf, part_rows, _) = self.part_writer.finish()?;
            let entry_path = format!("data/{}/part-{:05}.zqlb", self.table_id, self.part_idx);
            let sha = self
                .pkg
                .write_entry(&entry_path, &buf, CompressionMethod::Stored)?;
            self.table_bytes += buf.len() as u64;
            self.pkg.parts.push(PackagePartMeta {
                table_id: self.table_id.clone(),
                part_index: self.part_idx,
                path: entry_path,
                row_count: part_rows,
                byte_size: buf.len() as u64,
                sha256: sha,
            });
            self.part_idx
        } else {
            self.part_idx - 1
        };

        let meta = PackageTableMeta {
            table_id: self.table_id,
            schema: self.schema,
            name: self.table_name,
            columns: self.columns,
            row_count: self.table_rows,
            part_count: final_part_count,
            data_bytes: self.table_bytes,
        };
        self.pkg.total_rows += meta.row_count;
        self.pkg.total_bytes += meta.data_bytes;
        self.pkg.tables.push(meta.clone());
        Ok(meta)
    }
}

/// Streaming reader wrapper that computes SHA-256 and enforces an entry expansion cap on the fly.
struct HashingEntryReader<R: Read> {
    inner: R,
    hasher: Sha256,
    bytes_read: u64,
    limit: u64,
    entry_name: String,
    overflowed: bool,
}

impl<R: Read> HashingEntryReader<R> {
    fn new(inner: R, entry_name: &str, limit: u64) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes_read: 0,
            limit,
            entry_name: entry_name.to_string(),
            overflowed: false,
        }
    }

    /// Drain any trailing unread bytes through the SHA-256 hasher and return the hex digest.
    fn finish_hex(mut self) -> ZqlResult<String> {
        if self.overflowed {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_entry_expanded_too_large(&self.entry_name, self.limit),
            ));
        }
        let mut sink = [0u8; 8192];
        loop {
            let n = self.read(&mut sink).map_err(io_err)?;
            if n == 0 {
                break;
            }
        }
        if self.overflowed {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_entry_expanded_too_large(&self.entry_name, self.limit),
            ));
        }
        Ok(self
            .hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }
}

impl<R: Read> Read for HashingEntryReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.bytes_read = self.bytes_read.saturating_add(n as u64);
            if self.bytes_read > self.limit {
                self.overflowed = true;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    i18n::format_zqlpkg_entry_expanded_too_large(&self.entry_name, self.limit),
                ));
            }
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

/// Reader & integrity verifier for `.zqlpkg` archives.
pub struct ZqlPackageReader {
    archive: ZipArchive<BufReader<File>>,
    pub manifest: PackageManifest,
    pub schema: PackageSchema,
    pub checksums: PackageChecksums,
}

impl ZqlPackageReader {
    pub fn open(path: &Path) -> ZqlResult<Self> {
        let file = File::open(path).map_err(io_err)?;
        let mut archive = ZipArchive::new(BufReader::with_capacity(PACKAGE_IO_BUF_BYTES, file))
            .map_err(zip_err)?;
        let manifest: PackageManifest =
            serde_json::from_slice(&read_zip_entry(&mut archive, "manifest.json")?)
                .map_err(json_err)?;
        if manifest.format_version != i32::from(ZQLB_FORMAT_VERSION) {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_unsupported_version(manifest.format_version),
            ));
        }
        let schema: PackageSchema =
            serde_json::from_slice(&read_zip_entry(&mut archive, "schema.json")?)
                .map_err(json_err)?;
        let checksums: PackageChecksums =
            serde_json::from_slice(&read_zip_entry(&mut archive, "verify/checksums.json")?)
                .map_err(json_err)?;
        Ok(Self {
            archive,
            manifest,
            schema,
            checksums,
        })
    }

    /// Fast O(1) verification of manifest/checksum metadata consistency and `schema.json` SHA-256.
    /// Pair with [`Self::stream_part_rows`] to verify every `.zqlb` data part in a single pass
    /// without decompressing or hashing the archive twice.
    pub fn verify_metadata_and_schema(&mut self) -> ZqlResult<u64> {
        if self.checksums.algorithm != "SHA-256"
            || !self.checksums.files.contains_key("schema.json")
            || self
                .manifest
                .parts
                .iter()
                .any(|p| self.checksums.files.get(&p.path) != Some(&p.sha256))
            || self.manifest.table_count != self.manifest.tables.len()
            || self.manifest.source_db_type != self.schema.source_db_type
        {
            return Err(ZqlError::bad_request(
                MigrationMsg::ZqlpkgManifestMismatch.text(),
            ));
        }
        let expected = self
            .checksums
            .files
            .get("schema.json")
            .cloned()
            .unwrap_or_default();
        let (actual, schema_bytes) = stream_hash_zip_entry(&mut self.archive, "schema.json")?;
        if actual != expected {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_checksum_mismatch("schema.json", &expected, &actual),
            ));
        }
        Ok(schema_bytes)
    }

    /// Verify every entry listed in `verify/checksums.json` matches its SHA-256 digest using
    /// a fixed 64 KiB streaming buffer (O(1) RAM while enforcing per-entry and 16 GiB total caps).
    pub fn verify_checksums(&mut self) -> ZqlResult<()> {
        let mut expanded = self.verify_metadata_and_schema()?;
        let entries: Vec<(String, String)> = self
            .checksums
            .files
            .iter()
            .filter(|(k, _)| k.as_str() != "schema.json")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (path, expected) in entries {
            let (actual, entry_bytes) = stream_hash_zip_entry(&mut self.archive, &path)?;
            expanded = expanded.saturating_add(entry_bytes);
            if expanded > 16 * 1024 * 1024 * 1024 {
                return Err(ZqlError::bad_request(
                    MigrationMsg::ZqlpkgExpandedTooLarge.text(),
                ));
            }
            if actual != expected {
                return Err(ZqlError::bad_request(
                    i18n::format_zqlpkg_checksum_mismatch(&path, &expected, &actual),
                ));
            }
        }
        Ok(())
    }

    /// Single-pass streaming `.zqlb` part reader: simultaneously decompresses the ZIP entry,
    /// updates SHA-256 on the exact part bytes, decodes rows into bounded `batch_size` chunks,
    /// invokes `on_batch` per chunk, and validates the final SHA-256 digest before returning.
    pub fn stream_part_rows<F>(
        &mut self,
        part_path: &str,
        batch_size: usize,
        mut on_batch: F,
    ) -> ZqlResult<u64>
    where
        F: FnMut(Vec<Vec<ZqlbCell>>) -> ZqlResult<()>,
    {
        let expected = self
            .checksums
            .files
            .get(part_path)
            .cloned()
            .ok_or_else(|| ZqlError::bad_request(MigrationMsg::ZqlpkgPartMissingChecksum.text()))?;

        let entry = self
            .archive
            .by_name(part_path)
            .map_err(|e| ZqlError::bad_request(i18n::format_zqlpkg_missing_entry(part_path, e)))?;
        let limit = if part_path.starts_with("data/") {
            MAX_ZIP_ENTRY_BYTES
        } else {
            32 * 1024 * 1024
        };
        if entry.size() > limit {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_entry_declared_too_large(part_path, limit),
            ));
        }

        let hashing_reader = HashingEntryReader::new(entry, part_path, limit);
        let buffered = BufReader::with_capacity(PART_STREAM_BUF_BYTES, hashing_reader);
        let mut part_reader = ZqlbPartReader::new(buffered)?;
        let step = batch_size.max(1);
        let mut batch: Vec<Vec<ZqlbCell>> = Vec::with_capacity(step.min(4096));
        let mut total_rows = 0u64;
        let mut decoded_bytes = 0usize;

        while let Some(row) = part_reader.next_row()? {
            for cell in &row {
                decoded_bytes = decoded_bytes
                    .saturating_add(cell.approx_bytes().max(std::mem::size_of::<ZqlbCell>()));
            }
            if decoded_bytes > 512 * 1024 * 1024 {
                return Err(ZqlError::bad_request(
                    MigrationMsg::ZqlpkgPartDecodedTooLarge.text(),
                ));
            }
            batch.push(row);
            total_rows += 1;
            if batch.len() >= step {
                let out = std::mem::replace(&mut batch, Vec::with_capacity(step.min(4096)));
                on_batch(out)?;
            }
        }
        if !batch.is_empty() {
            on_batch(batch)?;
        }

        // Verify the exact SHA-256 digest of the entire raw part stream (including any trailing bytes).
        let hashing_reader = part_reader.reader.into_inner();
        let actual = hashing_reader.finish_hex()?;
        if actual != expected {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_part_checksum_failed(part_path),
            ));
        }
        Ok(total_rows)
    }

    /// Read all rows for a single part path inside the archive (backed by single-pass `stream_part_rows`).
    pub fn read_part_rows(&mut self, part_path: &str) -> ZqlResult<Vec<Vec<ZqlbCell>>> {
        let mut rows = Vec::new();
        self.stream_part_rows(part_path, 2_000, |batch| {
            rows.extend(batch);
            Ok(())
        })?;
        Ok(rows)
    }

    /// Read all rows across all parts for a given `table_id`.
    pub fn read_table_rows(&mut self, table_id: &str) -> ZqlResult<Vec<Vec<ZqlbCell>>> {
        let part_paths: Vec<String> = self
            .manifest
            .parts
            .iter()
            .filter(|p| p.table_id == table_id)
            .map(|p| p.path.clone())
            .collect();
        let mut all = Vec::new();
        for path in part_paths {
            all.extend(self.read_part_rows(&path)?);
        }
        Ok(all)
    }
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn stream_hash_zip_entry(
    archive: &mut ZipArchive<BufReader<File>>,
    name: &str,
) -> ZqlResult<(String, u64)> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| ZqlError::bad_request(i18n::format_zqlpkg_missing_entry(name, e)))?;
    let limit = if name.starts_with("data/") {
        MAX_ZIP_ENTRY_BYTES
    } else {
        32 * 1024 * 1024
    };
    if entry.size() > limit {
        return Err(ZqlError::bad_request(
            i18n::format_zqlpkg_entry_declared_too_large(name, limit),
        ));
    }
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; PART_STREAM_BUF_BYTES];
    loop {
        let n = entry.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > limit {
            return Err(ZqlError::bad_request(
                i18n::format_zqlpkg_entry_expanded_too_large(name, limit),
            ));
        }
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((hex, total))
}

fn read_zip_entry(archive: &mut ZipArchive<BufReader<File>>, name: &str) -> ZqlResult<Vec<u8>> {
    let entry = archive
        .by_name(name)
        .map_err(|e| ZqlError::bad_request(i18n::format_zqlpkg_missing_entry(name, e)))?;
    let mut buf = Vec::new();
    let limit = if name.starts_with("data/") {
        MAX_ZIP_ENTRY_BYTES
    } else {
        32 * 1024 * 1024
    };
    if entry.size() > limit {
        return Err(ZqlError::bad_request(
            i18n::format_zqlpkg_entry_declared_too_large(name, limit),
        ));
    }
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(io_err)?;
    if buf.len() as u64 > limit {
        return Err(ZqlError::bad_request(
            i18n::format_zqlpkg_entry_expanded_too_large(name, limit),
        ));
    }
    Ok(buf)
}

fn utf8_from_bytes(bytes: Vec<u8>) -> ZqlResult<String> {
    String::from_utf8(bytes).map_err(|e| ZqlError::bad_request(i18n::format_zqlb_utf8_failed(e)))
}

fn io_err(err: std::io::Error) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        i18n::format_package_io_err(err),
    )
}

fn json_err(err: serde_json::Error) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        i18n::format_package_json_err(err),
    )
}

/// Match explicit decimal / numeric / number / money SQL types without false-matching
/// `ENUM(...)` or ClickHouse `Enum8(...)` / `Enum16(...)`.
fn is_decimal_or_money_type(type_lower: &str) -> bool {
    let mut inner = type_lower.trim();
    loop {
        if let Some(rest) = inner
            .strip_prefix("nullable(")
            .and_then(|s| s.strip_suffix(')'))
        {
            inner = rest.trim();
            continue;
        }
        if let Some(rest) = inner
            .strip_prefix("lowcardinality(")
            .and_then(|s| s.strip_suffix(')'))
        {
            inner = rest.trim();
            continue;
        }
        break;
    }
    let base = inner.split('(').next().unwrap_or(inner).trim();
    if base.starts_with("enum") {
        return false;
    }
    base.contains("decimal")
        || base.contains("numeric")
        || base.contains("number")
        || base.contains("money")
        || base == "dec"
        || base.starts_with("dec ")
}

fn zip_err(err: zip::result::ZipError) -> ZqlError {
    ZqlError::new(
        500,
        ErrorCode::InternalError,
        i18n::format_package_zip_err(err),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col_with_type(t: &str) -> ColumnInfo {
        ColumnInfo {
            name: "amount".into(),
            type_name: t.into(),
            column_size: Some(18),
            decimal_digits: Some(4),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            default_value: None,
            extra: None,
            generated_expression: None,
            remarks: None,
        }
    }

    #[test]
    fn from_cell_value_maps_num_and_money_string_types_to_decimal() {
        for ty in [
            "DEC(10,2)",
            "DEC UNSIGNED",
            "DECIMAL(18,4)",
            "Nullable(Decimal(18,4))",
            "NUMERIC(12,2)",
            "NUMBER(10,2)",
            "MONEY",
            "SMALLMONEY",
        ] {
            let col = col_with_type(ty);
            let cell = ZqlbCell::from_cell_value(&CellValue::String("12345.67".into()), Some(&col));
            assert_eq!(
                cell,
                ZqlbCell::Decimal("12345.67".into()),
                "type {ty} should preserve exact Decimal cell"
            );
        }

        // ENUM / ClickHouse Enum8 / Enum16 must NEVER be misclassified as Decimal via substring "num"
        for enum_ty in [
            "ENUM('active','inactive')",
            "Enum8('a'=1, 'b'=2)",
            "Nullable(Enum16('x'=1))",
        ] {
            let col = col_with_type(enum_ty);
            let cell = ZqlbCell::from_cell_value(&CellValue::String("active".into()), Some(&col));
            assert_eq!(
                cell,
                ZqlbCell::String("active".into()),
                "enum type {enum_ty} must remain ZqlbCell::String"
            );
        }
    }
}
