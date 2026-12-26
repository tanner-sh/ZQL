use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::i18n::coordinator as i18n;
use crate::i18n::coordinator::CoordMsg;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::{
    CellValue, CompilationError, DbType, ExecutionGuard, ScriptEofAction, ScriptTransactionMode,
    StatementKind, ZqlError, ZqlResult,
};
use zql_dialects::{
    ClassifiedStatement, DetailedStatementKind, DialectRegistry, ParsedStatement, SqlClassifier,
    SqlSplitter,
};
use zql_engine::{DbSession, EngineHub};
use zql_store::{
    NewAuditEvent, NewSqlCommandLog, SqlCommandJobRecord, SqlCommandLogRecord,
    SqlFileExecutionRecord, Store,
};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlFileSubmitRequest {
    pub schema_name: Option<String>,
    pub connection_id: i64,
    pub file_name: String,
    pub file_path: String,
    pub delimiter: Option<String>,
    #[serde(default)]
    pub transaction_mode: ScriptTransactionMode,
    #[serde(default)]
    pub end_of_file_action: ScriptEofAction,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommandWindowRequest {
    pub connection_id: i64,
    pub script: String,
    pub delimiter: Option<String>,
    /// `STOP` (default) or `CONTINUE`.
    pub on_error: String,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommandWindowView {
    pub execution: SqlFileExecutionRecord,
    pub job: SqlCommandJobRecord,
    pub logs: Vec<SqlCommandLogRecord>,
}

/// A single SQL statement emitted by `StreamingSqlFileReader` without loading the full file into RAM.
#[derive(Debug, Clone)]
pub struct StreamedStatement {
    pub sql: String,
    pub start_line: i64,
    pub end_line: i64,
    pub processed_bytes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

struct HashingFile {
    file: std::fs::File,
    hasher: Option<Sha256>,
}

impl Read for HashingFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        if n > 0
            && let Some(hasher) = self.hasher.as_mut()
        {
            hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

/// Streaming BOM-aware line reader supporting UTF-8, UTF-8-BOM, UTF-16LE, and UTF-16BE
/// using bounded 64 KiB chunks, with optional single-pass SHA-256 hashing.
struct DecodedLineReader {
    reader: BufReader<HashingFile>,
    encoding: FileEncoding,
    raw_bytes_read: i64,
    utf16_buf: Vec<u8>,
    utf16_pos: usize,
    utf16_eof: bool,
}

impl DecodedLineReader {
    fn open(path: &Path, compute_sha256: bool) -> ZqlResult<(Self, String)> {
        let mut file = std::fs::File::open(path)
            .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_open_failed(e)))?;
        let mut bom = [0u8; 3];
        let n = file
            .read(&mut bom)
            .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_read_header_failed(e)))?;
        let (encoding, charset, skip_bytes) = if n >= 3 && bom == [0xEF, 0xBB, 0xBF] {
            (FileEncoding::Utf8, "UTF-8-BOM".to_string(), 3u64)
        } else if n >= 2 && bom[0] == 0xFF && bom[1] == 0xFE {
            (FileEncoding::Utf16Le, "UTF-16LE".to_string(), 2u64)
        } else if n >= 2 && bom[0] == 0xFE && bom[1] == 0xFF {
            (FileEncoding::Utf16Be, "UTF-16BE".to_string(), 2u64)
        } else {
            (FileEncoding::Utf8, "UTF-8".to_string(), 0u64)
        };
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(skip_bytes))
            .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_seek_failed(e)))?;

        let hasher = if compute_sha256 {
            let mut h = Sha256::new();
            if skip_bytes > 0 {
                h.update(&bom[..skip_bytes as usize]);
            }
            Some(h)
        } else {
            None
        };

        Ok((
            Self {
                reader: BufReader::with_capacity(64 * 1024, HashingFile { file, hasher }),
                encoding,
                raw_bytes_read: skip_bytes as i64,
                utf16_buf: Vec::new(),
                utf16_pos: 0,
                utf16_eof: false,
            },
            charset,
        ))
    }

    fn finish_sha256(&mut self) -> ZqlResult<Option<String>> {
        if self.reader.get_ref().hasher.is_none() {
            return Ok(None);
        }
        // Drain any remaining unread bytes to EOF so the digest covers the entire file even if
        // scanning stopped early.
        let mut sink = [0u8; 64 * 1024];
        loop {
            let n = self
                .reader
                .read(&mut sink)
                .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_read_failed(e)))?;
            if n == 0 {
                break;
            }
        }
        Ok(self
            .reader
            .get_mut()
            .hasher
            .take()
            .map(|h| format!("{:x}", h.finalize())))
    }

    fn next_line(&mut self) -> ZqlResult<Option<String>> {
        match self.encoding {
            FileEncoding::Utf8 => {
                let mut line = String::new();
                let n = self
                    .reader
                    .read_line(&mut line)
                    .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_read_failed(e)))?;
                if n == 0 {
                    return Ok(None);
                }
                self.raw_bytes_read += n as i64;
                while line.ends_with('\n') || line.ends_with('\r') {
                    line.pop();
                }
                Ok(Some(line))
            }
            FileEncoding::Utf16Le | FileEncoding::Utf16Be => {
                let mut units = Vec::new();
                let mut saw_any = false;
                loop {
                    while self.utf16_buf.len().saturating_sub(self.utf16_pos) < 2 && !self.utf16_eof
                    {
                        if self.utf16_pos > 0 {
                            self.utf16_buf.drain(..self.utf16_pos);
                            self.utf16_pos = 0;
                        }
                        let mut tmp = [0u8; 8192];
                        let n = self.reader.read(&mut tmp).map_err(|e| {
                            ZqlError::bad_request(i18n::format_sql_file_read_utf16_failed(e))
                        })?;
                        if n == 0 {
                            self.utf16_eof = true;
                        } else {
                            self.raw_bytes_read += n as i64;
                            self.utf16_buf.extend_from_slice(&tmp[..n]);
                        }
                    }
                    let avail = self.utf16_buf.len().saturating_sub(self.utf16_pos);
                    let pair_bytes = avail & !1;
                    if pair_bytes == 0 {
                        break;
                    }
                    saw_any = true;
                    let end = self.utf16_pos + pair_bytes;
                    let mut found_lf = false;
                    while self.utf16_pos < end {
                        let b0 = self.utf16_buf[self.utf16_pos];
                        let b1 = self.utf16_buf[self.utf16_pos + 1];
                        self.utf16_pos += 2;
                        let unit = match self.encoding {
                            FileEncoding::Utf16Le => u16::from_le_bytes([b0, b1]),
                            FileEncoding::Utf16Be => u16::from_be_bytes([b0, b1]),
                            FileEncoding::Utf8 => unreachable!(),
                        };
                        if unit == b'\n' as u16 {
                            found_lf = true;
                            break;
                        }
                        if unit != b'\r' as u16 {
                            units.push(unit);
                        }
                    }
                    if self.utf16_pos >= 4096 && self.utf16_pos >= self.utf16_buf.len() / 2 {
                        self.utf16_buf.drain(..self.utf16_pos);
                        self.utf16_pos = 0;
                    }
                    if found_lf {
                        break;
                    }
                }
                if !saw_any {
                    return Ok(None);
                }
                Ok(Some(String::from_utf16_lossy(&units)))
            }
        }
    }

    fn raw_bytes_read(&self) -> i64 {
        self.raw_bytes_read
    }
}

/// Stateful streaming SQL statement splitter that never loads a multi-GB file into memory,
/// while faithfully handling single/double/backtick quotes, `--`/`#`/`/* ... */` comments,
/// PostgreSQL `$tag$...$tag$` blocks, Oracle/PLSQL `BEGIN ... END;` blocks, MySQL `DELIMITER`,
/// SQL Server `GO`, Oracle `/`, and trailing comments after `;`.
pub struct StreamingSqlFileReader {
    lines: DecodedLineReader,
    db_type: DbType,
    delimiter: String,
    current_line: i64,
    stmt_start_line: i64,
    buf: String,
    in_single: bool,
    in_double: bool,
    in_backtick: bool,
    in_bracket: bool,
    oracle_q_close: Option<char>,
    block_comment_depth: usize,
    dollar_tag: Option<String>,
    plsql_depth: usize,
    pending_end: bool,
    in_oracle_plsql: bool,
    oracle_plsql_after_semi: bool,
    pending: VecDeque<StreamedStatement>,
    eof: bool,
}

impl StreamingSqlFileReader {
    pub fn open(
        path: &Path,
        db_type: DbType,
        custom_delimiter: Option<&str>,
    ) -> ZqlResult<(Self, String)> {
        Self::open_inner(path, db_type, custom_delimiter, false)
    }

    /// Open a streaming SQL reader that computes the exact full-file SHA-256 digest in the same
    /// single sequential disk pass as statement scanning.
    pub(crate) fn open_with_checksum(
        path: &Path,
        db_type: DbType,
        custom_delimiter: Option<&str>,
    ) -> ZqlResult<(Self, String)> {
        Self::open_inner(path, db_type, custom_delimiter, true)
    }

