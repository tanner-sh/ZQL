use crate::lex;
use serde::{Deserialize, Serialize};
use std::ops::Range;
use zql_core::DbType;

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
    pub fn split(
        sql: &str,
        db_type: DbType,
        custom_delimiter: Option<&str>,
    ) -> Vec<SqlStatementSpan> {
        Self::split_inner(sql, db_type, custom_delimiter, false)
    }

    /// Split SQL into individual statements for safety classification.
    /// Unlike `split`, SQL Server batches are also split on top-level `;` (in addition to `GO`)
    /// while still respecting strings, comments, and `[...]` identifiers.
    pub fn split_for_classification(sql: &str, db_type: DbType) -> Vec<SqlStatementSpan> {
        Self::split_inner(sql, db_type, None, true)
    }

    /// 获取补全所需的当前语句及光标在语句中的 UTF-8 字节偏移。
    /// 字符串和注释以等字节数的空格替换，光标在其内部时不提供补全。
    /// 保留光标前的尾部空白和光标后的别名定义，分隔符后从空上下文开始。
    pub fn completion_context(
        sql: &str,
        cursor: usize,
        db_type: DbType,
        custom_delimiter: Option<&str>,
    ) -> Option<(String, usize)> {
        let cursor = sql.floor_char_boundary(cursor);
        let mut statement = cursor..cursor;
        let mut hidden = Vec::new();
        let mut inside_hidden = false;
        Self::scan(
            sql,
            db_type,
            custom_delimiter,
            true,
            |span, delimiter_start| {
                if span.start <= cursor && cursor <= delimiter_start {
                    statement = span.start..span.end.max(cursor);
                }
            },
            |span, closed| {
                if span.start < cursor && (cursor < span.end || (!closed && cursor == span.end)) {
                    inside_hidden = true;
                }
                hidden.push(span);
            },
        );
        if inside_hidden {
            return None;
        }

        let start = statement.start;
        let mut text = sql.as_bytes()[statement.clone()].to_vec();
        for span in hidden {
            if start <= span.start && span.end <= statement.end {
                text[span.start - start..span.end - start].fill(b' ');
            }
        }
        Some((String::from_utf8(text).ok()?, cursor - start))
    }

    fn split_inner(
        sql: &str,
        db_type: DbType,
        custom_delimiter: Option<&str>,
        split_sqlserver_semicolons: bool,
    ) -> Vec<SqlStatementSpan> {
        let mut out = Vec::new();
        let line_starts = compute_line_starts(sql);
        let push_stmt = |Range { start, end }: Range<usize>, _: usize| {
            let trimmed = sql[start..end].trim();
            if trimmed.is_empty() {
                return;
            }
            // Compute exact trimmed byte bounds
            let lead = sql[start..end]
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(0);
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

        Self::scan(
            sql,
            db_type,
            custom_delimiter,
            split_sqlserver_semicolons,
            push_stmt,
            |_, _| {},
        );
        out
    }

    /// 共享词法边界，补全时无需为每条语句复制文本或计算行列号。
    fn scan(
        sql: &str,
        db_type: DbType,
        custom_delimiter: Option<&str>,
        split_sqlserver_semicolons: bool,
        mut statement: impl FnMut(Range<usize>, usize),
        mut hidden: impl FnMut(Range<usize>, bool),
    ) {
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
        let is_pg = db_type == DbType::PostgreSql;
        let nested_comments = lex::supports_nested_block_comments(db_type);
        let backslash_escapes_quote = is_mysql_family || db_type == DbType::ClickHouse;
        let supports_dollar_quote = matches!(db_type, DbType::PostgreSql | DbType::H2);

        let mut stmt_start: Option<usize> = None;
        let mut last_non_ws_end: usize = 0;
        let mut i: usize = 0;
        let mut cond_comment_depth: usize = 0;
        let mut in_plsql_block = false;
        let mut plsql_checked = false;
        let mut plsql_depth: usize = 0;
        let mut plsql_after_stmt_semi = false;
        let mut is_mysql_routine = false;
        let mut mysql_routine_checked = false;
        let mut mysql_block_depth: usize = 0;
        let mut is_sqlite_trigger = false;
        let mut sqlite_trigger_checked = false;
        let mut sqlite_block_depth: usize = 0;

        let mut push_stmt = |start, end, delimiter_start| {
            // 空语句没有有效的末尾偏移，连续分隔符也可能让 end 落在上一条语句内。
            if start < end {
                statement(start..end, delimiter_start);
            }
        };

        while i < len {
            let at_line_start = i == 0 || bytes[i - 1] == b'\n';

            // 1. Standalone line directives when not inside strings/comments
            if at_line_start && cond_comment_depth == 0 {
                let line_end = find_line_end(bytes, i);
                let line_trimmed = sql[i..line_end].trim();

                // MySQL `DELIMITER <tok>`
                if is_mysql_family && starts_with_ignore_ascii_case(line_trimmed, "DELIMITER") {
                    let rest = line_trimmed["DELIMITER".len()..].trim();
                    if !rest.is_empty()
                        && line_trimmed
                            .as_bytes()
                            .get(9)
                            .is_some_and(|b| b.is_ascii_whitespace())
                    {
                        if let Some(st) = stmt_start.take() {
                            push_stmt(st, last_non_ws_end, i);
                        }
                        delimiter = rest.to_string();
                        in_plsql_block = false;
                        plsql_checked = false;
                        plsql_depth = 0;
                        plsql_after_stmt_semi = false;
                        is_mysql_routine = false;
                        mysql_routine_checked = false;
                        mysql_block_depth = 0;
                        i = advance_past_newline(bytes, line_end);
                        continue;
                    }
                }

                // SQL Server standalone `GO`
                if is_sqlserver && line_trimmed.eq_ignore_ascii_case("GO") {
                    if let Some(st) = stmt_start.take() {
                        push_stmt(st, last_non_ws_end, i);
                    }
                    in_plsql_block = false;
                    plsql_checked = false;
                    plsql_depth = 0;
                    plsql_after_stmt_semi = false;
                    i = advance_past_newline(bytes, line_end);
                    continue;
                }

                // Oracle standalone `/`
                if is_oracle_family && line_trimmed == "/" {
                    if let Some(st) = stmt_start.take() {
                        push_stmt(st, last_non_ws_end, i);
                    }
                    in_plsql_block = false;
                    plsql_checked = false;
                    plsql_depth = 0;
                    plsql_after_stmt_semi = false;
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

            // Line comment `--` (enforces MySQL trailing whitespace/control/EOF rule)
            if lex::is_dash_line_comment(bytes, i, db_type) {
                let end = find_line_end(bytes, i + 2);
                hidden(i..end, false);
                i = end;
                continue;
            }
            // MySQL `#` line comment
            if is_mysql_family && b == b'#' {
                let end = find_line_end(bytes, i + 1);
                hidden(i..end, false);
                i = end;
                continue;
            }
            // MySQL / MariaDB executable conditional comment `/*!...*/` / `/*M!...*/`:
            // NOT skipped as inert comment; starts/continues the active statement.
            if let Some(open_end) = lex::match_mysql_conditional_comment_open(bytes, i, db_type) {
                if stmt_start.is_none() {
                    stmt_start = Some(i);
                    plsql_checked = false;
                    in_plsql_block = false;
                    plsql_depth = 0;
                    plsql_after_stmt_semi = false;
                    mysql_routine_checked = false;
                    is_mysql_routine = false;
                    mysql_block_depth = 0;
                    sqlite_trigger_checked = false;
                    is_sqlite_trigger = false;
                    sqlite_block_depth = 0;
                }
                cond_comment_depth += 1;
                i = open_end;
                last_non_ws_end = i;
                continue;
            }
            // Closing `*/` of an active MySQL conditional comment
            if cond_comment_depth > 0 && b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                cond_comment_depth -= 1;
                i += 2;
                last_non_ws_end = i;
                continue;
            }
            // Regular block comment `/* ... */` (nested for PostgreSQL & SQL Server)
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                let start = i;
                let (end, closed) = lex::scan_block_comment(sql, i, nested_comments);
                hidden(start..end, closed);
                i = end;
                continue;
            }

            // Mark start of active statement
            if stmt_start.is_none() {
                stmt_start = Some(i);
                plsql_checked = false;
                in_plsql_block = false;
                plsql_depth = 0;
                plsql_after_stmt_semi = false;
                mysql_routine_checked = false;
                is_mysql_routine = false;
                mysql_block_depth = 0;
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

            // Detect MySQL/MariaDB/OB-MySQL routine/trigger/event or MariaDB BEGIN NOT ATOMIC once per statement
            if is_mysql_family && !mysql_routine_checked && delimiter == ";" {
                mysql_routine_checked = true;
                let head = &sql[stmt_start.unwrap()..];
                is_mysql_routine = looks_like_mysql_routine(head, db_type);
            }

            // Detect SQLite CREATE [TEMP|TEMPORARY] TRIGGER statement once per statement
            if is_sqlite && !sqlite_trigger_checked {
                sqlite_trigger_checked = true;
                let head = &sql[stmt_start.unwrap()..];
                is_sqlite_trigger = looks_like_sqlite_trigger(head);
            }

            // PostgreSQL C-style escape string `E'...'` / `e'...'`
            if is_pg && let Some((end, closed)) = lex::scan_pg_escape_string(sql, i) {
                hidden(i..end, closed);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // Oracle / OB-Oracle / Dameng alternative quoting `q'[...]'` / `Q'{...}'` / `nq'...'`
            if db_type.is_oracle_family()
                && let Some((end, closed)) = lex::scan_oracle_q_string(sql, i)
            {
                hidden(i..end, closed);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // Single-quoted string literal
            if b == b'\'' {
                let start = i;
                let (end, closed) = lex::scan_single_quoted_string(sql, i, backslash_escapes_quote);
                hidden(start..end, closed);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // Double-quoted string/identifier (supports `\"` escape in MySQL family)
            if b == b'"' {
                let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'"', is_mysql_family);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // Backtick identifier
            if b == b'`' {
                let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'`', false);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // SQL Server bracket identifier `[...]`
            if is_sqlserver && b == b'[' {
                let (end, _) = lex::scan_bracket_ident(sql, i);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // PostgreSQL / H2 dollar-quoted string `$tag$...$tag$`
            if supports_dollar_quote
                && b == b'$'
                && let Some((end, closed)) = lex::scan_dollar_quoted_string(sql, i)
            {
                hidden(i..end, closed);
                i = end;
                last_non_ws_end = i;
                continue;
            }

            // Track Oracle PL/SQL BEGIN/CASE ... END depth and split cleanly if a standalone `/`
            // was omitted before a subsequent top-level `CREATE` object (R-07).
            if is_oracle_family && in_plsql_block && delimiter == ";" {
                if b == b';' {
                    if plsql_depth == 0 {
                        plsql_after_stmt_semi = true;
                    }
                    i += 1;
                    last_non_ws_end = i;
                    continue;
                }
                if b.is_ascii_alphabetic() || b == b'_' {
                    let word_start = i;
                    let preceded_by_dot = word_start > 0 && bytes[word_start - 1] == b'.';
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    let word = &sql[word_start..i];
                    if !preceded_by_dot
                        && plsql_after_stmt_semi
                        && plsql_depth == 0
                        && word.eq_ignore_ascii_case("CREATE")
                    {
                        // Previous PL/SQL unit omitted its standalone `/` before a new CREATE statement:
                        // emit the finished PL/SQL unit (keeping its trailing `;`) and start a new statement.
                        if let Some(st) = stmt_start.take() {
                            push_stmt(st, last_non_ws_end, word_start);
                        }
                        stmt_start = Some(word_start);
                        plsql_checked = true;
                        in_plsql_block = looks_like_plsql_block(&sql[word_start..]);
                        plsql_depth = 0;
                        plsql_after_stmt_semi = false;
                        last_non_ws_end = i;
                        continue;
                    }
                    plsql_after_stmt_semi = false;
                    if preceded_by_dot {
                        last_non_ws_end = i;
                        continue;
                    }
                    if word.eq_ignore_ascii_case("BEGIN")
                        || (plsql_depth > 0 && word.eq_ignore_ascii_case("CASE"))
                    {
                        plsql_depth += 1;
                    } else if plsql_depth > 0 && word.eq_ignore_ascii_case("END") {
                        if let Some((next_w, next_end)) = peek_next_ascii_word(sql, i, db_type) {
                            if next_w.eq_ignore_ascii_case("IF")
                                || next_w.eq_ignore_ascii_case("LOOP")
                            {
                                // `END IF` / `END LOOP` do NOT close BEGIN/CASE
                                i = next_end;
                            } else if next_w.eq_ignore_ascii_case("CASE") {
                                plsql_depth -= 1;
                                i = next_end;
                            } else {
                                plsql_depth -= 1;
                            }
                        } else {
                            plsql_depth -= 1;
                        }
                    }
                    last_non_ws_end = i;
                    continue;
                }
            }

            // Track BEGIN / CASE ... END nesting inside MySQL routines without explicit DELIMITER (R-06)
            if is_mysql_family
                && is_mysql_routine
                && delimiter == ";"
                && cond_comment_depth == 0
                && (b.is_ascii_alphabetic() || b == b'_')
            {
                let word_start = i;
                let preceded_by_dot = word_start > 0 && bytes[word_start - 1] == b'.';
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if preceded_by_dot {
                    last_non_ws_end = i;
                    continue;
                }
                let word = &sql[word_start..i];
                if word.eq_ignore_ascii_case("BEGIN") {
                    let is_tx_start =
                        peek_next_ascii_word(sql, i, db_type).is_some_and(|(nw, _)| {
                            nw.eq_ignore_ascii_case("WORK")
                                || nw.eq_ignore_ascii_case("TRANSACTION")
                        });
                    if !is_tx_start {
                        mysql_block_depth += 1;
                    }
                } else if mysql_block_depth > 0 && word.eq_ignore_ascii_case("CASE") {
                    mysql_block_depth += 1;
                } else if mysql_block_depth > 0 && word.eq_ignore_ascii_case("END") {
                    if let Some((next_w, next_end)) = peek_next_ascii_word(sql, i, db_type) {
                        if next_w.eq_ignore_ascii_case("IF")
                            || next_w.eq_ignore_ascii_case("LOOP")
                            || next_w.eq_ignore_ascii_case("WHILE")
                            || next_w.eq_ignore_ascii_case("REPEAT")
                        {
                            // Compound control-flow closers do NOT decrement BEGIN/CASE depth
                            i = next_end;
                        } else if next_w.eq_ignore_ascii_case("CASE") {
                            mysql_block_depth -= 1;
                            i = next_end;
                        } else {
                            mysql_block_depth -= 1;
                        }
                    } else {
                        mysql_block_depth -= 1;
                    }
                }
                last_non_ws_end = i;
                continue;
            }

            // Track BEGIN / CASE ... END nesting inside SQLite CREATE TRIGGER statements
            if is_sqlite
                && is_sqlite_trigger
                && delimiter == ";"
                && (b.is_ascii_alphabetic() || b == b'_')
            {
                let word_start = i;
                let preceded_by_dot = word_start > 0 && bytes[word_start - 1] == b'.';
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if preceded_by_dot {
                    last_non_ws_end = i;
                    continue;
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
            // MySQL routine BEGIN..END bodies, SQLite trigger BEGIN..END bodies, or inside `/*!...*/`)
            let split_on_delim = cond_comment_depth == 0
                && (!is_sqlserver || split_sqlserver_semicolons)
                && !(is_oracle_family && in_plsql_block && delimiter == ";")
                && !(is_mysql_family
                    && is_mysql_routine
                    && mysql_block_depth > 0
                    && delimiter == ";")
                && !(is_sqlite && is_sqlite_trigger && sqlite_block_depth > 0 && delimiter == ";");
            if split_on_delim && sql[i..].starts_with(&delimiter) {
                if let Some(st) = stmt_start.take() {
                    push_stmt(st, last_non_ws_end, i);
                }
                i += delimiter.len();
                in_plsql_block = false;
                plsql_checked = false;
                plsql_depth = 0;
                plsql_after_stmt_semi = false;
                is_mysql_routine = false;
                mysql_routine_checked = false;
                mysql_block_depth = 0;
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
            push_stmt(st, last_non_ws_end, i);
        }
    }
}

/// Peek the next ASCII word after `start`, skipping whitespace and SQL comments.
/// Returns `Some((word_slice, word_end_offset))` if the next non-comment token is an ASCII word.
fn peek_next_ascii_word(sql: &str, start: usize, db_type: DbType) -> Option<(&str, usize)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let is_mysql = db_type.is_mysql_compatible();
    let nested = lex::supports_nested_block_comments(db_type);
    let mut i = start;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if lex::is_dash_line_comment(bytes, i, db_type) {
            i = find_line_end(bytes, i + 2);
            continue;
        }
        if is_mysql && b == b'#' {
            i = find_line_end(bytes, i + 1);
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = lex::scan_block_comment(sql, i, nested);
            i = end;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let ws = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            return Some((&sql[ws..i], i));
        }
        return None;
    }
    None
}

/// Detect MySQL / MariaDB / OceanBase-MySQL compound routine/trigger/event definitions
/// (`CREATE [OR REPLACE] [DEFINER = user@host] PROCEDURE|FUNCTION|TRIGGER|EVENT`)
/// and MariaDB compound `BEGIN NOT ATOMIC` blocks so `;` inside `BEGIN..END` is not split.
fn looks_like_mysql_routine(head: &str, db_type: DbType) -> bool {
    let bytes = head.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut words: Vec<String> = Vec::new();

    while i < len && words.len() < 12 {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if lex::is_dash_line_comment(bytes, i, db_type) {
            i = find_line_end(bytes, i + 2);
            continue;
        }
        if b == b'#' {
            i = find_line_end(bytes, i + 1);
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = lex::scan_block_comment(head, i, false);
            i = end;
            continue;
        }
        if b == b'\'' {
            let (end, _) = lex::scan_single_quoted_string(head, i, true);
            i = end;
            continue;
        }
        if b == b'"' {
            let (end, _) = lex::scan_quoted_ident_or_str(head, i, b'"', true);
            i = end;
            continue;
        }
        if b == b'`' {
            let (end, _) = lex::scan_quoted_ident_or_str(head, i, b'`', false);
            i = end;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let ws = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let w = head[ws..i].to_ascii_uppercase();
            // Skip `DEFINER = user@host` clause tokens without exhausting the lookahead budget
            if w == "DEFINER" {
                let mut j = i;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < len && bytes[j] == b'=' {
                    j += 1;
                    // Skip user [@ host] (identifiers, strings, or CURRENT_USER[()])
                    for _ in 0..4 {
                        while j < len && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j >= len {
                            break;
                        }
                        match bytes[j] {
                            b'\'' => j = lex::scan_single_quoted_string(head, j, true).0,
                            b'"' => j = lex::scan_quoted_ident_or_str(head, j, b'"', true).0,
                            b'`' => j = lex::scan_quoted_ident_or_str(head, j, b'`', false).0,
                            b'@' => j += 1,
                            b'(' => {
                                while j < len && bytes[j] != b')' {
                                    j += 1;
                                }
                                if j < len {
                                    j += 1;
                                }
                            }
                            c if c.is_ascii_alphanumeric() || c == b'_' => {
                                let t_start = j;
                                while j < len
                                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                                {
                                    j += 1;
                                }
                                let tok = &head[t_start..j];
                                if matches!(
                                    tok.to_ascii_uppercase().as_str(),
                                    "PROCEDURE"
                                        | "FUNCTION"
                                        | "TRIGGER"
                                        | "EVENT"
                                        | "VIEW"
                                        | "TABLE"
                                ) {
                                    j = t_start;
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                    i = j;
                    continue;
                }
            }
            words.push(w);
            continue;
        }
        if b == b';' {
            break;
        }
        i += lex::utf8_char_len(head, i);
    }

    match words.first().map(String::as_str) {
        Some("CREATE") => {
            for w in words.iter().skip(1) {
                match w.as_str() {
                    "PROCEDURE" | "FUNCTION" | "TRIGGER" | "EVENT" => return true,
                    "TABLE" | "VIEW" | "INDEX" | "DATABASE" | "SCHEMA" | "USER" | "ROLE"
                    | "TABLESPACE" | "SERVER" => return false,
                    _ => {}
                }
            }
            false
        }
        Some("BEGIN") if db_type == DbType::MariaDb => {
            words.get(1).map(String::as_str) == Some("NOT")
                && words.get(2).map(String::as_str) == Some("ATOMIC")
        }
        _ => false,
    }
}

fn looks_like_plsql_block(head: &str) -> bool {
    let mut words = head
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(6);
    let Some(first) = words.next() else {
        return false;
    };
    if first.eq_ignore_ascii_case("BEGIN") || first.eq_ignore_ascii_case("DECLARE") {
        return true;
    }
    if first.eq_ignore_ascii_case("CREATE") {
        return words.any(|w| {
            w.eq_ignore_ascii_case("PROCEDURE")
                || w.eq_ignore_ascii_case("FUNCTION")
                || w.eq_ignore_ascii_case("TRIGGER")
                || w.eq_ignore_ascii_case("PACKAGE")
                || w.eq_ignore_ascii_case("TYPE")
        });
    }
    false
}

fn looks_like_sqlite_trigger(head: &str) -> bool {
    let mut words = head
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(4);
    let Some(w0) = words.next() else {
        return false;
    };
    if !w0.eq_ignore_ascii_case("CREATE") {
        return false;
    }
    let Some(w1) = words.next() else {
        return false;
    };
    if w1.eq_ignore_ascii_case("TRIGGER") {
        return true;
    }
    if w1.eq_ignore_ascii_case("TEMP") || w1.eq_ignore_ascii_case("TEMPORARY") {
        return words
            .next()
            .is_some_and(|w2| w2.eq_ignore_ascii_case("TRIGGER"));
    }
    false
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
    fn completion_preserves_cursor_and_alias_after_masking_literals_and_comments() {
        let prefix = "SELECT * FROM previous; \n";
        let body = "SELECT '中文;''x', $q$FROM fake$q$, /* JOIN t */ u.na -- 备注\nFROM users u";
        let sql = format!("{prefix}{body}; SELECT * FROM later");
        let cursor = sql.find("u.na").unwrap() + 4;
        let (context, offset) =
            SqlSplitter::completion_context(&sql, cursor, DbType::PostgreSql, None).unwrap();
        assert_eq!(offset, cursor - prefix.len());
        assert_eq!(context.len(), body.len());
        assert!(context[..offset].ends_with("u.na"));
        assert!(context.ends_with("FROM users u"));
        for hidden in ["'中文;''x'", "$q$FROM fake$q$", "/* JOIN t */", "-- 备注"] {
            let start = body.find(hidden).unwrap();
            assert_eq!(
                context[start..start + hidden.len()],
                " ".repeat(hidden.len())
            );
            let inside = prefix.len() + start + hidden.len() - 1;
            assert!(
                SqlSplitter::completion_context(&sql, inside, DbType::PostgreSql, None).is_none()
            );
        }
    }

    #[test]
    fn completion_stays_closed_while_typing_comments_and_strings() {
        for (db, sql) in [
            (DbType::MySql, "SELECT 1 # FROM "),
            (DbType::MySql, r"SELECT 'it\'s still a string"),
            (DbType::Sqlite, "SELECT 'it''s still a string"),
            (DbType::PostgreSql, "-- SELECT "),
            (DbType::PostgreSql, "SELECT $$中文"),
            (DbType::H2, "SELECT $tag$FROM "),
            (DbType::SqlServer, "SELECT /* FROM "),
        ] {
            assert!(SqlSplitter::completion_context(sql, sql.len(), db, None).is_none());
        }
        let sql = "SELECT 1 # 备注\nFROM `sample` WHERE ";
        let (context, cursor) =
            SqlSplitter::completion_context(sql, sql.len(), DbType::MySql, None).unwrap();
        assert_eq!(cursor, sql.len());
        assert!(context.ends_with("\nFROM `sample` WHERE "));
        assert!(!context.contains("备注"));
    }

    #[test]
    fn completion_respects_statement_boundaries_and_trailing_spaces() {
        for (db, sql, delimiter) in [
            (DbType::MySql, "SELECT 1// SELECT * FROM  //  ", Some("//")),
            (
                DbType::MySql,
                "DELIMITER //\nSELECT 1// SELECT * FROM  //  ",
                None,
            ),
            (DbType::SqlServer, "SELECT 1; SELECT * FROM  \nGO\n ", None),
            (DbType::PostgreSql, "SELECT 1;; SELECT * FROM  ;  ", None),
        ] {
            let body = "SELECT * FROM  ";
            let cursor = sql.find(body).unwrap() + body.len();
            assert_eq!(
                SqlSplitter::completion_context(sql, cursor, db, delimiter),
                Some((body.to_string(), body.len()))
            );
            assert_eq!(
                SqlSplitter::completion_context(sql, sql.len(), db, delimiter),
                Some((String::new(), 0))
            );
        }
    }

    #[test]
    fn empty_statements_do_not_hide_the_following_statement() {
        let sql = "; SELECT 1;; /* 注释 */ ; DELETE FROM demo;";
        for spans in [
            SqlSplitter::split(sql, DbType::Sqlite, None),
            SqlSplitter::split_for_classification(sql, DbType::Sqlite),
        ] {
            assert_eq!(spans.len(), 2);
            assert_eq!(spans[0].sql, "SELECT 1");
            assert_eq!(spans[1].sql, "DELETE FROM demo");
        }
    }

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
        for db in [
            DbType::MySql,
            DbType::MariaDb,
            DbType::Oracle,
            DbType::SqlServer,
            DbType::Sqlite,
            DbType::ClickHouse,
        ] {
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
        assert!(
            stmts[0]
                .sql
                .contains("INSERT INTO audit(msg) VALUES ('updated; ok');")
        );
        assert_eq!(stmts[1].sql, "SELECT 1");

        let temp_sql = "CREATE TEMPORARY TRIGGER IF NOT EXISTS trg_tmp AFTER INSERT ON t BEGIN SELECT 1; END; SELECT 2;";
        let temp_stmts = SqlSplitter::split(temp_sql, DbType::Sqlite, None);
        assert_eq!(temp_stmts.len(), 2);
        assert!(temp_stmts[0].sql.ends_with("END"));
        assert_eq!(temp_stmts[1].sql, "SELECT 2");
    }

    #[test]
    fn zero_alloc_block_head_helpers_match_plsql_and_sqlite_triggers() {
        assert!(looks_like_plsql_block("begin null; end;"));
        assert!(looks_like_plsql_block("  DECLARE v INT;"));
        assert!(looks_like_plsql_block(
            "create or replace package body pkg as"
        ));
        assert!(looks_like_plsql_block(
            "CREATE OR REPLACE TYPE my_obj AS OBJECT"
        ));
        assert!(!looks_like_plsql_block("CREATE TABLE t (id INT)"));
        assert!(!looks_like_plsql_block("SELECT 1"));

        assert!(looks_like_sqlite_trigger(
            "create trigger trg_a after insert on t"
        ));
        assert!(looks_like_sqlite_trigger("CREATE TEMP TRIGGER trg_b"));
        assert!(looks_like_sqlite_trigger(
            "CREATE TEMPORARY TRIGGER IF NOT EXISTS trg_c"
        ));
        assert!(!looks_like_sqlite_trigger(
            "CREATE TABLE trigger_log (id INT)"
        ));
        assert!(!looks_like_sqlite_trigger("SELECT 1"));
    }

    #[test]
    fn p0_3_p1_2_handles_pg_escape_oracle_q_mysql_quotes_nested_comments_and_conditional_comments()
    {
        // PostgreSQL E'\'' escape string
        let pg = SqlSplitter::split(
            r"SELECT E'\'' ; DELETE FROM orders;",
            DbType::PostgreSql,
            None,
        );
        assert_eq!(pg.len(), 2);
        assert_eq!(pg[0].sql, r"SELECT E'\''");
        assert_eq!(pg[1].sql, "DELETE FROM orders");

        // Oracle q'[...]' with paired & same-char delimiters and nq'[...]'
        let ora = SqlSplitter::split(
            "SELECT q'[a; 'b' ; c]', Q'{x;y}', q'(m;n)', q'<p;q>', q'!r;s!', nq'[z;]' FROM DUAL; SELECT 2 FROM DUAL;",
            DbType::Oracle,
            None,
        );
        assert_eq!(ora.len(), 2, "got: {ora:#?}");
        assert_eq!(ora[1].sql, "SELECT 2 FROM DUAL");

        // MySQL double-quoted `\"` escape
        let my_dq = SqlSplitter::split(r#"SELECT "\"" ; SELECT 2;"#, DbType::MySql, None);
        assert_eq!(my_dq.len(), 2);
        assert_eq!(my_dq[0].sql, r#"SELECT "\"" "#.trim());
        assert_eq!(my_dq[1].sql, "SELECT 2");

        // Nested block comments in PG & SQL Server
        let pg_nested = SqlSplitter::split(
            "SELECT 1 /* outer /* inner ; */ still comment ; */ ; SELECT 2;",
            DbType::PostgreSql,
            None,
        );
        assert_eq!(pg_nested.len(), 2);
        assert_eq!(pg_nested[1].sql, "SELECT 2");

        // MySQL conditional comment statement (mysqldump style) must NOT be silently dropped
        let my_cond = SqlSplitter::split(
            "/*!40101 SET NAMES utf8mb4 */; SELECT 1;",
            DbType::MySql,
            None,
        );
        assert_eq!(my_cond.len(), 2, "got: {my_cond:#?}");
        assert_eq!(my_cond[0].sql, "/*!40101 SET NAMES utf8mb4 */");
        assert_eq!(my_cond[1].sql, "SELECT 1");

        // MySQL/MariaDB `--1` is arithmetic `-(-1)`, NOT a comment that swallows `; DELETE ...`
        for db in [DbType::MySql, DbType::MariaDb, DbType::OceanBaseMySql] {
            let arith =
                SqlSplitter::split("SELECT 1 /*!50000 --1*/ ; DELETE FROM users;", db, None);
            assert_eq!(arith.len(), 2, "{db:?} got: {arith:#?}");
            assert_eq!(arith[1].sql, "DELETE FROM users");
        }
    }

    #[test]
    fn r06_mysql_routines_without_delimiter_and_end_if_loop_while_repeat_case() {
        let sql = "\
            CREATE DEFINER=`root`@`localhost` PROCEDURE p_demo(IN x INT)\n\
            BEGIN\n\
              IF x > 0 THEN\n\
                SELECT 1;\n\
              END IF;\n\
              CASE x\n\
                WHEN 1 THEN SELECT 'a';\n\
                ELSE SELECT 'b';\n\
              END CASE;\n\
              lbl: LOOP\n\
                LEAVE lbl;\n\
              END LOOP lbl;\n\
              WHILE x > 0 DO\n\
                SET x = x - 1;\n\
              END WHILE;\n\
              REPEAT\n\
                SET x = x + 1;\n\
              UNTIL x > 5\n\
              END REPEAT;\n\
            END;\n\
            SELECT 42;";
        for db in [DbType::MySql, DbType::MariaDb, DbType::OceanBaseMySql] {
            let stmts = SqlSplitter::split(sql, db, None);
            assert_eq!(stmts.len(), 2, "{db:?} got: {stmts:#?}");
            assert!(stmts[0].sql.starts_with("CREATE DEFINER="));
            assert!(stmts[0].sql.ends_with("END"));
            assert_eq!(stmts[1].sql, "SELECT 42");
        }

        // Plain BEGIN; transaction in MySQL must STILL split normally
        let tx = SqlSplitter::split(
            "BEGIN; INSERT INTO t VALUES (1); COMMIT;",
            DbType::MySql,
            None,
        );
        assert_eq!(tx.len(), 3);

        // MariaDB BEGIN NOT ATOMIC compound block without DELIMITER stays intact
        let maria = SqlSplitter::split(
            "BEGIN NOT ATOMIC\n  IF 1 = 1 THEN SELECT 1; END IF;\nEND;\nSELECT 2;",
            DbType::MariaDb,
            None,
        );
        assert_eq!(maria.len(), 2, "got: {maria:#?}");
        assert_eq!(maria[1].sql, "SELECT 2");
    }

    #[test]
    fn r07_oracle_plsql_missing_slash_splits_before_subsequent_create_without_breaking_package_body()
     {
        // Two PL/SQL procedures where standalone `/` was omitted between them
        let missing_slash = "\
            CREATE OR REPLACE PROCEDURE p1 AS\n\
            BEGIN\n\
              IF 1 = 1 THEN NULL; END IF;\n\
            END;\n\
            CREATE OR REPLACE PROCEDURE p2 AS\n\
            BEGIN\n\
              NULL;\n\
            END;\n\
            /";
        let stmts = SqlSplitter::split(missing_slash, DbType::Oracle, None);
        assert_eq!(stmts.len(), 2, "got: {stmts:#?}");
        assert!(stmts[0].sql.contains("PROCEDURE p1") && stmts[0].sql.ends_with("END;"));
        assert!(stmts[1].sql.contains("PROCEDURE p2") && stmts[1].sql.ends_with("END;"));

        // Package spec followed by package body without `/`
        let pkg_pair = "\
            CREATE OR REPLACE PACKAGE pkg AS\n\
              PROCEDURE p1;\n\
            END pkg;\n\
            CREATE OR REPLACE PACKAGE BODY pkg AS\n\
              PROCEDURE p1 IS\n\
              BEGIN\n\
                NULL;\n\
              END p1;\n\
              PROCEDURE p2 IS\n\
              BEGIN\n\
                NULL;\n\
              END p2;\n\
            END pkg;\n\
            /";
        let pkg_stmts = SqlSplitter::split(pkg_pair, DbType::Oracle, None);
        assert_eq!(pkg_stmts.len(), 2, "got: {pkg_stmts:#?}");
        assert!(pkg_stmts[0].sql.contains("PACKAGE pkg AS"));
        assert!(
            pkg_stmts[1].sql.contains("PROCEDURE p1 IS")
                && pkg_stmts[1].sql.contains("PROCEDURE p2 IS")
        );
    }
}
