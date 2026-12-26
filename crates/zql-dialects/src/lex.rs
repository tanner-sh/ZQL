//! Shared dialect-aware lexical scanning helpers for `zql-dialects`.
//!
//! Centralizes handling of:
//! - Nested block comments (`/* /* */ */`) for PostgreSQL and SQL Server
//! - MySQL / MariaDB executable conditional comments (`/*!...*/`, `/*!50000 ... */`, `/*M!...*/`)
//! - PostgreSQL C-style escape strings (`E'...'` / `e'...'`)
//! - Oracle / OceanBase-Oracle / Dameng alternative quoting (`q'[...]'`, `Q'{...}'`, `nq'...'`)
//! - MySQL double-quoted strings with `\"` and `\\` escapes
//! - PostgreSQL / H2 dollar-quoted strings (`$$...$$`, `$tag$...$tag$`)
//! - SQL Server bracketed identifiers (`[...]` with `]]`)
//! - Trailing semicolon stripping and trailing line-comment newline guarding (`--`, `#`)

use crate::splitter::match_dollar_tag;
use std::borrow::Cow;
use zql_core::DbType;

#[inline]
pub(crate) fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
pub(crate) fn supports_nested_block_comments(db_type: DbType) -> bool {
    matches!(
        db_type,
        DbType::PostgreSql | DbType::SqlServer | DbType::ClickHouse
    )
}

/// Returns true if `bytes[start..]` begins a `--` single-line comment for `db_type`.
/// MySQL / MariaDB / OceanBase-MySQL require whitespace, control character, or EOF
/// immediately after `--`; otherwise `--1` is arithmetic unary negation `-(-1)`.
#[inline]
pub(crate) fn is_dash_line_comment(bytes: &[u8], start: usize, db_type: DbType) -> bool {
    if start + 1 >= bytes.len() || bytes[start] != b'-' || bytes[start + 1] != b'-' {
        return false;
    }
    if db_type.is_mysql_compatible() {
        start + 2 >= bytes.len()
            || bytes[start + 2].is_ascii_whitespace()
            || bytes[start + 2].is_ascii_control()
    } else {
        true
    }
}

#[inline]
pub(crate) fn utf8_char_len(sql: &str, i: usize) -> usize {
    sql[i..].chars().next().map_or(1, char::len_utf8)
}

/// If `bytes[start..]` starts a MySQL / MariaDB executable conditional comment
/// (`/*!...` / `/*!50000...`, or MariaDB `/*M!...` / `/*M!100000...`), returns the byte offset
/// immediately after the opening directive (`/*![digits]` or `/*M![digits]`).
pub(crate) fn match_mysql_conditional_comment_open(
    bytes: &[u8],
    start: usize,
    db_type: DbType,
) -> Option<usize> {
    if !db_type.is_mysql_compatible() {
        return None;
    }
    let len = bytes.len();
    if start + 2 >= len || bytes[start] != b'/' || bytes[start + 1] != b'*' {
        return None;
    }
    let mut pos = if bytes[start + 2] == b'!' {
        start + 3
    } else if db_type == DbType::MariaDb
        && start + 3 < len
        && matches!(bytes[start + 2], b'M' | b'm')
        && bytes[start + 3] == b'!'
    {
        start + 4
    } else {
        return None;
    };
    while pos < len && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    Some(pos)
}

/// Scan a block comment starting at `start` (`/*`). When `nested` is true (PostgreSQL / SQL Server),
/// tracks nested `/* ... */` depth. Returns `(end_offset, was_closed)`.
pub(crate) fn scan_block_comment(sql: &str, start: usize, nested: bool) -> (usize, bool) {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = start + 2;
    let mut depth = 1usize;
    while i < len {
        if nested && i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return (i, true);
            }
        } else {
            i += utf8_char_len(sql, i);
        }
    }
    (len, false)
}