    fn open_inner(
        path: &Path,
        db_type: DbType,
        custom_delimiter: Option<&str>,
        compute_sha256: bool,
    ) -> ZqlResult<(Self, String)> {
        let (lines, charset) = DecodedLineReader::open(path, compute_sha256)?;
        let default_delim = if db_type == DbType::SqlServer {
            "GO"
        } else {
            ";"
        };
        let delimiter = custom_delimiter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_delim)
            .to_string();
        Ok((
            Self {
                lines,
                db_type,
                delimiter,
                current_line: 0,
                stmt_start_line: 1,
                buf: String::new(),
                in_single: false,
                in_double: false,
                in_backtick: false,
                in_bracket: false,
                oracle_q_close: None,
                block_comment_depth: 0,
                dollar_tag: None,
                plsql_depth: 0,
                pending_end: false,
                in_oracle_plsql: false,
                oracle_plsql_after_semi: false,
                pending: VecDeque::new(),
                eof: false,
            },
            charset,
        ))
    }

    pub(crate) fn finish_sha256(&mut self) -> ZqlResult<Option<String>> {
        self.lines.finish_sha256()
    }

    pub fn next_statement(&mut self) -> ZqlResult<Option<StreamedStatement>> {
        loop {
            if let Some(stmt) = self.pending.pop_front() {
                return Ok(Some(stmt));
            }
            if self.eof {
                return Ok(None);
            }
            match self.lines.next_line()? {
                Some(line) => {
                    self.current_line += 1;
                    self.feed_line(&line);
                }
                None => {
                    self.eof = true;
                    self.flush_buffer();
                }
            }
        }
    }

    fn is_oracle_family(&self) -> bool {
        self.db_type.is_oracle_family()
    }

    fn supports_nested_block_comments(&self) -> bool {
        matches!(
            self.db_type,
            DbType::PostgreSql | DbType::SqlServer | DbType::ClickHouse
        )
    }

    fn at_top_level(&self) -> bool {
        !self.in_single
            && !self.in_double
            && !self.in_backtick
            && !self.in_bracket
            && self.oracle_q_close.is_none()
            && self.block_comment_depth == 0
            && self.dollar_tag.is_none()
    }

    fn resolve_pending_end(&mut self) {
        if self.pending_end {
            self.pending_end = false;
            self.plsql_depth = self.plsql_depth.saturating_sub(1);
        }
    }

    fn feed_line(&mut self, line: &str) {
        let trimmed = line.trim();

        // Handle top-level batch directives (`DELIMITER`, SQL Server `GO`, Oracle `/`)
        if self.at_top_level() {
            let trimmed_bytes = trimmed.as_bytes();
            if self.buf.trim().is_empty()
                && trimmed_bytes.len() >= 10
                && trimmed_bytes[..9].eq_ignore_ascii_case(b"DELIMITER")
                && trimmed_bytes[9].is_ascii_whitespace()
            {
                let new_delim = trimmed[9..].trim();
                if !new_delim.is_empty() {
                    self.delimiter = new_delim.to_string();
                    self.plsql_depth = 0;
                    self.pending_end = false;
                    self.in_oracle_plsql = false;
                    self.oracle_plsql_after_semi = false;
                }
                return;
            }
            if (self.db_type == DbType::SqlServer || self.delimiter.eq_ignore_ascii_case("GO"))
                && is_sqlserver_go_line(trimmed)
            {
                self.plsql_depth = 0;
                self.pending_end = false;
                self.in_oracle_plsql = false;
                self.oracle_plsql_after_semi = false;
                self.flush_buffer();
                return;
            }
            if (self.is_oracle_family() || self.delimiter == "/") && trimmed == "/" {
                self.plsql_depth = 0;
                self.pending_end = false;
                self.in_oracle_plsql = false;
                self.oracle_plsql_after_semi = false;
                self.flush_buffer();
                return;
            }
        }

        if self.buf.trim().is_empty() && !trimmed.is_empty() {
            self.stmt_start_line = self.current_line;
        }

        let bytes = line.as_bytes();
        let len = bytes.len();
        let nested_comments = self.supports_nested_block_comments();
        let mut i = 0usize;
        let mut word_buf = String::new();
        let mut word_preceded_by_dot = false;

        while i < len {
            let Some(ch) = line[i..].chars().next() else {
                break;
            };
            let ch_len = ch.len_utf8();

            if self.block_comment_depth > 0 {
                self.buf.push(ch);
                if nested_comments && ch == '/' && i + 1 < len && bytes[i + 1] == b'*' {
                    self.buf.push('*');
                    self.block_comment_depth += 1;
                    i += 2;
                    continue;
                }
                if ch == '*' && i + 1 < len && bytes[i + 1] == b'/' {
                    self.buf.push('/');
                    self.block_comment_depth -= 1;
                    i += 2;
                    continue;
                }
                i += ch_len;
                continue;
            }

            if let Some(close_ch) = self.oracle_q_close {
                self.buf.push(ch);
                if ch == close_ch && i + ch_len < len && bytes[i + ch_len] == b'\'' {
                    self.buf.push('\'');
                    self.oracle_q_close = None;
                    i += ch_len + 1;
                    continue;
                }
                i += ch_len;
                continue;
            }

            if let Some(tag) = self.dollar_tag.clone() {
                if line[i..].starts_with(&tag) {
                    self.buf.push_str(&tag);
                    self.dollar_tag = None;
                    i += tag.len();
                    continue;
                }
                self.buf.push(ch);
                i += ch_len;
                continue;
            }

            if self.in_single {
                self.buf.push(ch);
                if ch == '\\'
                    && matches!(
                        self.db_type,
                        DbType::MySql
                            | DbType::MariaDb
                            | DbType::OceanBaseMySql
                            | DbType::ClickHouse
                    )
                    && i + 1 < len
                    && let Some(next) = line[i + 1..].chars().next()
                {
                    self.buf.push(next);
                    i += 1 + next.len_utf8();
                    continue;
                }
                if ch == '\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        self.buf.push('\'');
                        i += 2;
                        continue;
                    }
                    self.in_single = false;
                }
                i += ch_len;
                continue;
            }

            if self.in_double {
                self.buf.push(ch);
                if ch == '"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        self.buf.push('"');
                        i += 2;
                        continue;
                    }
                    self.in_double = false;
                }
                i += ch_len;
                continue;
            }

            if self.in_backtick {
                self.buf.push(ch);
                if ch == '`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        self.buf.push('`');
                        i += 2;
                        continue;
                    }
                    self.in_backtick = false;
                }
                i += ch_len;
                continue;
            }

            if self.in_bracket {
                self.buf.push(ch);
                if ch == ']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        self.buf.push(']');
                        i += 2;
                        continue;
                    }
                    self.in_bracket = false;
                }
                i += ch_len;
                continue;
            }

            // Top-level comments (transparent to `pending_end` and `oracle_plsql_after_semi`)
            if ch == '-' && i + 1 < len && bytes[i + 1] == b'-' {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.buf.push_str(&line[i..]);
                break;
            }
            if ch == '#'
                && matches!(
                    self.db_type,
                    DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql
                )
            {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.buf.push_str(&line[i..]);
                break;
            }
            if ch == '/' && i + 1 < len && bytes[i + 1] == b'*' {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.buf.push_str("/*");
                self.block_comment_depth = 1;
                i += 2;
                continue;
            }

            // Oracle / OB-Oracle / Dameng alternative quoting `q'[...]'`, `Q'{...}'`, `nq'(...)'`
            if ch == '\''
                && self.is_oracle_family()
                && !word_preceded_by_dot
                && (word_buf.eq_ignore_ascii_case("q") || word_buf.eq_ignore_ascii_case("nq"))
                && let Some(delim_ch) = line[i + 1..].chars().next().filter(|c| !c.is_whitespace())
            {
                word_buf.clear();
                word_preceded_by_dot = false;
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.oracle_q_close = Some(oracle_q_close_delimiter(delim_ch));
                self.buf.push('\'');
                self.buf.push(delim_ch);
                i += 1 + delim_ch.len_utf8();
                continue;
            }

            // Quotes, SQL Server bracket identifiers, & PG/H2 dollar-quoting
            if ch == '\'' {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.in_single = true;
                self.buf.push(ch);
                i += ch_len;
                continue;
            }
            if ch == '"' {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.in_double = true;
                self.buf.push(ch);
                i += ch_len;
                continue;
            }
            if ch == '`' {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.in_backtick = true;
                self.buf.push(ch);
                i += ch_len;
                continue;
            }
            if ch == '[' && self.db_type == DbType::SqlServer {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.in_bracket = true;
                self.buf.push(ch);
                i += ch_len;
                continue;
            }
            if ch == '$'
                && matches!(self.db_type, DbType::PostgreSql | DbType::H2)
                && !(self.delimiter.starts_with('$') && line[i..].starts_with(&self.delimiter))
                && let Some(tag) = parse_dollar_tag(&line[i..])
            {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                self.resolve_pending_end();
                self.oracle_plsql_after_semi = false;
                self.buf.push_str(&tag);
                i += tag.len();
                self.dollar_tag = Some(tag);
                continue;
            }

            // Track standalone keywords for PL/SQL BEGIN/CASE ... END blocks
            if ch.is_ascii_alphanumeric() || ch == '_' {
                if word_buf.is_empty() {
                    word_preceded_by_dot = self.buf.trim_end().ends_with('.');
                }
                word_buf.push(ch);
            } else {
                self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
                if !ch.is_whitespace() {
                    self.resolve_pending_end();
                    if ch == ';'
                        && self.is_oracle_family()
                        && self.in_oracle_plsql
                        && self.delimiter == ";"
                    {
                        if self.plsql_depth == 0 {
                            self.oracle_plsql_after_semi = true;
                        }
                    } else {
                        self.oracle_plsql_after_semi = false;
                    }
                }
            }

            // Check statement delimiter (when outside PL/SQL block)
            if self.plsql_depth == 0
                && !self.in_oracle_plsql
                && !self.delimiter.eq_ignore_ascii_case("GO")
                && self.delimiter != "/"
                && line[i..].starts_with(&self.delimiter)
            {
                i += self.delimiter.len();
                self.flush_buffer();
                // Reset start line for any remaining statement on this same line
                if !line[i..].trim().is_empty() {
                    self.stmt_start_line = self.current_line;
                }
                continue;
            }

            self.buf.push(ch);
            i += ch_len;
        }

        self.flush_word_for_plsql(&mut word_buf, &mut word_preceded_by_dot);
        if !self.buf.is_empty() {
            self.buf.push('\n');
        }
    }

    fn flush_word_for_plsql(&mut self, word_buf: &mut String, word_preceded_by_dot: &mut bool) {
        if word_buf.is_empty() {
            return;
        }
        let preceded_by_dot = *word_preceded_by_dot;
        *word_preceded_by_dot = false;

        if self.is_oracle_family() || self.delimiter == ";" {
            // R-07: In Oracle family, if a completed PL/SQL unit omitted its standalone `/`
            // before a subsequent top-level `CREATE` statement, safely flush and reset `in_oracle_plsql`.
            if self.is_oracle_family()
                && self.in_oracle_plsql
                && self.oracle_plsql_after_semi
                && self.plsql_depth == 0
                && !self.pending_end
                && !preceded_by_dot
                && word_buf.eq_ignore_ascii_case("CREATE")
            {
                let keep_len = self.buf.len().saturating_sub(word_buf.len());
                self.buf.truncate(keep_len);
                self.flush_buffer();
                self.stmt_start_line = self.current_line;
                self.buf.push_str(word_buf);
                word_buf.clear();
                return;
            }

            self.oracle_plsql_after_semi = false;

            if preceded_by_dot {
                self.resolve_pending_end();
                word_buf.clear();
                return;
            }

            // R-06: Resolve deferred `END` before processing current word so `END IF`, `END LOOP`,
            // `END WHILE`, `END REPEAT` do not prematurely decrement `plsql_depth`, while `END CASE`
            // closes the `CASE` block once without re-opening it.
            if self.pending_end {
                self.pending_end = false;
                if word_buf.eq_ignore_ascii_case("IF")
                    || word_buf.eq_ignore_ascii_case("LOOP")
                    || word_buf.eq_ignore_ascii_case("WHILE")
                    || word_buf.eq_ignore_ascii_case("REPEAT")
                {
                    word_buf.clear();
                    return;
                }
                self.plsql_depth = self.plsql_depth.saturating_sub(1);
                if word_buf.eq_ignore_ascii_case("CASE") {
                    word_buf.clear();
                    return;
                }
            }

            let before_end = self.buf.len().saturating_sub(word_buf.len());
            let before_word = &self.buf[..before_end];

            if self.is_oracle_family()
                && !self.in_oracle_plsql
                && ((word_buf.eq_ignore_ascii_case("DECLARE")
                    && strip_leading_comments_and_ws(before_word).trim().is_empty())
                    || ((word_buf.eq_ignore_ascii_case("PROCEDURE")
                        || word_buf.eq_ignore_ascii_case("FUNCTION")
                        || word_buf.eq_ignore_ascii_case("TRIGGER")
                        || word_buf.eq_ignore_ascii_case("PACKAGE")
                        || word_buf.eq_ignore_ascii_case("TYPE"))
                        && before_starts_oracle_create_header(before_word)))
            {
                self.in_oracle_plsql = true;
            }

            if word_buf.eq_ignore_ascii_case("BEGIN") {
                // Only treat `BEGIN` inside CREATE PROCEDURE/FUNCTION/TRIGGER/EVENT or Oracle blocks
                // as PL/SQL; standalone `BEGIN;` transaction statements must still split normally.
                let stripped_before = strip_leading_comments_and_ws(before_word).trim();
                let is_tx_begin = stripped_before.is_empty() && !self.is_oracle_family();
                if !is_tx_begin
                    && (self.is_oracle_family() || has_non_oracle_routine_header(stripped_before))
                {
                    self.plsql_depth += 1;
                    if self.is_oracle_family() {
                        self.in_oracle_plsql = true;
                    }
                }
            } else if word_buf.eq_ignore_ascii_case("CASE") && self.plsql_depth > 0 {
                self.plsql_depth += 1;
            } else if word_buf.eq_ignore_ascii_case("END") && self.plsql_depth > 0 {
                self.pending_end = true;
            }
        }
        word_buf.clear();
    }

    fn flush_buffer(&mut self) {
        let trimmed = strip_leading_comments_and_ws(&self.buf).trim().to_string();
        self.buf.clear();
        self.plsql_depth = 0;
        self.pending_end = false;
        self.in_oracle_plsql = false;
        self.oracle_plsql_after_semi = false;
        if !trimmed.is_empty() {
            self.pending.push_back(StreamedStatement {
                sql: trimmed,
                start_line: self.stmt_start_line,
                end_line: self.current_line.max(self.stmt_start_line),
                processed_bytes: self.lines.raw_bytes_read(),
            });
        }
    }
}

