use zql_core::DbType;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlStatementSpan {
    pub index: usize,
    pub sql: String,
    pub start_offset: usize,
    pub end_offset: usize,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

/// Dialect-aware SQL script splitter supporting:
/// - `;` default delimiter
/// - MySQL `DELIMITER <token>` directive
/// - SQL Server standalone `GO` batch separator
/// - Oracle / Dameng PL/SQL `/` standalone line terminator & `BEGIN..END` blocks
/// - Single-quoted strings, double-quoted / backtick / bracket identifiers
/// - PostgreSQL dollar-quoted strings (`$$...$$`, `$tag$...$tag$`)
/// - `--`, `#` (MySQL), and `/* ... */` comments
pub struct SqlSplitter;

impl SqlSplitter {
    pub fn split(sql: &str, db_type: DbType, custom_delimiter: Option<&str>) -> Vec<SqlStatementSpan> {
        Self::split_inner(sql, db_type, custom_delimiter, false)
    }

    /// Split SQL into individual statements for safety classification.
    /// Unlike `split`, SQL Server batches are also split on top-level `;` (in addition to `GO`)
    /// while still respecting strings, comments, and `[...]` identifiers.
    pub fn split_for_classification(sql: &str, db_type: DbType) -> Vec<SqlStatementSpan> {
        Self::split_inner(sql, db_type, None, true)
    }

    fn split_inner(
        sql: &str,
        db_type: DbType,
        custom_delimiter: Option<&str>,
        split_sqlserver_semicolons: bool,
    ) -> Vec<SqlStatementSpan> {
        let mut out = Vec::new();
        let bytes = sql.as_bytes();
        let len = bytes.len();

        let mut delimiter = custom_delimiter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(";")
            .to_string();

        let is_sqlserver = db_type == DbType::SqlServer && custom_delimiter.is_none();
        let is_oracle_family = db_type.is_oracle_family() && custom_delimiter.is_none();
        let is_sqlite = db_type == DbType::Sqlite && custom_delimiter.is_none();
        let is_mysql_family = db_type.is_mysql_compatible();
        let backslash_escapes_quote = is_mysql_family || db_type == DbType::ClickHouse;
        let supports_dollar_quote = matches!(db_type, DbType::PostgreSql | DbType::H2);

        let line_starts = compute_line_starts(sql);

        let mut stmt_start: Option<usize> = None;
        let mut last_non_ws_end: usize = 0;
        let mut i: usize = 0;
        let mut in_plsql_block = false;
        let mut plsql_checked = false;
        let mut is_sqlite_trigger = false;
        let mut sqlite_trigger_checked = false;
        let mut sqlite_block_depth: usize = 0;

        let push_stmt = |out: &mut Vec<SqlStatementSpan>, start: usize, end: usize| {
            let trimmed = sql[start..end].trim();
            if trimmed.is_empty() {
                return;
            }
            // Compute exact trimmed byte bounds
            let lead = sql[start..end].find(|c: char| !c.is_whitespace()).unwrap_or(0);
            let s_off = start + lead;
            let e_off = s_off + trimmed.len();
            let (sl, sc) = offset_to_line_col(&line_starts, s_off);
            let (el, ec) = offset_to_line_col(&line_starts, e_off.saturating_sub(1).max(s_off));
            let idx = out.len();
            out.push(SqlStatementSpan {
                index: idx,
                sql: trimmed.to_string(),
                start_offset: s_off,
                end_offset: e_off,
                start_line: sl,
                start_col: sc,
                end_line: el,
                end_col: ec,
            });
        };

        while i < len {
            let at_line_start = i == 0 || bytes[i - 1] == b'\n';

            // 1. Standalone line directives when not inside strings/comments
            if at_line_start {
                let line_end = find_line_end(bytes, i);
                let line_trimmed = sql[i..line_end].trim();

                // MySQL `DELIMITER <tok>`
                if is_mysql_family && starts_with_ignore_ascii_case(line_trimmed, "DELIMITER") {
                    let rest = line_trimmed["DELIMITER".len()..].trim();
                    if !rest.is_empty() && line_trimmed.as_bytes().get(9).is_some_and(|b| b.is_ascii_whitespace()) {
                        if let Some(st) = stmt_start.take() {
                            push_stmt(&mut out, st, last_non_ws_end);
                        }
                        delimiter = rest.to_string();
                        in_plsql_block = false;
                        plsql_checked = false;
                        i = advance_past_newline(bytes, line_end);
                        continue;
                    }
                }

                // SQL Server standalone `GO`
                if is_sqlserver && line_trimmed.eq_ignore_ascii_case("GO") {
                    if let Some(st) = stmt_start.take() {
                        push_stmt(&mut out, st, last_non_ws_end);
                    }
                    in_plsql_block = false;
                    plsql_checked = false;
                    i = advance_past_newline(bytes, line_end);
                    continue;
                }

                // Oracle standalone `/`
                if is_oracle_family && line_trimmed == "/" {
                    if let Some(st) = stmt_start.take() {
                        push_stmt(&mut out, st, last_non_ws_end);
                    }
                    in_plsql_block = false;
                    plsql_checked = false;
                    i = advance_past_newline(bytes, line_end);
                    continue;
                }
            }

            let b = bytes[i];

            // Whitespace
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }

            // Line comment `--`
            if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                i = find_line_end(bytes, i + 2);
                continue;
            }
            // MySQL `#` line comment
            if is_mysql_family && b == b'#' {
                i = find_line_end(bytes, i + 1);
                continue;
            }
            // Block comment `/* ... */`
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                i += 2;
                let mut closed = false;
                while i + 1 < len {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    i = len;
                }
                continue;
            }

            // Mark start of active statement
            if stmt_start.is_none() {
                stmt_start = Some(i);
                plsql_checked = false;
                in_plsql_block = false;
                sqlite_trigger_checked = false;
                is_sqlite_trigger = false;
                sqlite_block_depth = 0;
            }

            // Detect Oracle/Dameng PL/SQL block header once per statement
            if is_oracle_family && !plsql_checked {
                plsql_checked = true;
                let head = &sql[stmt_start.unwrap()..];
                in_plsql_block = looks_like_plsql_block(head);
            }

            // Detect SQLite CREATE [TEMP|TEMPORARY] TRIGGER statement once per statement
            if is_sqlite && !sqlite_trigger_checked {
                sqlite_trigger_checked = true;
                let head = &sql[stmt_start.unwrap()..];
                is_sqlite_trigger = looks_like_sqlite_trigger(head);
            }

            // Single-quoted string literal
            if b == b'\'' {
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && backslash_escapes_quote && i + 1 < len {
                        let next_len = sql[i + 1..].chars().next().map_or(0, char::len_utf8);
                        i += 1 + next_len;
                        continue;
                    }
                    if bytes[i] == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
                last_non_ws_end = i;
                continue;
            }

            // Double-quoted or backtick identifier
            if b == b'"' || b == b'`' {
                let quote = b;
                i += 1;
                while i < len {
                    if bytes[i] == quote {
                        if i + 1 < len && bytes[i + 1] == quote {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
                last_non_ws_end = i;
                continue;
            }

            // SQL Server bracket identifier `[...]`
            if is_sqlserver && b == b'[' {
                i += 1;
                while i < len {
                    if bytes[i] == b']' {
                        if i + 1 < len && bytes[i + 1] == b']' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
                last_non_ws_end = i;
                continue;
            }

            // PostgreSQL / H2 dollar-quoted string `$tag$...$tag$`
            if supports_dollar_quote
                && b == b'$'
                && let Some(tag_end) = match_dollar_tag(bytes, i)
            {
                let tag = &bytes[i..=tag_end];
                i = tag_end + 1;
                let mut found_end = None;
                while i + tag.len() <= len {
                    if &bytes[i..i + tag.len()] == tag {
                        found_end = Some(i + tag.len());
                        break;
                    }
                    i += 1;
                }
                i = found_end.unwrap_or(len);
                last_non_ws_end = i;
                continue;
            }

            // Track BEGIN / CASE ... END nesting inside SQLite CREATE TRIGGER statements
            if is_sqlite && is_sqlite_trigger && delimiter == ";" && (b.is_ascii_alphabetic() || b == b'_') {
                let word_start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &sql[word_start..i];
                if word.eq_ignore_ascii_case("BEGIN")
                    || (sqlite_block_depth > 0 && word.eq_ignore_ascii_case("CASE"))
                {
                    sqlite_block_depth += 1;
                } else if sqlite_block_depth > 0 && word.eq_ignore_ascii_case("END") {
                    sqlite_block_depth -= 1;
                }
                last_non_ws_end = i;
                continue;
            }

            // Check statement delimiter (not active inside SQL Server default GO mode, Oracle PL/SQL blocks,
            // or SQLite trigger BEGIN..END bodies)
            let split_on_delim = (!is_sqlserver || split_sqlserver_semicolons)
                && !(is_oracle_family && in_plsql_block && delimiter == ";")
                && !(is_sqlite && is_sqlite_trigger && sqlite_block_depth > 0 && delimiter == ";");
            if split_on_delim && sql[i..].starts_with(&delimiter) {
                if let Some(st) = stmt_start.take() {
                    push_stmt(&mut out, st, last_non_ws_end);
                }
                i += delimiter.len();
                in_plsql_block = false;
                plsql_checked = false;
                is_sqlite_trigger = false;
                sqlite_trigger_checked = false;
                sqlite_block_depth = 0;
                continue;
            }

            // Advance one UTF-8 char
            let ch = sql[i..].chars().next().unwrap();
            i += ch.len_utf8();
            last_non_ws_end = i;
        }

        if let Some(st) = stmt_start.take() {
            push_stmt(&mut out, st, last_non_ws_end);
        }

        out
    }
}

fn looks_like_plsql_block(head: &str) -> bool {
    let words: Vec<String> = head
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_ascii_uppercase())
        .collect();
    let Some(first) = words.first().map(String::as_str) else {
        return false;
    };
    if matches!(first, "BEGIN" | "DECLARE") {
        return true;
    }
    if first == "CREATE" {
        return words.iter().any(|w| {
            matches!(
                w.as_str(),
                "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "TYPE"
            )
        });
    }
    false
}

fn looks_like_sqlite_trigger(head: &str) -> bool {
    let words: Vec<String> = head
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(4)
        .map(|w| w.to_ascii_uppercase())
        .collect();
    match words.as_slice() {
        [w0, w1, ..] if w0 == "CREATE" && w1 == "TRIGGER" => true,
        [w0, w1, w2, ..]
            if w0 == "CREATE"
                && matches!(w1.as_str(), "TEMP" | "TEMPORARY")
                && w2 == "TRIGGER" =>
        {
            true
        }
        _ => false,
    }
}

pub(crate) fn match_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if j == start + 1 && b.is_ascii_digit() {
            return None;
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        if j - start > 32 {
            return None;
        }
        j += 1;
    }
    None
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack.len() >= prefix.len()
        && haystack.is_char_boundary(prefix.len())
        && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn find_line_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    i
}

fn advance_past_newline(bytes: &[u8], mut i: usize) -> usize {
    if i < bytes.len() && bytes[i] == b'\r' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\n' {
        i += 1;
    }
    i
}