/// Scan a single-quoted string starting at `start` (`'`). Returns `(end_offset, was_closed)`.
pub(crate) fn scan_single_quoted_string(
    sql: &str,
    start: usize,
    backslash_escapes: bool,
) -> (usize, bool) {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = start + 1;
    while i < len {
        if backslash_escapes && bytes[i] == b'\\' && i + 1 < len {
            i += 1 + utf8_char_len(sql, i + 1);
            continue;
        }
        if bytes[i] == b'\'' {
            if i + 1 < len && bytes[i + 1] == b'\'' {
                i += 2;
                continue;
            }
            return (i + 1, true);
        }
        i += utf8_char_len(sql, i);
    }
    (len, false)
}

/// Scan a PostgreSQL C-style escape string `E'...'` / `e'...'` starting at `start`.
/// Returns `Some((end_offset, was_closed))` when `start` begins such a literal.
pub(crate) fn scan_pg_escape_string(sql: &str, start: usize) -> Option<(usize, bool)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start + 1 >= len
        || !matches!(bytes[start], b'E' | b'e')
        || bytes[start + 1] != b'\''
        || (start > 0 && is_ident_continue(bytes[start - 1]))
    {
        return None;
    }
    Some(scan_single_quoted_string(sql, start + 1, true))
}

/// Scan an Oracle / OceanBase-Oracle / Dameng alternative quoting literal:
/// `q'<delim>...<close_delim>'`, `Q'...'`, `nq'...'`, `NQ'...'`.
/// Supports paired delimiters `[]`, `()`, `{}`, `<>` and any single non-whitespace delimiter.
/// Returns `Some((end_offset, was_closed))` when `start` begins such a literal.
pub(crate) fn scan_oracle_q_string(sql: &str, start: usize) -> Option<(usize, bool)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start > 0 && is_ident_continue(bytes[start - 1]) {
        return None;
    }
    let delim_pos = if matches!(bytes[start], b'q' | b'Q')
        && start + 2 < len
        && bytes[start + 1] == b'\''
    {
        start + 2
    } else if matches!(bytes[start], b'n' | b'N')
        && start + 3 < len
        && matches!(bytes[start + 1], b'q' | b'Q')
        && bytes[start + 2] == b'\''
    {
        start + 3
    } else {
        return None;
    };

    let open_ch = sql[delim_pos..].chars().next()?;
    if open_ch.is_ascii_whitespace() {
        return None;
    }
    let close_ch = match open_ch {
        '[' => ']',
        '(' => ')',
        '{' => '}',
        '<' => '>',
        other => other,
    };

    let mut i = delim_pos + open_ch.len_utf8();
    while i < len {
        let ch = sql[i..].chars().next()?;
        let next = i + ch.len_utf8();
        if ch == close_ch && next < len && bytes[next] == b'\'' {
            return Some((next + 1, true));
        }
        i = next;
    }
    Some((len, false))
}

/// Scan a double-quoted or backtick-quoted string/identifier starting at `start`.
/// When `backslash_escapes` is true (MySQL double-quoted strings), skips `\"` and `\\`.
pub(crate) fn scan_quoted_ident_or_str(
    sql: &str,
    start: usize,
    quote: u8,
    backslash_escapes: bool,
) -> (usize, bool) {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = start + 1;
    while i < len {
        if backslash_escapes && bytes[i] == b'\\' && i + 1 < len {
            i += 1 + utf8_char_len(sql, i + 1);
            continue;
        }
        if bytes[i] == quote {
            if i + 1 < len && bytes[i + 1] == quote {
                i += 2;
                continue;
            }
            return (i + 1, true);
        }
        i += utf8_char_len(sql, i);
    }
    (len, false)
}

/// Scan a SQL Server bracketed identifier `[...]` (supporting `]]` escape) starting at `start`.
pub(crate) fn scan_bracket_ident(sql: &str, start: usize) -> (usize, bool) {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = start + 1;
    while i < len {
        if bytes[i] == b']' {
            if i + 1 < len && bytes[i + 1] == b']' {
                i += 2;
                continue;
            }
            return (i + 1, true);
        }
        i += utf8_char_len(sql, i);
    }
    (len, false)
}

/// Scan a PostgreSQL / H2 dollar-quoted string (`$$...$$`, `$tag$...$tag$`) starting at `start`.
pub(crate) fn scan_dollar_quoted_string(sql: &str, start: usize) -> Option<(usize, bool)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let tag_end = match_dollar_tag(bytes, start)?;
    let tag = &bytes[start..=tag_end];
    let mut i = tag_end + 1;
    while i + tag.len() <= len {
        if &bytes[i..i + tag.len()] == tag {
            return Some((i + tag.len(), true));
        }
        i += 1;
    }
    Some((len, false))
}