fn oracle_q_close_delimiter(open: char) -> char {
    match open {
        '[' => ']',
        '(' => ')',
        '{' => '}',
        '<' => '>',
        other => other,
    }
}

fn is_sqlserver_go_line(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || !bytes[..2].eq_ignore_ascii_case(b"GO") {
        return false;
    }
    if bytes.len() == 2 {
        return true;
    }
    if !bytes[2].is_ascii_whitespace() {
        return false;
    }
    let rest = trimmed[2..].trim();
    rest.is_empty() || rest.starts_with("--")
}

fn before_starts_oracle_create_header(before_word: &str) -> bool {
    let cleaned = strip_leading_comments_and_ws(before_word);
    let words: Vec<String> = cleaned
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(8)
        .map(|w| w.to_ascii_uppercase())
        .collect();
    if words.first().map(String::as_str) != Some("CREATE") {
        return false;
    }
    !words.iter().any(|w| {
        matches!(
            w.as_str(),
            "TABLE" | "VIEW" | "INDEX" | "SEQUENCE" | "SYNONYM" | "USER" | "ROLE"
        )
    })
}

fn has_non_oracle_routine_header(before_word: &str) -> bool {
    let upper = before_word.to_ascii_uppercase();
    upper.contains("PROCEDURE")
        || upper.contains("FUNCTION")
        || upper.contains("TRIGGER")
        || upper.contains("EVENT")
        || upper.contains("DECLARE")
}

fn parse_dollar_tag(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    for (idx, &b) in bytes.iter().enumerate().skip(1) {
        if b == b'$' {
            return Some(s[..=idx].to_string());
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
    }
    None
}

fn strip_leading_comments_and_ws(s: &str) -> &str {
    let mut rest = s;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            match after.find('\n') {
                Some(nl) => rest = &after[nl + 1..],
                None => return "",
            }
        } else if let Some(after) = rest.strip_prefix("/*") {
            match after.find("*/") {
                Some(end) => rest = &after[end + 2..],
                None => return "",
            }
        } else {
            return rest;
        }
    }
}

/// Streaming large SQL file executor (line-by-line so multi-GB files never load fully into RAM)
/// plus Command Window background runner writing live `sql_command_log` entries.
pub struct SqlFileExecutionService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
}