fn compute_line_starts(s: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (idx, b) in s.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn offset_to_line_col(line_starts: &[usize], offset: usize) -> (usize, usize) {
    let line_idx = match line_starts.binary_search(&offset) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    };
    (line_idx + 1, offset - line_starts[line_idx] + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_semicolons_ignoring_strings_comments_and_dollar_quotes() {
        let sql = "SELECT 'a;b' -- ; comment\nFROM t;\n\
                   CREATE FUNCTION f() RETURNS INT AS $$\nBEGIN\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql;\n\
                   SELECT 2;";
        let stmts = SqlSplitter::split(sql, DbType::PostgreSql, None);
        assert_eq!(stmts.len(), 3);
        assert!(stmts[0].sql.contains("'a;b'"));
        assert!(stmts[1].sql.contains("RETURN 1;"));
        assert_eq!(stmts[2].sql, "SELECT 2");
        assert_eq!(stmts[0].start_line, 1);
    }

    #[test]
    fn handles_mysql_delimiter_directive() {
        let sql = "DELIMITER //\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND//\nDELIMITER ;\nSELECT 3;";
        let stmts = SqlSplitter::split(sql, DbType::MySql, None);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.contains("SELECT 1;"));
        assert_eq!(stmts[1].sql, "SELECT 3");
    }

    #[test]
    fn handles_sqlserver_go_batches() {
        let sql = "CREATE PROCEDURE p AS BEGIN SELECT 1; SELECT 2; END;\nGO\nSELECT 3;\nGO";
        let stmts = SqlSplitter::split(sql, DbType::SqlServer, None);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.contains("SELECT 2;"));
        assert_eq!(stmts[1].sql, "SELECT 3;");
    }

    #[test]
    fn handles_oracle_plsql_slash_blocks() {
        let sql = "CREATE OR REPLACE PROCEDURE p AS\nBEGIN\n  NULL;\nEND;\n/\nSELECT 1 FROM DUAL;";
        let stmts = SqlSplitter::split(sql, DbType::Oracle, None);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.contains("NULL;"));
        assert_eq!(stmts[1].sql, "SELECT 1 FROM DUAL");
    }

    #[test]
    fn unterminated_dollar_quote_and_non_pg_dollar_with_utf8_never_panics() {
        // BUG-11a: unterminated PG dollar-quote ending with multi-byte UTF-8
        let pg_stmts = SqlSplitter::split("SELECT $$中", DbType::PostgreSql, None);
        assert_eq!(pg_stmts.len(), 1);
        assert_eq!(pg_stmts[0].sql, "SELECT $$中");

        let pg_tag = SqlSplitter::split("SELECT $body$中文测试", DbType::PostgreSql, None);
        assert_eq!(pg_tag.len(), 1);

        // Non-PG dialects must not treat $tag$ as dollar-quoting
        for db in [DbType::MySql, DbType::MariaDb, DbType::Oracle, DbType::SqlServer, DbType::Sqlite, DbType::ClickHouse] {
            let stmts = SqlSplitter::split("SELECT $tag$中文; SELECT 2;", db, None);
            assert!(!stmts.is_empty());
        }

        // MySQL backslash escape before multi-byte UTF-8 char
        let mysql_utf8 = SqlSplitter::split("SELECT '\\中'; SELECT 2;", DbType::MySql, None);
        assert_eq!(mysql_utf8.len(), 2);
    }

    #[test]
    fn split_for_classification_splits_sqlserver_semicolons_safely() {
        let sql = "SELECT 'a;b' AS [c;d] -- ; comment\n; DELETE FROM dbo.orders; /* ; */ SELECT 2";
        // Default split preserves GO batching
        let go_batches = SqlSplitter::split(sql, DbType::SqlServer, None);
        assert_eq!(go_batches.len(), 1);

        // Classification split splits top-level semicolons without breaking strings/comments/brackets
        let cls_stmts = SqlSplitter::split_for_classification(sql, DbType::SqlServer);
        assert_eq!(cls_stmts.len(), 3);
        assert!(cls_stmts[0].sql.contains("'a;b'"));
        assert_eq!(cls_stmts[1].sql, "DELETE FROM dbo.orders");
        assert_eq!(cls_stmts[2].sql, "SELECT 2");
    }

    #[test]
    fn f08_sqlite_create_trigger_begin_end_not_split() {
        let sql = "CREATE TRIGGER trg_users_touch AFTER UPDATE ON users \
                   BEGIN \
                     UPDATE users SET created_at = CASE WHEN NEW.id > 0 THEN created_at ELSE 'END;' END WHERE id = NEW.id; \
                     INSERT INTO audit(msg) VALUES ('updated; ok'); \
                   END;\n\
                   SELECT 1;";
        let stmts = SqlSplitter::split(sql, DbType::Sqlite, None);
        assert_eq!(stmts.len(), 2, "got: {stmts:#?}");
        assert!(stmts[0].sql.starts_with("CREATE TRIGGER trg_users_touch"));
        assert!(stmts[0].sql.ends_with("END"));
        assert!(stmts[0].sql.contains("INSERT INTO audit(msg) VALUES ('updated; ok');"));
        assert_eq!(stmts[1].sql, "SELECT 1");

        let temp_sql = "CREATE TEMPORARY TRIGGER IF NOT EXISTS trg_tmp AFTER INSERT ON t BEGIN SELECT 1; END; SELECT 2;";
        let temp_stmts = SqlSplitter::split(temp_sql, DbType::Sqlite, None);
        assert_eq!(temp_stmts.len(), 2);
        assert!(temp_stmts[0].sql.ends_with("END"));
        assert_eq!(temp_stmts[1].sql, "SELECT 2");
    }
}