/// For MySQL / MariaDB / OceanBase-MySQL, replace executable conditional comment wrappers
/// (`/*![digits]` ... `*/`, and MariaDB `/*M![digits]` ... `*/`) with ASCII spaces while
/// respecting strings, quoted identifiers, and non-conditional comments so both AST parsing
/// and lexical classification inspect the executable SQL inside them.
pub(crate) fn unwrap_mysql_conditional_comments(sql: &str, db_type: DbType) -> Cow<'_, str> {
    if !db_type.is_mysql_compatible() {
        return Cow::Borrowed(sql);
    }
    let has_marker = sql.contains("/*!")
        || (db_type == DbType::MariaDb && (sql.contains("/*M!") || sql.contains("/*m!")));
    if !has_marker {
        return Cow::Borrowed(sql);
    }

    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = bytes.to_vec();
    let mut changed = false;
    let mut cond_depth = 0usize;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        // Line comments (`--` with MySQL whitespace rule, and `#`)
        if is_dash_line_comment(bytes, i, db_type) || b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Conditional comment opening `/*![digits]` or MariaDB `/*M![digits]`
        if let Some(open_end) = match_mysql_conditional_comment_open(bytes, i, db_type) {
            out[i..open_end].fill(b' ');
            changed = true;
            cond_depth += 1;
            i = open_end;
            continue;
        }
        // Closing `*/` of an active conditional comment
        if cond_depth > 0 && b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
            out[i] = b' ';
            out[i + 1] = b' ';
            changed = true;
            cond_depth -= 1;
            i += 2;
            continue;
        }
        // Regular block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = scan_block_comment(sql, i, false);
            i = end;
            continue;
        }
        // Single-quoted string literal (MySQL backslash escape)
        if b == b'\'' {
            let (end, _) = scan_single_quoted_string(sql, i, true);
            i = end;
            continue;
        }
        // Double-quoted string/identifier (MySQL supports `\"`)
        if b == b'"' {
            let (end, _) = scan_quoted_ident_or_str(sql, i, b'"', true);
            i = end;
            continue;
        }
        // Backtick identifier
        if b == b'`' {
            let (end, _) = scan_quoted_ident_or_str(sql, i, b'`', false);
            i = end;
            continue;
        }
        i += utf8_char_len(sql, i);
    }

    if !changed {
        return Cow::Borrowed(sql);
    }
    Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| sql.to_string()))
}