impl SqlFileExecutionService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        coordinator: Arc<BackgroundTaskCoordinator>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects: Arc::new(DialectRegistry::default()),
            coordinator,
        }
    }

    pub fn with_dialects(mut self, dialects: Arc<DialectRegistry>) -> Self {
        self.dialects = dialects;
        self
    }

    /// Execute a previously staged `READY` `SqlFileExecutionRecord` (such as one produced by
    /// `DataTransferService::prepare_transfer`), claiming it atomically and reusing streaming
    /// execution, cancellation, progress, and concurrency gates.
    pub async fn execute_existing(
        &self,
        execution_id: i64,
        production_confirmation: Option<&str>,
        unscoped_mutation_confirmed: bool,
        actor: Option<&str>,
    ) -> ZqlResult<SqlFileExecutionRecord> {
        let mut rec = self.store.get_sql_file_execution(execution_id)?;
        let profile = self.store.get_connection(rec.connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            production_confirmation,
            &[],
            true,
        )?;
        let path_owned = PathBuf::from(&rec.file_path);
        let meta = tokio::fs::metadata(&path_owned).await.map_err(|e| {
            ZqlError::bad_request(i18n::format_sql_file_access_failed(&rec.file_path, e))
        })?;
        let file_size = meta.len() as i64;
        let tx_mode = parse_tx_mode(&rec.transaction_mode);
        let db_type = profile.db_type;
        let delim = rec.statement_delimiter.clone();
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                preflight_file_blocking(
                    &path_owned,
                    db_type,
                    delim.as_deref(),
                    tx_mode,
                    unscoped_mutation_confirmed,
                )
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("SQL file preflight task failed: {e}")))??;
        let eof_action = parse_eof_action(&rec.end_of_file_action);
        rec.started_at = Some(Utc::now().to_rfc3339());
        rec.status = "RUNNING".into();
        rec.phase = Some("EXECUTING".into());
        self.store.claim_sql_file_execution(&rec)?;
        let effective_actor = actor.unwrap_or(&rec.actor).to_string();
        self.run_claimed_file(
            rec,
            profile,
            file_size,
            None,
            tx_mode,
            eof_action,
            unscoped_mutation_confirmed,
            &effective_actor,
        )
        .await
    }

    /// Execute a large SQL file from disk via streaming chunk reader without holding the entire file in memory.
    pub async fn execute_file(
        &self,
        req: &SqlFileSubmitRequest,
    ) -> ZqlResult<SqlFileExecutionRecord> {
        let profile = self.store.get_connection(req.connection_id)?;
        ExecutionGuard::check_execution(
            &profile,
            StatementKind::Ddl,
            req.production_confirmation.as_deref(),
            &[],
            true,
        )?;

        let path_owned = PathBuf::from(&req.file_path);
        let meta = tokio::fs::metadata(&path_owned).await.map_err(|e| {
            ZqlError::bad_request(i18n::format_sql_file_access_failed(&req.file_path, e))
        })?;
        let file_size = meta.len() as i64;
        let db_type = profile.db_type;
        let delim = req.delimiter.clone();
        let tx_mode = req.transaction_mode;
        let unscoped_confirmed = req.unscoped_mutation_confirmed;
        let locale = zql_core::i18n::current_locale();
        let (checksum, charset) =
            tokio::task::spawn_blocking(move || -> ZqlResult<(String, String)> {
                zql_core::i18n::with_locale(locale, || {
                    // Single-pass streaming SHA-256 + charset detection + preflight scan.
                    preflight_file_with_checksum(
                        &path_owned,
                        db_type,
                        delim.as_deref(),
                        tx_mode,
                        unscoped_confirmed,
                    )
                })
            })
            .await
            .map_err(|e| ZqlError::internal(format!("SQL file preflight task failed: {e}")))??;

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let now = Utc::now().to_rfc3339();
        let initial = SqlFileExecutionRecord {
            id: 0,
            connection_id: profile.id,
            connection_name: profile.name.clone(),
            target_db_type: profile.db_type.code().into(),
            file_name: req.file_name.clone(),
            file_path: req.file_path.clone(),
            file_size,
            checksum_sha256: checksum,
            detected_charset: charset,
            statement_delimiter: req.delimiter.clone(),
            transaction_mode: format!("{:?}", req.transaction_mode).to_ascii_uppercase(),
            end_of_file_action: format!("{:?}", req.end_of_file_action).to_ascii_uppercase(),
            transaction_control_count: 0,
            opaque_count: 0,
            commit_count: 0,
            rollback_count: 0,
            last_commit_index: None,
            transaction_outcome: None,
            status: "RUNNING".into(),
            phase: Some("STREAMING".into()),
            processed_bytes: 0,
            statement_total: 0,
            statement_done: 0,
            failed_start_line: None,
            failed_end_line: None,
            failed_sql: None,
            compilation_errors: None,
            message: None,
            cancel_requested: false,
            actor: actor.into(),
            owner_agent_id: None,
            started_at: Some(now.clone()),
            finished_at: None,
            created_at: now,
        };
        let rec = self.store.create_sql_file_execution(&initial)?;
        self.run_claimed_file(
            rec,
            profile,
            file_size,
            req.schema_name.as_deref(),
            req.transaction_mode,
            req.end_of_file_action,
            req.unscoped_mutation_confirmed,
            actor,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_claimed_file(
        &self,
        mut rec: SqlFileExecutionRecord,
        profile: zql_core::ConnectionProfile,
        file_size: i64,
        schema_name: Option<&str>,
        transaction_mode: ScriptTransactionMode,
        end_of_file_action: ScriptEofAction,
        unscoped_mutation_confirmed: bool,
        actor: &str,
    ) -> ZqlResult<SqlFileExecutionRecord> {
        let op_id = format!("sqlfile:{}", rec.id);
        let op_guard = match self
            .coordinator
            .register_guarded(
                &op_id,
                OperationKind::SqlFile,
                Some(profile.id),
                &rec.file_name,
                file_size.max(1) as u64,
            )
            .await
        {
            Ok(g) => g,
            Err(err) => {
                rec.status = "FAILED".into();
                rec.phase = Some("FINISHED".into());
                rec.finished_at = Some(Utc::now().to_rfc3339());
                rec.message = Some(err.message.clone());
                let _ = self.store.update_sql_file_execution_checked(&rec);
                return Err(err);
            }
        };
        let cancel = op_guard.cancel_token();
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_FILE_START".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} file:{}", profile.id, rec.file_name)),
            detail: Some(format!("bytes={file_size}, mode={:?}", transaction_mode)),
            ..Default::default()
        });

        let path = Path::new(&rec.file_path).to_path_buf();
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let use_tx = transaction_mode == ScriptTransactionMode::Script;

        let setup_res: ZqlResult<(_, _, StreamingSqlFileReader)> = async {
            let (session, tunnel) = self.engine.pools.open_dedicated_for(&profile).await?;
            if let Some(ns) = schema_name.filter(|ns| !ns.is_empty()) {
                session.activate_namespace(ns).await?;
            }
            if use_tx {
                session.begin_transaction().await?;
            }
            let (stream_reader, _) = StreamingSqlFileReader::open(
                &path,
                profile.db_type,
                rec.statement_delimiter.as_deref(),
            )?;
            Ok((session, tunnel, stream_reader))
        }
        .await;

        let (session, _tunnel, mut stream_reader) = match setup_res {
            Ok(v) => v,
            Err(err) => {
                rec.status = "FAILED".into();
                rec.phase = Some("FINISHED".into());
                rec.finished_at = Some(Utc::now().to_rfc3339());
                rec.message = Some(err.message.clone());
                let _ = self.store.update_sql_file_execution_checked(&rec);
                op_guard.finish();
                let _ = self.store.append_audit_log(&NewAuditEvent {
                    actor: actor.into(),
                    action: "SQL_FILE_FAILED".into(),
                    connection_id: Some(profile.id),
                    target: Some(format!("connection:{} file:{}", profile.id, rec.file_name)),
                    detail: Some(format!(
                        "status=FAILED, phase=setup, errorCode={:?}",
                        err.code
                    )),
                    ..Default::default()
                });
                return Err(err);
            }
        };

        let mut processed_bytes: i64 = 0;
        let mut stmt_done: i64 = 0;
        let mut failed = false;
        let mut compile_errors_by_object: BTreeMap<
            (String, String, String),
            Vec<CompilationError>,
        > = BTreeMap::new();

        loop {
            let next_stmt = match stream_reader.next_statement() {
                Ok(opt) => opt,
                Err(err) => {
                    failed = true;
                    rec.message = Some(err.message);
                    break;
                }
            };
            let Some(stmt) = next_stmt else {
                break;
            };
            if cancel.is_cancelled() {
                rec.cancel_requested = true;
                break;
            }
            processed_bytes = stmt.processed_bytes;

            // Parse once and reuse across unscoped check, managed-TX policy, metrics, and Oracle DDL diagnostics.
            let parsed = SqlClassifier::parse_statement(&stmt.sql, profile.db_type);

            // Defense-in-depth check in case file was modified on disk after preflight scan
            if !unscoped_mutation_confirmed && is_unscoped_in_parsed(&parsed, profile.db_type) {
                failed = true;
                rec.failed_start_line = Some(stmt.start_line);
                rec.failed_end_line = Some(stmt.end_line);
                rec.failed_sql = Some(stmt.sql.chars().take(500).collect());
                rec.message = Some(CoordMsg::SqlFileUnscopedMutation.text().into());
                break;
            }

            let classified = &parsed.classified;
            let is_tx_ctrl = classified.detailed_kind == DetailedStatementKind::TransactionControl;
            let is_opaque = classified.detailed_kind == DetailedStatementKind::Other;
            if is_tx_ctrl {
                rec.transaction_control_count += 1;
            }
            if is_opaque {
                rec.opaque_count += 1;
            }

            let result = async {
                if use_tx {
                    zql_engine::sql::validate_managed_parsed(&parsed, profile.db_type)?;
                }
                if crate::statement_returns_rows(&stmt.sql, profile.db_type) {
                    session
                        .execute_query(&stmt.sql, &[], 1, 3600, cancel.clone())
                        .await
                        .map(|_| 0i64)
                } else {
                    session
                        .execute_update(&stmt.sql, &[], 3600, cancel.clone())
                        .await
                }
            }
            .await;
            if let Err(err) = result {
                failed = true;
                rec.failed_start_line = Some(stmt.start_line);
                rec.failed_end_line = Some(stmt.end_line);
                rec.failed_sql = Some(stmt.sql.chars().take(500).collect());
                rec.message = Some(err.message);
                break;
            }
            stmt_done += 1;

            if is_tx_ctrl && !use_tx {
                let lead = leading_sql_keyword(&stmt.sql);
                if lead == "COMMIT" {
                    rec.commit_count += 1;
                    rec.last_commit_index = Some(stmt_done);
                } else if lead == "ROLLBACK" && !is_rollback_to_savepoint(&stmt.sql) {
                    rec.rollback_count += 1;
                }
            }

            // Collect Oracle / OB-Oracle ALL_ERRORS compilation diagnostics after CREATE/ALTER DDL
            // keyed by (owner, name, type) so a clean recompile clears stale errors (R-21).
            if let Some(err_sql) = dialect.compilation_errors_sql()
                && let Some((key, errs)) =
                    collect_oracle_compilation_errors(&session, err_sql, &stmt.sql, classified)
                        .await
            {
                apply_compilation_errors_snapshot(&mut compile_errors_by_object, key, errs);
            }

            op_guard
                .update_progress(
                    Some("EXECUTING"),
                    processed_bytes.max(0) as u64,
                    Some(file_size.max(1) as u64),
                )
                .await;
            if stmt_done % 100 == 0 {
                rec.processed_bytes = processed_bytes.min(file_size);
                rec.statement_done = stmt_done;
                let _ = self.store.update_sql_file_execution_checked(&rec);
            }
        }

        if use_tx {
            if failed || cancel.is_cancelled() || end_of_file_action == ScriptEofAction::Rollback {
                if cancel.is_cancelled() {
                    rec.cancel_requested = true;
                }
                let _ = self.store.update_sql_file_phase(rec.id, "ROLLING_BACK");
                if let Err(err) = rollback_script(session.as_ref(), &mut rec).await {
                    failed = true;
                    rec.message = Some(err.message);
                }
            } else {
                // Atomically claim COMMITTING phase only if cancel_requested == 0 in SQLite.
                // Once committed (or ambiguous on COMMIT error), late cancellations MUST NOT
                // overwrite the real transaction outcome with `CANCELLED`.
                let entered_committing = self.store.mark_sql_file_execution_committing(rec.id)?;
                if !entered_committing {
                    rec.cancel_requested = true;
                    let _ = self.store.update_sql_file_phase(rec.id, "ROLLING_BACK");
                    if let Err(err) = rollback_script(session.as_ref(), &mut rec).await {
                        failed = true;
                        rec.message = Some(err.message);
                    }
                } else {
                    rec.phase = Some("COMMITTING".into());
                    op_guard
                        .update_progress(
                            Some("COMMITTING"),
                            processed_bytes.max(0) as u64,
                            Some(file_size.max(1) as u64),
                        )
                        .await;
                    match session.commit_transaction().await {
                        Ok(()) => {
                            rec.commit_count += 1;
                            rec.last_commit_index = Some(stmt_done);
                            rec.transaction_outcome = Some("COMMITTED".into());
                        }
                        Err(err) => {
                            failed = true;
                            let base = i18n::format_sql_file_commit_failed(&err.message);
                            rec.message = Some(
                                crate::i18n::backup_restore::format_sql_file_commit_unknown(&base),
                            );
                            rec.transaction_outcome = Some("COMMIT_UNKNOWN".into());
                        }
                    }
                }
            }
        }

        let collected_compile_errors: Vec<CompilationError> =
            compile_errors_by_object.into_values().flatten().collect();
        if !collected_compile_errors.is_empty() {
            rec.compilation_errors = serde_json::to_string(&collected_compile_errors).ok();
        } else {
            rec.compilation_errors = None;
        }
        rec.processed_bytes = processed_bytes.min(file_size);
        rec.statement_total = stmt_done + i64::from(failed);
        rec.statement_done = stmt_done;
        rec.cancel_requested = rec.cancel_requested || cancel.is_cancelled();
        let outcome = rec.transaction_outcome.as_deref();
        rec.status = if outcome == Some("COMMITTED") {
            "SUCCESS".into()
        } else if matches!(outcome, Some("COMMIT_UNKNOWN" | "COMMIT_FAILED")) {
            "UNKNOWN".into()
        } else if outcome == Some("ROLLBACK_FAILED") {
            "FAILED".into()
        } else if rec.cancel_requested {
            "CANCELLED".into()
        } else if failed {
            "FAILED".into()
        } else {
            "SUCCESS".into()
        };
        rec.phase = Some(
            if rec.status == "UNKNOWN" {
                "UNKNOWN"
            } else {
                "FINISHED"
            }
            .into(),
        );
        rec.finished_at = Some(Utc::now().to_rfc3339());
        if rec.message.is_none() && rec.status == "SUCCESS" {
            rec.message = Some(i18n::format_sql_file_executed_statements(stmt_done));
        }

        let updated = self.store.update_sql_file_execution_checked(&rec)?;
        if !updated {
            tracing::warn!(
                execution_id = rec.id,
                attempted_status = %rec.status,
                "sql_file_execution already left RUNNING before checked terminal update"
            );
            if let Ok(latest) = self.store.get_sql_file_execution(rec.id) {
                rec = latest;
            }
        }
        op_guard.finish();
        self.engine.metadata.invalidate_connection(profile.id).await;

        let audit_action = match rec.status.as_str() {
            "SUCCESS" => "SQL_FILE_SUCCESS",
            "CANCELLED" => "SQL_FILE_CANCELLED",
            _ => "SQL_FILE_FAILED",
        };
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: audit_action.into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} file:{}", profile.id, rec.file_name)),
            detail: Some(format!(
                "status={}, statementsDone={}, statementsTotal={}, outcome={}",
                rec.status,
                rec.statement_done,
                rec.statement_total,
                rec.transaction_outcome.as_deref().unwrap_or("NONE")
            )),
            ..Default::default()
        });

        Ok(rec)
    }

    /// Execute a Command Window script writing live `sql_command_log` lines with `STOP` / `CONTINUE` policy.
    pub async fn run_command_window(
        &self,
        req: &CommandWindowRequest,
    ) -> ZqlResult<CommandWindowView> {
        let profile = self.store.get_connection(req.connection_id)?;
        let spans = SqlSplitter::split(&req.script, profile.db_type, req.delimiter.as_deref());
        if spans.is_empty() {
            return Err(ZqlError::bad_request(
                CoordMsg::CommandWindowEmptyScript.text(),
            ));
        }

        let mut unscoped = Vec::new();
        let mut worst = StatementKind::Query;
        for sp in &spans {
            let c = SqlClassifier::classify(&sp.sql, profile.db_type);
            if c.kind != StatementKind::Query {
                worst = c.kind;
            }
            if c.is_unscoped_mutation {
                unscoped.push(sp.sql.clone());
            }
        }
        ExecutionGuard::check_execution(
            &profile,
            worst,
            req.production_confirmation.as_deref(),
            &unscoped,
            req.unscoped_mutation_confirmed,
        )?;

        let sql_dir = self.store.home().sql_files_dir();
        std::fs::create_dir_all(&sql_dir).ok();
        let file_path = sql_dir.join(format!("cmd_{}.sql", Uuid::new_v4()));
        std::fs::write(&file_path, req.script.as_bytes()).ok();

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let now = Utc::now().to_rfc3339();
        let mut rec = self
            .store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                id: 0,
                connection_id: profile.id,
                connection_name: profile.name.clone(),
                target_db_type: profile.db_type.code().into(),
                file_name: "command-window.sql".into(),
                file_path: file_path.display().to_string(),
                file_size: req.script.len() as i64,
                checksum_sha256: format!("{:x}", Sha256::digest(req.script.as_bytes())),
                detected_charset: "UTF-8".into(),
                statement_delimiter: req.delimiter.clone(),
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "COMMIT".into(),
                transaction_control_count: 0,
                opaque_count: 0,
                commit_count: 0,
                rollback_count: 0,
                last_commit_index: None,
                transaction_outcome: None,
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                processed_bytes: 0,
                statement_total: spans.len() as i64,
                statement_done: 0,
                failed_start_line: None,
                failed_end_line: None,
                failed_sql: None,
                compilation_errors: None,
                message: None,
                cancel_requested: false,
                actor: actor.into(),
                owner_agent_id: None,
                started_at: Some(now.clone()),
                finished_at: None,
                created_at: now,
            })?;

        let on_error = if req.on_error.eq_ignore_ascii_case("CONTINUE") {
            "CONTINUE"
        } else {
            "STOP"
        };
        let mut cmd_job = self.store.create_sql_command_job(rec.id, on_error)?;

        let op_id = format!("cmd:{}", rec.id);
        let op_guard = match self
            .coordinator
            .register_guarded(
                &op_id,
                OperationKind::CommandWindow,
                Some(profile.id),
                CoordMsg::CommandWindowTitle.text(),
                spans.len() as u64,
            )
            .await
        {
            Ok(g) => g,
            Err(err) => {
                rec.status = "FAILED".into();
                rec.phase = Some("FINISHED".into());
                rec.finished_at = Some(Utc::now().to_rfc3339());
                rec.message = Some(err.message.clone());
                let _ = self.store.update_sql_file_execution_checked(&rec);
                let _ = self.sync_sql_command_job(rec.id, 1, Some(0), 0);
                return Err(err);
            }
        };
        let cancel = op_guard.cancel_token();

        let opened = self
            .engine
            .pools
            .open_dedicated(profile.id)
            .await
            .and_then(|pair| self.engine.pools.ensure_current(&profile).map(|()| pair));
        let (session, _tunnel) = match opened {
            Ok(v) => v,
            Err(err) => {
                rec.status = "FAILED".into();
                rec.phase = Some("FINISHED".into());
                rec.finished_at = Some(Utc::now().to_rfc3339());
                rec.message = Some(err.message.clone());
                let _ = self.store.update_sql_file_execution_checked(&rec);
                let _ = self.sync_sql_command_job(rec.id, 1, Some(0), 0);
                op_guard.finish();
                return Err(err);
            }
        };
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let mut done = 0i64;
        let mut failed_count = 0i64;
        let mut compile_errors_by_object: BTreeMap<
            (String, String, String),
            Vec<CompilationError>,
        > = BTreeMap::new();

        struct PendingCmdLog {
            kind: &'static str,
            statement_index: Option<i64>,
            start_line: Option<i64>,
            end_line: Option<i64>,
            elapsed_ms: Option<i64>,
            text: String,
        }
        let mut pending_logs: Vec<PendingCmdLog> = Vec::with_capacity(16);
        let mut last_log_flush = Instant::now();
        let flush_logs = |store: &Store, job_id: i64, buf: &mut Vec<PendingCmdLog>| {
            if buf.is_empty() {
                return;
            }
            let refs: Vec<NewSqlCommandLog<'_>> = buf
                .iter()
                .map(|l| NewSqlCommandLog {
                    kind: l.kind,
                    statement_index: l.statement_index,
                    start_line: l.start_line,
                    end_line: l.end_line,
                    elapsed_ms: l.elapsed_ms,
                    text: &l.text,
                })
                .collect();
            let _ = store.append_sql_command_logs_batch(job_id, &refs);
            buf.clear();
        };

        for span in &spans {
            if cancel.is_cancelled() {
                rec.cancel_requested = true;
                pending_logs.push(PendingCmdLog {
                    kind: "WARN",
                    statement_index: Some(span.index as i64),
                    start_line: Some(span.start_line as i64),
                    end_line: Some(span.end_line as i64),
                    elapsed_ms: None,
                    text: CoordMsg::CommandWindowCancelled.text().to_string(),
                });
                flush_logs(&self.store, rec.id, &mut pending_logs);
                break;
            }
            let st = Instant::now();
            let res = if crate::statement_returns_rows(&span.sql, profile.db_type) {
                session
                    .execute_query(&span.sql, &[], 200, 300, cancel.clone())
                    .await
                    .map(|r| i18n::format_cmd_returned_rows(r.rows.len()))
            } else {
                session
                    .execute_update(&span.sql, &[], 300, cancel.clone())
                    .await
                    .map(i18n::format_cmd_affected_rows)
            };
            let ms = st.elapsed().as_millis() as i64;
            match res {
                Ok(msg) => {
                    done += 1;
                    pending_logs.push(PendingCmdLog {
                        kind: "OK",
                        statement_index: Some(span.index as i64),
                        start_line: Some(span.start_line as i64),
                        end_line: Some(span.end_line as i64),
                        elapsed_ms: Some(ms),
                        text: i18n::format_cmd_log_ok(
                            span.index + 1,
                            span.start_line,
                            span.end_line,
                            ms,
                            &msg,
                        ),
                    });
                    if let Some(err_sql) = dialect.compilation_errors_sql() {
                        let c = SqlClassifier::classify(&span.sql, profile.db_type);
                        if let Some((key, errs)) =
                            collect_oracle_compilation_errors(&session, err_sql, &span.sql, &c)
                                .await
                        {
                            for ce in &errs {
                                pending_logs.push(PendingCmdLog {
                                    kind: "WARN",
                                    statement_index: Some(span.index as i64),
                                    start_line: Some(span.start_line as i64),
                                    end_line: Some(span.end_line as i64),
                                    elapsed_ms: None,
                                    text: i18n::format_cmd_compile_error(
                                        ce.line,
                                        ce.position,
                                        &ce.text,
                                    ),
                                });
                            }
                            apply_compilation_errors_snapshot(
                                &mut compile_errors_by_object,
                                key,
                                errs,
                            );
                        }
                    }
                    if pending_logs.len() >= 16
                        || last_log_flush.elapsed() >= std::time::Duration::from_millis(50)
                    {
                        flush_logs(&self.store, rec.id, &mut pending_logs);
                        last_log_flush = Instant::now();
                    }
                }
                Err(err) => {
                    failed_count += 1;
                    if cmd_job.first_failed_index.is_none() {
                        cmd_job.first_failed_index = Some(span.index as i64);
                    }
                    pending_logs.push(PendingCmdLog {
                        kind: "ERROR",
                        statement_index: Some(span.index as i64),
                        start_line: Some(span.start_line as i64),
                        end_line: Some(span.end_line as i64),
                        elapsed_ms: Some(ms),
                        text: i18n::format_cmd_log_error(
                            span.index + 1,
                            span.start_line,
                            span.end_line,
                            &err.message,
                        ),
                    });
                    flush_logs(&self.store, rec.id, &mut pending_logs);
                    last_log_flush = Instant::now();
                    if on_error == "STOP" {
                        rec.failed_start_line = Some(span.start_line as i64);
                        rec.failed_end_line = Some(span.end_line as i64);
                        rec.failed_sql = Some(span.sql.clone());
                        rec.message = Some(err.message);
                        break;
                    }
                }
            }
            op_guard
                .update_progress(
                    Some("EXECUTING"),
                    (done + failed_count) as u64,
                    Some(spans.len() as u64),
                )
                .await;
        }
        flush_logs(&self.store, rec.id, &mut pending_logs);

        let collected_compile_errors: Vec<CompilationError> =
            compile_errors_by_object.into_values().flatten().collect();
        if !collected_compile_errors.is_empty() {
            rec.compilation_errors = serde_json::to_string(&collected_compile_errors).ok();
        } else {
            rec.compilation_errors = None;
        }
        cmd_job.failed_count = failed_count;
        rec.statement_done = done;
        rec.phase = Some("FINISHED".into());
        rec.status = if cancel.is_cancelled() {
            "CANCELLED".into()
        } else if failed_count > 0 {
            "FAILED".into()
        } else {
            "SUCCESS".into()
        };
        rec.finished_at = Some(Utc::now().to_rfc3339());
        let updated = self.store.update_sql_file_execution_checked(&rec)?;
        if !updated {
            tracing::warn!(
                execution_id = rec.id,
                attempted_status = %rec.status,
                "command window sql_file_execution already left RUNNING before checked terminal update"
            );
            if let Ok(latest) = self.store.get_sql_file_execution(rec.id) {
                rec = latest;
            }
        }
        let logs = self.store.list_sql_command_logs(rec.id, 0, 1000)?;
        cmd_job.log_count = logs.len() as i64;
        self.sync_sql_command_job(
            rec.id,
            cmd_job.failed_count,
            cmd_job.first_failed_index,
            cmd_job.log_count,
        )?;
        op_guard.finish();
        self.engine.metadata.invalidate_connection(profile.id).await;

        Ok(CommandWindowView {
            execution: rec,
            job: cmd_job,
            logs,
        })
    }

    fn sync_sql_command_job(
        &self,
        job_id: i64,
        failed_count: i64,
        first_failed_index: Option<i64>,
        log_count: i64,
    ) -> ZqlResult<()> {
        self.store.with_conn(|conn| {
            conn.execute(
                "UPDATE sql_command_job
                 SET failed_count = ?1,
                     first_failed_index = COALESCE(?2, first_failed_index),
                     log_count = MAX(log_count, ?3)
                 WHERE job_id = ?4",
                rusqlite::params![failed_count, first_failed_index, log_count, job_id],
            )
            .map_err(|e| ZqlError::internal(i18n::format_cmd_sync_status_failed(e)))?;
            Ok(())
        })
    }
}

fn parse_tx_mode(raw: &str) -> ScriptTransactionMode {
    match raw.trim().to_ascii_uppercase().as_str() {
        "SCRIPT" => ScriptTransactionMode::Script,
        _ => ScriptTransactionMode::Autocommit,
    }
}

fn parse_eof_action(raw: &str) -> ScriptEofAction {
    match raw.trim().to_ascii_uppercase().as_str() {
        "ROLLBACK" => ScriptEofAction::Rollback,
        _ => ScriptEofAction::Commit,
    }
}

/// 流式文件和后台脚本共用同一回滚结果，保留原始失败原因。
pub async fn rollback_script(
    session: &dyn DbSession,
    rec: &mut SqlFileExecutionRecord,
) -> ZqlResult<()> {
    if let Err(mut err) = session.rollback_transaction().await {
        rec.transaction_outcome = Some("ROLLBACK_FAILED".into());
        let cause = rec
            .message
            .as_deref()
            .unwrap_or(CoordMsg::ScriptRequestedRollback.text());
        err.message = i18n::format_tx_rollback_failed(cause, &err.message);
        return Err(err);
    }
    rec.rollback_count += 1;
    rec.transaction_outcome = Some("ROLLED_BACK".into());
    Ok(())
}

fn leading_sql_keyword(sql: &str) -> String {
    strip_leading_comments_and_ws(sql)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

fn is_rollback_to_savepoint(sql: &str) -> bool {
    let tokens: Vec<String> = strip_leading_comments_and_ws(sql)
        .split_whitespace()
        .take(4)
        .map(|s| s.to_ascii_uppercase())
        .collect();
    tokens.len() >= 3 && tokens[0] == "ROLLBACK" && (tokens[1] == "TO" || tokens[2] == "TO")
}

fn apply_compilation_errors_snapshot(
    map: &mut BTreeMap<(String, String, String), Vec<CompilationError>>,
    key: (String, String, String),
    errors: Vec<CompilationError>,
) {
    if errors.is_empty() {
        map.remove(&key);
    } else {
        map.insert(key, errors);
    }
}

/// Detect Oracle/OB-Oracle `CREATE/ALTER` object target (routine, trigger, package, type, view)
/// and query `ALL_ERRORS` for compilation diagnostics, keyed by `(owner, name, type)` so a
/// subsequent clean recompile removes stale errors from earlier statements in the same script.
async fn collect_oracle_compilation_errors(
    session: &Arc<dyn DbSession>,
    err_sql: &str,
    sql: &str,
    classified: &ClassifiedStatement,
) -> Option<((String, String, String), Vec<CompilationError>)> {
    let (schema, obj_name, obj_type) = extract_oracle_ddl_object_from_classified(sql, classified)?;
    let owner_upper = schema
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_default();
    let name_upper = obj_name.to_ascii_uppercase();
    let type_upper = obj_type.to_ascii_uppercase();
    let key = (owner_upper, name_upper.clone(), type_upper.clone());
    let params = [
        schema
            .map(|s| CellValue::from(s.to_ascii_uppercase()))
            .unwrap_or(CellValue::Null),
        CellValue::from(name_upper),
        CellValue::from(type_upper),
    ];
    let res = session
        .execute_query(err_sql, &params, 200, 10, CancellationToken::new())
        .await
        .ok()?;
    let errs = res
        .rows
        .into_iter()
        .filter_map(|r| {
            let line = match r.first()? {
                CellValue::Int(n) => *n as i32,
                CellValue::String(s) => s.parse().ok()?,
                _ => 0,
            };
            let position = match r.get(1) {
                Some(CellValue::Int(n)) => *n as i32,
                Some(CellValue::String(s)) => s.parse().unwrap_or(0),
                _ => 0,
            };
            let text = r.get(2)?.as_display_string();
            Some(CompilationError {
                line,
                position,
                text,
            })
        })
        .collect();
    Some((key, errs))
}

#[cfg(test)]
fn extract_oracle_ddl_object(
    sql: &str,
    db_type: DbType,
) -> Option<(Option<String>, String, String)> {
    let classified = SqlClassifier::classify(sql, db_type);
    extract_oracle_ddl_object_from_classified(sql, &classified)
}

fn extract_oracle_ddl_object_from_classified(
    sql: &str,
    classified: &ClassifiedStatement,
) -> Option<(Option<String>, String, String)> {
    if let Some(ref rh) = classified.routine_header {
        return Some((
            rh.schema_name.clone(),
            rh.object_name.clone(),
            rh.object_type.clone(),
        ));
    }
    let cleaned = strip_leading_comments_and_ws(sql);
    let tokens: Vec<&str> = cleaned
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|s| !s.is_empty())
        .take(10)
        .collect();
    if tokens.len() < 3 {
        return None;
    }
    if tokens[0].eq_ignore_ascii_case("CREATE") {
        let mut idx = 1;
        if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("OR"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| t.eq_ignore_ascii_case("REPLACE"))
        {
            idx += 2;
        }
        if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("FORCE") || t.eq_ignore_ascii_case("NOFORCE"))
        {
            idx += 1;
        }
        let kind = if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("MATERIALIZED"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| t.eq_ignore_ascii_case("VIEW"))
        {
            idx += 2;
            "MATERIALIZED VIEW"
        } else if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("VIEW"))
        {
            idx += 1;
            "VIEW"
        } else {
            return None;
        };
        let raw = tokens.get(idx)?;
        let unq = |s: &str| {
            s.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
                .to_string()
        };
        let (sch, name) = match raw.split_once('.') {
            Some((s, n)) => (Some(unq(s)), unq(n)),
            None => (None, unq(raw)),
        };
        return Some((sch, name, kind.into()));
    }
    None
}