/// Prepare a SQL query so trailing clauses (`LIMIT`, `OFFSET`, `ORDER BY`, or closing `)`)
/// can be safely appended:
/// 1. Strips trailing top-level `;` (even when followed by whitespace or comments).
/// 2. Appends `\n` if the query ends inside a `--` or (MySQL) `#` line comment so appended
///    SQL is never swallowed by the comment.
pub(crate) fn prepare_appendable_sql(sql: &str, db_type: DbType) -> String {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_mysql_compatible();
    let backslash_escapes_single = is_mysql_family || db_type == DbType::ClickHouse;
    let nested_comments = supports_nested_block_comments(db_type);
    let supports_dollar = matches!(db_type, DbType::PostgreSql | DbType::H2);
    let is_sqlserver = db_type == DbType::SqlServer;
    let is_oracle_family = db_type.is_oracle_family();
    let is_pg = db_type == DbType::PostgreSql;

    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut cond_depth = 0usize;
    let mut trailing_semis: Vec<usize> = Vec::new();
    let mut ends_with_line_comment = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                ends_with_line_comment = false;
            }
            i += 1;
            continue;
        }
        // `--` line comment (enforces MySQL trailing whitespace/control/EOF rule)
        if is_dash_line_comment(bytes, i, db_type) {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i == len {
                ends_with_line_comment = true;
            }
            continue;
        }
        // MySQL `#` line comment
        if is_mysql_family && b == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i == len {
                ends_with_line_comment = true;
            }
            continue;
        }
        // MySQL conditional comment opening
        if let Some(open_end) = match_mysql_conditional_comment_open(bytes, i, db_type) {
            ends_with_line_comment = false;
            trailing_semis.clear();
            cond_depth += 1;
            i = open_end;
            continue;
        }
        // Closing `*/` of conditional comment
        if cond_depth > 0 && b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
            ends_with_line_comment = false;
            trailing_semis.clear();
            cond_depth -= 1;
            i += 2;
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = scan_block_comment(trimmed, i, nested_comments);
            ends_with_line_comment = false;
            i = end;
            continue;
        }

        // Real token
        ends_with_line_comment = false;
        if b == b';' && paren_depth == 0 && cond_depth == 0 {
            trailing_semis.push(i);
            i += 1;
            continue;
        }
        trailing_semis.clear();

        if is_pg
            && let Some((end, _)) = scan_pg_escape_string(trimmed, i)
        {
            i = end;
            continue;
        }
        if is_oracle_family
            && let Some((end, _)) = scan_oracle_q_string(trimmed, i)
        {
            i = end;
            continue;
        }
        if b == b'\'' {
            let (end, _) = scan_single_quoted_string(trimmed, i, backslash_escapes_single);
            i = end;
            continue;
        }
        if b == b'"' {
            let (end, _) = scan_quoted_ident_or_str(trimmed, i, b'"', is_mysql_family);
            i = end;
            continue;
        }
        if b == b'`' {
            let (end, _) = scan_quoted_ident_or_str(trimmed, i, b'`', false);
            i = end;
            continue;
        }
        if is_sqlserver && b == b'[' {
            let (end, _) = scan_bracket_ident(trimmed, i);
            i = end;
            continue;
        }
        if supports_dollar
            && b == b'$'
            && let Some((end, _)) = scan_dollar_quoted_string(trimmed, i)
        {
            i = end;
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        i += utf8_char_len(trimmed, i);
    }

    if !trailing_semis.is_empty() {
        let mut buf = String::with_capacity(trimmed.len());
        let mut cursor = 0usize;
        for pos in trailing_semis {
            buf.push_str(&trimmed[cursor..pos]);
            cursor = pos + 1;
        }
        buf.push_str(&trimmed[cursor..]);
        let stripped = buf.trim_end();
        // Re-scan once after stripping trailing `;` because removing a semicolon on the next
        // line (`SELECT 1 -- comment\n;`) can expose an immediately preceding line comment.
        return prepare_appendable_sql(stripped, db_type);
    }

    let mut out = trimmed.to_string();
    if ends_with_line_comment && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_appendable_sql_handles_semicolons_and_exposed_line_comments() {
        assert_eq!(
            prepare_appendable_sql("SELECT 1 -- trailing\n;", DbType::PostgreSql),
            "SELECT 1 -- trailing\n"
        );
        assert_eq!(
            prepare_appendable_sql("SELECT 1; -- trailing", DbType::PostgreSql),
            "SELECT 1 -- trailing\n"
        );
        assert_eq!(
            prepare_appendable_sql("SELECT 1 # mysql comment\n;", DbType::MySql),
            "SELECT 1 # mysql comment\n"
        );
        assert_eq!(
            prepare_appendable_sql("SELECT 'a;b' FROM t;  ", DbType::Sqlite),
            "SELECT 'a;b' FROM t"
        );
        // MySQL `--1` is arithmetic, NOT a line comment; `-- comment` and trailing `--` ARE comments
        assert!(!is_dash_line_comment(b"--1", 0, DbType::MySql));
        assert!(!is_dash_line_comment(b"--1", 0, DbType::MariaDb));
        assert!(is_dash_line_comment(b"-- 1", 0, DbType::MySql));
        assert!(is_dash_line_comment(b"--\t1", 0, DbType::MySql));
        assert!(is_dash_line_comment(b"--", 0, DbType::MySql));
        assert!(is_dash_line_comment(b"--1", 0, DbType::PostgreSql));
        assert_eq!(
            prepare_appendable_sql("SELECT 1--1;", DbType::MySql),
            "SELECT 1--1"
        );
    }
}