pub fn compute_file_checksum_and_charset(path: &Path) -> ZqlResult<(String, String)> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_read_failed(e)))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut first = true;
    let mut charset = "UTF-8".to_string();
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| ZqlError::bad_request(i18n::format_sql_file_read_failed(e)))?;
        if n == 0 {
            break;
        }
        if first {
            first = false;
            if buf[..n].starts_with(&[0xEF, 0xBB, 0xBF]) {
                charset = "UTF-8-BOM".into();
            } else if buf[..n].starts_with(&[0xFF, 0xFE]) {
                charset = "UTF-16LE".into();
            } else if buf[..n].starts_with(&[0xFE, 0xFF]) {
                charset = "UTF-16BE".into();
            }
        }
        hasher.update(&buf[..n]);
    }
    Ok((format!("{:x}", hasher.finalize()), charset))
}

fn is_unscoped_in_parsed(parsed: &ParsedStatement, db_type: DbType) -> bool {
    if parsed.classified.is_unscoped_mutation {
        return true;
    }
    if db_type == DbType::SqlServer && parsed.ast.is_none() && parsed.sql.contains(';') {
        for sub in SqlSplitter::split(&parsed.sql, db_type, Some(";")) {
            if SqlClassifier::classify(&sub.sql, db_type).is_unscoped_mutation {
                return true;
            }
        }
    }
    false
}

fn preflight_file_blocking(
    path: &Path,
    db_type: DbType,
    delimiter: Option<&str>,
    mode: ScriptTransactionMode,
    unscoped_confirmed: bool,
) -> ZqlResult<()> {
    if unscoped_confirmed && mode != ScriptTransactionMode::Script {
        return Ok(());
    }
    let (mut preflight_reader, _) = StreamingSqlFileReader::open(path, db_type, delimiter)?;
    let mut unscoped = Vec::new();
    while let Some(stmt) = preflight_reader.next_statement()? {
        let parsed = SqlClassifier::parse_statement(&stmt.sql, db_type);
        if mode == ScriptTransactionMode::Script {
            zql_engine::sql::validate_managed_parsed(&parsed, db_type)?;
        }
        if !unscoped_confirmed && is_unscoped_in_parsed(&parsed, db_type) {
            if unscoped.len() < 20 {
                unscoped.push(stmt.sql.chars().take(500).collect());
            } else {
                break;
            }
        }
    }
    ExecutionGuard::check_unscoped_mutations(&unscoped, false)
}

fn preflight_file_with_checksum(
    path: &Path,
    db_type: DbType,
    delimiter: Option<&str>,
    mode: ScriptTransactionMode,
    unscoped_confirmed: bool,
) -> ZqlResult<(String, String)> {
    if unscoped_confirmed && mode != ScriptTransactionMode::Script {
        return compute_file_checksum_and_charset(path);
    }
    let (mut reader, charset) =
        StreamingSqlFileReader::open_with_checksum(path, db_type, delimiter)?;
    let mut unscoped = Vec::new();
    while let Some(stmt) = reader.next_statement()? {
        let parsed = SqlClassifier::parse_statement(&stmt.sql, db_type);
        if mode == ScriptTransactionMode::Script {
            zql_engine::sql::validate_managed_parsed(&parsed, db_type)?;
        }
        if !unscoped_confirmed && is_unscoped_in_parsed(&parsed, db_type) {
            if unscoped.len() < 20 {
                unscoped.push(stmt.sql.chars().take(500).collect());
            } else {
                break;
            }
        }
    }
    ExecutionGuard::check_unscoped_mutations(&unscoped, false)?;
    let checksum = reader.finish_sha256()?.unwrap_or_default();
    Ok((checksum, charset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_oracle_ddl_object_targets_for_all_errors() {
        let p = extract_oracle_ddl_object(
            "CREATE OR REPLACE PROCEDURE hr.calc_bonus(p_id NUMBER) AS BEGIN NULL; END;",
            DbType::Oracle,
        );
        assert_eq!(
            p,
            Some((Some("hr".into()), "calc_bonus".into(), "PROCEDURE".into()))
        );

        let pkg = extract_oracle_ddl_object(
            "CREATE OR REPLACE PACKAGE BODY \"SALES\".pkg_inv AS END;",
            DbType::OceanBaseOracle,
        );
        assert_eq!(
            pkg,
            Some((
                Some("SALES".into()),
                "pkg_inv".into(),
                "PACKAGE BODY".into()
            ))
        );

        let view = extract_oracle_ddl_object(
            "CREATE OR REPLACE FORCE VIEW hr.v_emp AS SELECT 1 FROM dual",
            DbType::Oracle,
        );
        assert_eq!(
            view,
            Some((Some("hr".into()), "v_emp".into(), "VIEW".into()))
        );

        let mv = extract_oracle_ddl_object(
            "CREATE MATERIALIZED VIEW mv_daily AS SELECT 1 FROM dual",
            DbType::Oracle,
        );
        assert_eq!(
            mv,
            Some((None, "mv_daily".into(), "MATERIALIZED VIEW".into()))
        );

        let alt = extract_oracle_ddl_object("ALTER FUNCTION hr.fn_tax COMPILE", DbType::Oracle);
        assert_eq!(
            alt,
            Some((Some("hr".into()), "fn_tax".into(), "FUNCTION".into()))
        );

        assert!(is_rollback_to_savepoint("ROLLBACK TO sp1"));
        assert!(is_rollback_to_savepoint("ROLLBACK WORK TO SAVEPOINT sp1"));
        assert!(!is_rollback_to_savepoint("ROLLBACK"));
    }

    #[test]
    fn utf16_cursor_reader_handles_large_multi_chunk_le_and_be_files() {
        let mut sql = String::new();
        for i in 0..600 {
            sql.push_str(&format!("SELECT {i} AS val;\r\n"));
        }
        // Test both UTF-16LE and UTF-16BE across multiple 8 KiB read boundaries
        for (bom, le) in [(&[0xFFu8, 0xFE][..], true), (&[0xFEu8, 0xFF][..], false)] {
            let mut bytes = Vec::with_capacity(2 + sql.len() * 2);
            bytes.extend_from_slice(bom);
            for u in sql.encode_utf16() {
                bytes.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            assert!(
                bytes.len() > 20_000,
                "fixture must span multiple 8 KiB chunks"
            );
            let tmp = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(tmp.path(), &bytes).unwrap();
            let (mut reader, charset) =
                StreamingSqlFileReader::open(tmp.path(), DbType::PostgreSql, None).unwrap();
            assert_eq!(charset, if le { "UTF-16LE" } else { "UTF-16BE" });
            let mut count = 0usize;
            while let Some(stmt) = reader.next_statement().unwrap() {
                assert_eq!(stmt.sql, format!("SELECT {count} AS val"));
                count += 1;
            }
            assert_eq!(count, 600);
        }
    }

    fn read_all_stmts(sql: &str, db_type: DbType, delimiter: Option<&str>) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sql");
        std::fs::write(&path, sql).unwrap();
        let (mut reader, _) = StreamingSqlFileReader::open(&path, db_type, delimiter).unwrap();
        let mut out = Vec::new();
        while let Some(stmt) = reader.next_statement().unwrap() {
            out.push(stmt.sql);
        }
        out
    }

    #[test]
    fn p2_10_utf16_le_and_be_cursor_reads_thousands_of_lines_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let mut text = String::new();
        for i in 0..1500 {
            text.push_str(&format!("INSERT INTO t VALUES ({i});\r\n"));
        }

        // UTF-16LE with BOM
        let le_path = dir.path().join("le.sql");
        let mut le_bytes = vec![0xFFu8, 0xFE];
        for u in text.encode_utf16() {
            le_bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&le_path, &le_bytes).unwrap();
        let (mut le_reader, le_cs) =
            StreamingSqlFileReader::open(&le_path, DbType::Sqlite, None).unwrap();
        assert_eq!(le_cs, "UTF-16LE");
        let mut le_count = 0usize;
        while le_reader.next_statement().unwrap().is_some() {
            le_count += 1;
        }
        assert_eq!(le_count, 1500);

        // UTF-16BE with BOM
        let be_path = dir.path().join("be.sql");
        let mut be_bytes = vec![0xFEu8, 0xFF];
        for u in text.encode_utf16() {
            be_bytes.extend_from_slice(&u.to_be_bytes());
        }
        std::fs::write(&be_path, &be_bytes).unwrap();
        let (mut be_reader, be_cs) =
            StreamingSqlFileReader::open(&be_path, DbType::Sqlite, None).unwrap();
        assert_eq!(be_cs, "UTF-16BE");
        let mut be_count = 0usize;
        while be_reader.next_statement().unwrap().is_some() {
            be_count += 1;
        }
        assert_eq!(be_count, 1500);
    }

    #[test]
    fn r08_sqlserver_defaults_to_go_batches_handles_brackets_and_nested_comments() {
        let tsql = r#"
CREATE PROCEDURE dbo.[proc; -- 'GO' a]]b]
AS
BEGIN
    /* outer /* nested */ still comment GO */
    SELECT [col; GO] FROM dbo.t1;
    UPDATE dbo.t1 SET v = 1 WHERE id = 1;
END;
GO -- end proc batch
SELECT 2;
GO
"#;
        let stmts = read_all_stmts(tsql, DbType::SqlServer, None);
        assert_eq!(
            stmts.len(),
            2,
            "expected 2 GO-delimited batches, got: {stmts:?}"
        );
        assert!(stmts[0].contains("CREATE PROCEDURE dbo.[proc; -- 'GO' a]]b]"));
        assert!(stmts[0].contains("UPDATE dbo.t1 SET v = 1 WHERE id = 1;"));
        assert_eq!(stmts[1], "SELECT 2;");
    }

    #[test]
    fn r06_mysql_compound_end_closers_and_standalone_begin_transactions() {
        let mysql = r#"
BEGIN;
INSERT INTO t VALUES (1);
COMMIT;
CREATE PROCEDURE p1(IN x INT)
BEGIN
  IF x > 0 THEN
    SELECT 1;
  END IF;
  WHILE x > 0 DO
    SET x = x - 1;
  END WHILE;
  REPEAT
    SET x = x + 1;
  UNTIL x >= 2
  END REPEAT;
  lbl: LOOP
    LEAVE lbl;
  END LOOP lbl;
  CASE x
    WHEN 1 THEN SELECT 'a';
    ELSE SELECT 'b';
  END CASE;
END;
SELECT 99;
"#;
        let stmts = read_all_stmts(mysql, DbType::MySql, None);
        assert_eq!(stmts.len(), 5, "got: {stmts:?}");
        assert_eq!(stmts[0], "BEGIN");
        assert_eq!(stmts[1], "INSERT INTO t VALUES (1)");
        assert_eq!(stmts[2], "COMMIT");
        assert!(stmts[3].starts_with("CREATE PROCEDURE p1"));
        assert!(stmts[3].contains("END IF;"));
        assert!(stmts[3].contains("END WHILE;"));
        assert!(stmts[3].contains("END REPEAT;"));
        assert!(stmts[3].contains("END LOOP lbl;"));
        assert!(stmts[3].contains("END CASE;"));
        assert_eq!(stmts[4], "SELECT 99");
    }

    #[test]
    fn r07_oracle_q_quotes_and_missing_slash_recovery_before_next_create() {
        let oracle = r#"
SELECT q'[hello; world]', Q'{a; b}', nq'(x;
y)' FROM dual;
CREATE OR REPLACE PROCEDURE hr.p1 AS
BEGIN
  IF 1 = 1 THEN
    NULL;
  END IF;
END p1;
CREATE TABLE hr.t_after (id NUMBER);
SELECT 2 FROM dual;
"#;
        let stmts = read_all_stmts(oracle, DbType::Oracle, None);
        assert_eq!(stmts.len(), 4, "got: {stmts:?}");
        assert!(stmts[0].contains("q'[hello; world]'"));
        assert!(stmts[0].contains("nq'(x;\ny)'"));
        assert!(stmts[1].starts_with("CREATE OR REPLACE PROCEDURE hr.p1"));
        assert!(stmts[1].ends_with("END p1;"));
        assert_eq!(stmts[2], "CREATE TABLE hr.t_after (id NUMBER)");
        assert_eq!(stmts[3], "SELECT 2 FROM dual");
    }

    #[test]
    fn r21_compilation_error_map_overwrites_and_clears_on_clean_recompile() {
        let mut map: BTreeMap<(String, String, String), Vec<CompilationError>> = BTreeMap::new();
        let key_p1 = ("HR".into(), "P1".into(), "PROCEDURE".into());
        let key_p2 = ("HR".into(), "P2".into(), "PROCEDURE".into());

        apply_compilation_errors_snapshot(
            &mut map,
            key_p1.clone(),
            vec![CompilationError {
                line: 3,
                position: 5,
                text: "PLS-00103: bad syntax".into(),
            }],
        );
        apply_compilation_errors_snapshot(
            &mut map,
            key_p2.clone(),
            vec![CompilationError {
                line: 1,
                position: 1,
                text: "PLS-00201: missing ident".into(),
            }],
        );
        assert_eq!(map.len(), 2);

        // Recompiling P1 cleanly clears its stale errors while keeping P2's errors intact
        apply_compilation_errors_snapshot(&mut map, key_p1.clone(), vec![]);
        assert!(!map.contains_key(&key_p1));
        assert_eq!(map.len(), 1);
        assert!(map.contains_key(&key_p2));
    }
}
