use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::{IsTerminal, Write};
use std::path::Path;
use uuid::Uuid;
use zql_core::i18n::Locale;

use crate::cli::ReplArgs;
use crate::commands::conn::{handle_conn_info, handle_conn_ls, handle_conn_test};
use crate::commands::meta::{
    handle_meta_ddl, handle_meta_describe, handle_meta_namespaces, handle_meta_objects,
    handle_meta_search,
};
use crate::commands::sql::{
    execute_sql_exec_inline, execute_sql_explain_inner, execute_sql_query_inner, tx_begin,
    tx_commit, tx_exec, tx_rollback, tx_status,
};
use crate::commands::status::handle_status;
use crate::commands::{
    CommandContext, dialect_escapes_backslash, dialect_is_mysql_family,
    dialect_supports_nested_block_comments, is_pg_escape_string_start, match_dollar_tag,
    match_oracle_q_quote, resolve_connection,
};
use crate::config::profiles::resolve_history_path_with;
use crate::errors::{CliError, CliResult};
use crate::format::format_error_output;
use crate::i18n::{self, CliMsg};
use crate::types::{ConnectionDto, InstanceSource, OutputFormat, SqlTransactionDto};

#[derive(Clone, Debug)]
pub struct ReplState {
    pub instance_label: String,
    pub connection: Option<ConnectionDto>,
    pub schema: Option<String>,
    pub active_tx: Option<SqlTransactionDto>,
    pub format: OutputFormat,
    pub buffer: String,
}

impl ReplState {
    pub fn new(instance_label: impl Into<String>, format: OutputFormat) -> Self {
        Self {
            instance_label: instance_label.into(),
            connection: None,
            schema: None,
            active_tx: None,
            format,
            buffer: String::new(),
        }
    }

    /// Render the REPL prompt showing active instance, connection, schema, and transaction state.
    pub fn prompt(&self) -> String {
        if !self.buffer.is_empty() {
            return "   ...> ".to_string();
        }
        let mut label = self.instance_label.clone();
        if let Some(conn) = &self.connection {
            label.push(':');
            label.push_str(&conn.name);
            if let Some(schema) = &self.schema {
                label.push('/');
                label.push_str(schema);
            }
            if self.active_tx.is_some() {
                label.push_str(" [TX]");
            }
        }
        format!("zql [{label}]> ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplCommand {
    Empty,
    Quit,
    Help,
    Status,
    ConnLs,
    ConnUse(String),
    ConnInfo(Option<String>),
    ConnTest(Option<String>),
    SchemaShow,
    SchemaList,
    SchemaSet(String),
    SchemaClear,
    Tables {
        schema: Option<String>,
        keyword: Option<String>,
    },
    Describe(String),
    Ddl(String),
    Search(String),
    FormatShow,
    FormatSet(OutputFormat),
    TxBegin,
    TxStatus,
    TxCommit,
    TxRollback,
    SqlQuery(String),
    SqlExec(String),
    SqlExplain(String),
    RawSql(String),
}

/// Split a single REPL line into shell-like tokens supporting single and double quotes.
pub fn split_shell_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in input.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// Parse a REPL meta-command or SQL line (when the multi-line SQL buffer is empty).
pub fn parse_repl_command(raw_line: &str) -> CliResult<ReplCommand> {
    let line = raw_line.trim();
    if line.is_empty() {
        return Ok(ReplCommand::Empty);
    }

    let tokens = split_shell_args(line);
    if tokens.is_empty() {
        return Ok(ReplCommand::Empty);
    }
    let cmd = tokens[0].to_ascii_lowercase();

    match cmd.as_str() {
        "exit" | "quit" | "\\q" | "\\quit" => Ok(ReplCommand::Quit),
        "help" | "?" | "\\help" | "\\?" => Ok(ReplCommand::Help),
        "status" | "\\status" => Ok(ReplCommand::Status),

        "\\conn" | "conn" => {
            let Some(sub) = tokens.get(1) else {
                return Ok(ReplCommand::ConnLs);
            };
            match sub.to_ascii_lowercase().as_str() {
                "ls" | "list" => Ok(ReplCommand::ConnLs),
                "use" => {
                    let target = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_CONNECTION", CliMsg::ReplUsageConnUse.text())
                    })?;
                    Ok(ReplCommand::ConnUse(target.clone()))
                }
                "info" => Ok(ReplCommand::ConnInfo(tokens.get(2).cloned())),
                "test" => Ok(ReplCommand::ConnTest(tokens.get(2).cloned())),
                _ if cmd == "\\conn" => Ok(ReplCommand::ConnUse(sub.clone())),
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    i18n::format_repl_unknown_conn_sub(other),
                )),
            }
        }

        "\\schemas" => Ok(ReplCommand::SchemaList),
        "\\schema" => match tokens.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
            None => Ok(ReplCommand::SchemaShow),
            Some("ls" | "list") => Ok(ReplCommand::SchemaList),
            Some("clear" | "-" | "none") => Ok(ReplCommand::SchemaClear),
            Some(_) => Ok(ReplCommand::SchemaSet(tokens[1].clone())),
        },

        "\\tables" | "\\dt" => Ok(ReplCommand::Tables {
            schema: tokens.get(1).cloned(),
            keyword: tokens.get(2).cloned(),
        }),

        "\\describe" | "\\d" => {
            let target = tokens.get(1).ok_or_else(|| {
                CliError::usage("MISSING_OBJECT", CliMsg::ReplUsageDescribe.text())
            })?;
            Ok(ReplCommand::Describe(target.clone()))
        }

        "\\ddl" => {
            let target = tokens
                .get(1)
                .ok_or_else(|| CliError::usage("MISSING_OBJECT", CliMsg::ReplUsageDdl.text()))?;
            Ok(ReplCommand::Ddl(target.clone()))
        }

        "\\search" => {
            let kw = tokens.get(1).ok_or_else(|| {
                CliError::usage("MISSING_KEYWORD", CliMsg::ReplUsageSearch.text())
            })?;
            Ok(ReplCommand::Search(kw.clone()))
        }

        "\\format" => match tokens.get(1) {
            None => Ok(ReplCommand::FormatShow),
            Some(fmt) => Ok(ReplCommand::FormatSet(OutputFormat::parse(fmt)?)),
        },

        "\\tx" => match tokens.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
            None | Some("status") => Ok(ReplCommand::TxStatus),
            Some("begin" | "start") => Ok(ReplCommand::TxBegin),
            Some("commit") => Ok(ReplCommand::TxCommit),
            Some("rollback" | "abort") => Ok(ReplCommand::TxRollback),
            Some(other) => Err(CliError::usage(
                "UNKNOWN_SUBCOMMAND",
                i18n::format_repl_unknown_tx_sub(other),
            )),
        },

        "meta" => {
            let sub = tokens
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            match sub.as_str() {
                "namespaces" => Ok(ReplCommand::SchemaList),
                "objects" => Ok(ReplCommand::Tables {
                    schema: tokens.get(2).cloned(),
                    keyword: tokens.get(3).cloned(),
                }),
                "describe" => {
                    let target = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_OBJECT", CliMsg::ReplUsageMetaDescribe.text())
                    })?;
                    Ok(ReplCommand::Describe(target.clone()))
                }
                "ddl" => {
                    let target = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_OBJECT", CliMsg::ReplUsageMetaDdl.text())
                    })?;
                    Ok(ReplCommand::Ddl(target.clone()))
                }
                "search" => {
                    let kw = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_KEYWORD", CliMsg::ReplUsageMetaSearch.text())
                    })?;
                    Ok(ReplCommand::Search(kw.clone()))
                }
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    i18n::format_repl_unknown_meta_sub(other),
                )),
            }
        }

        "sql" => {
            let sub = tokens
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let rest = strip_two_word_prefix(line);
            if rest.is_empty() {
                return Err(CliError::usage("EMPTY_SQL", CliMsg::EmptySql.text()));
            }
            match sub.as_str() {
                "query" => Ok(ReplCommand::SqlQuery(rest)),
                "exec" => Ok(ReplCommand::SqlExec(rest)),
                "explain" => Ok(ReplCommand::SqlExplain(rest)),
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    i18n::format_repl_unknown_sql_sub(other),
                )),
            }
        }

        other if other.starts_with('\\') => Err(CliError::usage(
            "UNKNOWN_COMMAND",
            i18n::format_repl_unknown_meta_command(other),
        )),

        _ => Ok(ReplCommand::RawSql(line.to_string())),
    }
}

/// Returns `true` when the accumulated SQL buffer terminates with a semicolon `;`
/// outside string literals (including `\'`, PG `E'...'`, PG `$$...$$`, Oracle `q'[...]'`),
/// quoted identifiers (`"..."`, `` `...` ``, `[...]`), and SQL comments.
pub fn sql_statement_complete(sql: &str) -> bool {
    sql_statement_complete_for_db(sql, None)
}

/// Dialect-aware variant of [`sql_statement_complete`] that honors standard SQL `'...'`
/// (no backslash escaping on PostgreSQL/SQLite/Oracle/SQL Server/DM/OB-Oracle/H2),
/// PG `E'...'` escape literals, MySQL `--` whitespace & `#` comment rules, and nested
/// block comments on PostgreSQL/SQL Server/ClickHouse.
pub fn sql_statement_complete_for_db(sql: &str, db_type: Option<&str>) -> bool {
    let escape_backslash = dialect_escapes_backslash(db_type);
    let is_mysql = dialect_is_mysql_family(db_type);
    let nested_block_comments = dialect_supports_nested_block_comments(db_type);
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut last_sig: Option<u8> = None;

    while i < len {
        let ch = bytes[i];
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment -- (MySQL/MariaDB requires whitespace, control char, or EOF after `--`)
        if ch == b'-'
            && i + 1 < len
            && bytes[i + 1] == b'-'
            && (!is_mysql
                || i + 2 >= len
                || bytes[i + 2].is_ascii_whitespace()
                || bytes[i + 2].is_ascii_control())
        {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // MySQL/MariaDB `#` line comment
        if is_mysql && ch == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */ (supports nesting for PG/MSSQL/ClickHouse)
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut cdepth = 1usize;
            while i < len && cdepth > 0 {
                if nested_block_comments && bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*'
                {
                    cdepth += 1;
                    i += 2;
                    continue;
                }
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    cdepth -= 1;
                    i += 2;
                    continue;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            if cdepth > 0 {
                return false;
            }
            continue;
        }
        // Oracle alternative quoting literal `q'[...]'` / `nq'(...)'`
        if matches!(ch, b'q' | b'Q' | b'n' | b'N') {
            if let Some(q_end) = match_oracle_q_quote(bytes, i) {
                i = q_end;
                last_sig = Some(b'\'');
                continue;
            }
            // Unterminated Oracle q-quote literal keeps buffer incomplete
            let q_pos = if matches!(ch, b'n' | b'N')
                && i + 1 < len
                && matches!(bytes[i + 1], b'q' | b'Q')
            {
                Some(i + 1)
            } else if matches!(ch, b'q' | b'Q') {
                Some(i)
            } else {
                None
            };
            if let Some(qp) = q_pos
                && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
                && qp + 2 < len
                && bytes[qp + 1] == b'\''
                && !bytes[qp + 2].is_ascii_whitespace()
            {
                return false;
            }
        }
        // PostgreSQL `E'...'` / `e'...'` escape string literal (always honors `\'`, `\\`, `''`)
        if is_pg_escape_string_start(bytes, i, db_type) {
            i += 2;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    let next_len = sql[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + next_len;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            if !closed {
                return false;
            }
            last_sig = Some(b'\'');
            continue;
        }
        // Single-quoted string (supports ''; supports \' / \\ only for backslash-escaping dialects)
        if ch == b'\'' {
            i += 1;
            let mut closed = false;
            while i < len {
                if escape_backslash && bytes[i] == b'\\' && i + 1 < len {
                    let next_len = sql[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + next_len;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            if !closed {
                return false;
            }
            last_sig = Some(b'\'');
            continue;
        }
        // Double-quoted or backtick-quoted identifier
        if ch == b'"' || ch == b'`' {
            let quote = ch;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == quote {
                    i += 1;
                    if i < len && bytes[i] == quote {
                        i += 1;
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            if !closed {
                return false;
            }
            last_sig = Some(quote);
            continue;
        }
        // SQL Server bracket identifier `[...]`
        if ch == b'[' {
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b']' {
                    i += 1;
                    if i < len && bytes[i] == b']' {
                        i += 1;
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            if !closed {
                return false;
            }
            last_sig = Some(b']');
            continue;
        }
        // PostgreSQL dollar-quoted string (`$$...$$`, `$tag$...$tag$`)
        if ch == b'$'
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
            let Some(end_pos) = found_end else {
                return false;
            };
            i = end_pos;
            last_sig = Some(b'$');
            continue;
        }

        last_sig = Some(ch);
        let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    last_sig == Some(b';')
}

struct ReplLexTok {
    word: String,
    depth: usize,
    followed_by_lparen: bool,
    preceded_by_dot: bool,
}

/// Returns `true` if every SQL statement in `sql` is a read-only query, properly skipping
/// leading/inline `--` and `/* */` comments, string literals, quoted identifiers, and dollar-quotes,
/// while rejecting data-modifying CTEs, `EXPLAIN ANALYZE <DML>`, `FOR UPDATE`, `EXEC('...')`,
/// and multi-statement writes.
pub fn is_readonly_sql_statement(sql: &str) -> bool {
    is_readonly_sql_statement_for_db(sql, None)
}

/// Dialect-aware variant of [`is_readonly_sql_statement`] honoring standard SQL `'...'`
/// (no backslash escaping on PG/SQLite/Oracle/MSSQL/DM/OB-Oracle/H2), PG `E'...'`,
/// MySQL/MariaDB `/*!...*/` & `/*M!...*/`, MySQL `--` whitespace & `#` comment rules,
/// and nested block comments on PG/MSSQL/ClickHouse.
pub fn is_readonly_sql_statement_for_db(sql: &str, db_type: Option<&str>) -> bool {
    let statements = tokenize_statements_for_db(sql, db_type);
    if statements.is_empty() {
        return false;
    }
    statements
        .iter()
        .all(|stmt| is_single_statement_readonly(stmt))
}

fn is_single_statement_readonly(tokens: &[ReplLexTok]) -> bool {
    let top: Vec<&ReplLexTok> = tokens.iter().filter(|t| t.depth == 0).collect();
    let Some(first) = top.first().map(|t| t.word.as_str()) else {
        return false;
    };
    let second = top.get(1).map(|t| t.word.as_str()).unwrap_or("");

    match first {
        "EXPLAIN" | "DESCRIBE" | "DESC" => {
            if first == "EXPLAIN" && second == "PLAN" {
                // Oracle `EXPLAIN PLAN FOR ...` writes to PLAN_TABLE.
                return false;
            }
            if let Some(inner_idx) = explain_analyze_inner_index(tokens) {
                if inner_idx >= tokens.len() {
                    return false;
                }
                return is_single_statement_readonly(&tokens[inner_idx..]);
            }
            true
        }
        "SELECT" | "WITH" | "VALUES" | "SHOW" => {
            if has_write_keyword(tokens) {
                return false;
            }
            if matches!(first, "SELECT" | "WITH")
                && tokens
                    .iter()
                    .any(|t| t.word == "INTO" && !t.preceded_by_dot)
            {
                return false;
            }
            if tokens.windows(2).any(|w| {
                !w[0].preceded_by_dot
                    && ((w[0].word == "FOR"
                        && matches!(w[1].word.as_str(), "UPDATE" | "SHARE" | "NO" | "KEY"))
                        || (w[0].word == "LOCK" && w[1].word == "IN"))
            }) {
                return false;
            }
            true
        }
        _ => false,
    }
}

fn explain_analyze_inner_index(tokens: &[ReplLexTok]) -> Option<usize> {
    let mut has_analyze = false;
    let mut inner_idx = None;
    for (idx, tok) in tokens.iter().enumerate().skip(1) {
        if tok.depth == 1 {
            if matches!(tok.word.as_str(), "ANALYZE" | "ANALYSE") {
                let next_false = tokens.get(idx + 1).is_some_and(|n| {
                    n.depth == 1 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0")
                });
                if !next_false {
                    has_analyze = true;
                }
            }
            continue;
        }
        if tok.depth == 0 {
            if matches!(tok.word.as_str(), "ANALYZE" | "ANALYSE") {
                let next_false = tokens.get(idx + 1).is_some_and(|n| {
                    n.depth == 0 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0")
                });
                if !next_false {
                    has_analyze = true;
                }
                continue;
            }
            if matches!(
                tok.word.as_str(),
                "SELECT"
                    | "WITH"
                    | "VALUES"
                    | "TABLE"
                    | "INSERT"
                    | "UPDATE"
                    | "DELETE"
                    | "REPLACE"
                    | "MERGE"
                    | "CREATE"
                    | "ALTER"
                    | "DROP"
                    | "TRUNCATE"
                    | "GRANT"
                    | "REVOKE"
                    | "DENY"
                    | "CALL"
                    | "EXEC"
                    | "EXECUTE"
                    | "DO"
            ) {
                inner_idx = Some(idx);
                break;
            }
        }
    }
    if !has_analyze {
        return None;
    }
    Some(inner_idx.unwrap_or(tokens.len()))
}

fn has_write_keyword(tokens: &[ReplLexTok]) -> bool {
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.preceded_by_dot {
            continue;
        }
        let prev = idx.checked_sub(1).map(|p| tokens[p].word.as_str());
        match tok.word.as_str() {
            // Only scalar string functions `REPLACE(...)` and MySQL `INSERT(...)` get paren exemption.
            // Never exempt `EXEC`/`EXECUTE`/`CALL` (e.g. T-SQL `EXEC('...')`) or DML/DDL verbs.
            "INSERT" | "REPLACE" if !tok.followed_by_lparen => return true,
            "DELETE" | "MERGE" | "BULK" | "UPSERT" | "DROP" | "ALTER" | "TRUNCATE" | "CREATE"
            | "GRANT" | "REVOKE" | "DENY" | "CALL" | "EXEC" | "EXECUTE" => {
                return true;
            }
            "UPDATE" if !matches!(prev, Some("FOR" | "KEY")) => return true,
            "SHUTDOWN" | "DBCC" | "RECONFIGURE" | "WAITFOR" | "WRITETEXT" | "UPDATETEXT"
            | "CHECKPOINT" | "KILL" | "ATTACH" | "DETACH"
                if tok.depth == 0 =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn tokenize_statements_for_db(sql: &str, db_type: Option<&str>) -> Vec<Vec<ReplLexTok>> {
    let escape_backslash = dialect_escapes_backslash(db_type);
    let is_mysql = dialect_is_mysql_family(db_type);
    let nested_block_comments = dialect_supports_nested_block_comments(db_type);
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut in_exec_comment = false;
    let mut prev_was_dot = false;
    let mut statements = Vec::new();
    let mut current = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if in_exec_comment && b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
            in_exec_comment = false;
            i += 2;
            continue;
        }
        // Line comment -- (MySQL/MariaDB requires whitespace, control char, or EOF after `--`)
        if b == b'-'
            && i + 1 < len
            && bytes[i + 1] == b'-'
            && (!is_mysql
                || i + 2 >= len
                || bytes[i + 2].is_ascii_whitespace()
                || bytes[i + 2].is_ascii_control())
        {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // MySQL/MariaDB `#` line comment
        if is_mysql && b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            // MySQL executable comment `/*!50000 ... */` and MariaDB `/*M!100201 ... */`:
            // scan inner tokens rather than skipping!
            if i + 2 < len && bytes[i + 2] == b'!' {
                i += 3;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                in_exec_comment = true;
                continue;
            }
            if i + 3 < len && matches!(bytes[i + 2], b'M' | b'm') && bytes[i + 3] == b'!' {
                i += 4;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                in_exec_comment = true;
                continue;
            }
            i += 2;
            let mut cdepth = 1usize;
            while i < len && cdepth > 0 {
                if nested_block_comments && bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*'
                {
                    cdepth += 1;
                    i += 2;
                    continue;
                }
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    cdepth -= 1;
                    i += 2;
                    continue;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        if matches!(b, b'q' | b'Q' | b'n' | b'N')
            && let Some(q_end) = match_oracle_q_quote(bytes, i)
        {
            prev_was_dot = false;
            i = q_end;
            continue;
        }
        if is_pg_escape_string_start(bytes, i, db_type) {
            prev_was_dot = false;
            i += 2;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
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
            continue;
        }
        if b == b'\'' {
            prev_was_dot = false;
            i += 1;
            while i < len {
                if escape_backslash && bytes[i] == b'\\' && i + 1 < len {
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
            continue;
        }
        if b == b'"' || b == b'`' {
            prev_was_dot = false;
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        if b == b'[' {
            prev_was_dot = false;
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
            continue;
        }
        if b == b'$'
            && let Some(tag_end) = match_dollar_tag(bytes, i)
        {
            prev_was_dot = false;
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
            continue;
        }
        if b == b'.' {
            prev_was_dot = true;
            i += 1;
            continue;
        }
        if b == b'(' {
            prev_was_dot = false;
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            prev_was_dot = false;
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if b == b';' && depth == 0 {
            prev_was_dot = false;
            if !current.is_empty() {
                statements.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            let preceded_by_dot = prev_was_dot;
            prev_was_dot = false;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let mut lookahead = i;
            while lookahead < len && bytes[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            current.push(ReplLexTok {
                word: sql[start..i].to_ascii_uppercase(),
                depth,
                followed_by_lparen: lookahead < len && bytes[lookahead] == b'(',
                preceded_by_dot,
            });
            continue;
        }
        if b.is_ascii_digit() {
            prev_was_dot = false;
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            current.push(ReplLexTok {
                word: sql[start..i].to_string(),
                depth,
                followed_by_lparen: false,
                preceded_by_dot: false,
            });
            continue;
        }
        prev_was_dot = false;
        let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    if !current.is_empty() {
        statements.push(current);
    }
    statements
}

fn strip_two_word_prefix(line: &str) -> String {
    let trimmed = line.trim_start();
    let mut rest = trimmed;
    for _ in 0..2 {
        let after_word = rest
            .find(char::is_whitespace)
            .map(|idx| &rest[idx..])
            .unwrap_or("");
        rest = after_word.trim_start();
    }
    rest.trim_end_matches(';').trim().to_string()
}

/// Interactive confirmation prompt abstraction for REPL safety confirmations
/// (production connection name confirmation and unscoped mutation secondary confirmation).
pub trait ReplPrompter {
    fn is_interactive(&self) -> bool;
    fn prompt_line(&mut self, prompt: &str) -> CliResult<Option<String>>;
}

struct EditorPrompter<'a> {
    editor: &'a mut DefaultEditor,
    interactive: bool,
    locale: Locale,
}

impl ReplPrompter for EditorPrompter<'_> {
    fn is_interactive(&self) -> bool {
        self.interactive
    }

    fn prompt_line(&mut self, prompt: &str) -> CliResult<Option<String>> {
        match self.editor.readline(prompt) {
            Ok(line) => Ok(Some(line)),
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => Ok(None),
            Err(err) => Err(CliError::execution(
                "REPL_IO_ERROR",
                i18n::format_repl_confirm_read_failed(err, self.locale),
            )),
        }
    }
}

pub async fn run_repl(base_ctx: &CommandContext, args: &ReplArgs) -> CliResult<()> {
    let info = base_ctx.client.probe_system_info(true).await?;
    let mut ctx = base_ctx.clone();
    let mut state = ReplState::new(&ctx.client.instance.label, ctx.format);

    if let Some(conn_ref) = args.connection.as_deref() {
        let conn = resolve_connection(&ctx.client, conn_ref).await?;
        state.schema = args.schema.clone().or_else(|| conn.default_schema.clone());
        state.active_tx = tx_status(&ctx, &conn.id.to_string()).await.ok().flatten();
        state.connection = Some(conn);
    } else if let Some(s) = &args.schema {
        state.schema = Some(s.clone());
    }

    let locale = ctx.locale();
    if !ctx.quiet {
        let target = if ctx.client.instance.source == InstanceSource::Desktop {
            format!(
                "{} ({})",
                CliMsg::ReplDesktopLabel.get(locale),
                ctx.client.instance.url
            )
        } else {
            format!(
                "{} ({})",
                ctx.client.instance.label, ctx.client.instance.url
            )
        };
        println!("ZQL {} · {target}", info.version);
        println!("{}", CliMsg::ReplBannerHint.get(locale));
    }

    let history_path = resolve_history_path_with(&ctx.env, None);
    let mut editor = DefaultEditor::new().map_err(|err| {
        CliError::execution(
            "REPL_INIT_FAILED",
            i18n::format_repl_init_failed(err, locale),
        )
    })?;
    let _ = editor.load_history(&history_path);
    let is_interactive = std::io::stdin().is_terminal();

    loop {
        let prompt = state.prompt();
        match editor.readline(&prompt) {
            Ok(line) => {
                if state.buffer.is_empty() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    match parse_repl_command(trimmed) {
                        Ok(ReplCommand::RawSql(part)) => {
                            state.buffer.push_str(&part);
                            let db_type = state.connection.as_ref().map(|c| c.db_type.as_str());
                            if !sql_statement_complete_for_db(&state.buffer, db_type) {
                                state.buffer.push('\n');
                                continue;
                            }
                            let full_sql = std::mem::take(&mut state.buffer);
                            let _ = editor.add_history_entry(&full_sql);
                            let mut prompter = EditorPrompter {
                                editor: &mut editor,
                                interactive: is_interactive,
                                locale,
                            };
                            if let Err(err) =
                                execute_raw_sql(&ctx, &mut state, &full_sql, &mut prompter).await
                            {
                                eprintln!("{}", format_error_output(&err, ctx.format));
                            }
                        }
                        Ok(cmd) => {
                            let _ = editor.add_history_entry(trimmed);
                            let mut prompter = EditorPrompter {
                                editor: &mut editor,
                                interactive: is_interactive,
                                locale,
                            };
                            match dispatch_repl_command_with_prompter(
                                &mut ctx,
                                &mut state,
                                cmd,
                                &mut prompter,
                            )
                            .await
                            {
                                Ok(true) => {}
                                Ok(false) => break,
                                Err(err) => {
                                    eprintln!("{}", format_error_output(&err, ctx.format));
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("{}", format_error_output(&err, ctx.format));
                        }
                    }
                } else {
                    state.buffer.push_str(&line);
                    let db_type = state.connection.as_ref().map(|c| c.db_type.as_str());
                    if sql_statement_complete_for_db(&state.buffer, db_type) {
                        let full_sql = std::mem::take(&mut state.buffer);
                        let _ = editor.add_history_entry(&full_sql);
                        let mut prompter = EditorPrompter {
                            editor: &mut editor,
                            interactive: is_interactive,
                            locale,
                        };
                        if let Err(err) =
                            execute_raw_sql(&ctx, &mut state, &full_sql, &mut prompter).await
                        {
                            eprintln!("{}", format_error_output(&err, ctx.format));
                        }
                    } else {
                        state.buffer.push('\n');
                    }
                }
            }
            Err(ReadlineError::Interrupted) => {
                if !state.buffer.is_empty() {
                    state.buffer.clear();
                    eprintln!("{}", CliMsg::ReplBufferCleared.get(locale));
                } else {
                    break;
                }
            }
            Err(ReadlineError::Eof) => break,
            Err(err) => {
                eprintln!("[REPL_IO_ERROR] {err}");
                break;
            }
        }
    }

    save_history_secure(&mut editor, &history_path);
    Ok(())
}

/// Persist REPL history atomically in `rustyline` `#V2` format with restrictive Unix permissions
/// (`0700` dir, `0600` file), without invoking `rustyline::Editor::save_history` (which mutates
/// process-global `umask(0o177)` and causes concurrent directory creation races).
pub fn save_history_secure(editor: &mut DefaultEditor, history_path: &Path) {
    let parent = history_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let mut payload = String::from("#V2\n");
    for entry in editor.history().iter() {
        for ch in entry.chars() {
            match ch {
                '\\' => payload.push_str(r"\\"),
                '\n' => payload.push_str(r"\n"),
                other => payload.push(other),
            }
        }
        payload.push('\n');
    }

    let file_name = history_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("history.txt");
    let temp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_res = (|| -> std::io::Result<()> {
        let mut open_opts = OpenOptions::new();
        open_opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open_opts.mode(0o600);
        }
        let mut file = open_opts.open(&temp_path)?;
        file.write_all(payload.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, history_path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&temp_path);
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(history_path, fs::Permissions::from_mode(0o600));
        }
    }
}

/// Dispatch a parsed REPL command with interactive/non-interactive confirmation support for
/// `prod` connections and unscoped mutations. Exposed for unit and integration testing.
pub async fn dispatch_repl_command_with_prompter(
    ctx: &mut CommandContext,
    state: &mut ReplState,
    cmd: ReplCommand,
    prompter: &mut dyn ReplPrompter,
) -> CliResult<bool> {
    let locale = ctx.locale();
    match cmd {
        ReplCommand::Empty => Ok(true),
        ReplCommand::Quit => Ok(false),
        ReplCommand::Help => {
            println!("{}", i18n::format_repl_help(locale));
            Ok(true)
        }
        ReplCommand::Status => {
            handle_status(ctx).await?;
            Ok(true)
        }
        ReplCommand::ConnLs => {
            handle_conn_ls(ctx).await?;
            Ok(true)
        }
        ReplCommand::ConnUse(target) => {
            let conn = resolve_connection(&ctx.client, &target).await?;
            state.schema = conn.default_schema.clone();
            state.active_tx = tx_status(ctx, &conn.id.to_string()).await.ok().flatten();
            println!(
                "{}",
                i18n::format_repl_selected_conn(
                    &conn.name,
                    conn.id,
                    &conn.db_type,
                    &conn.environment,
                    locale,
                )
            );
            state.connection = Some(conn);
            Ok(true)
        }
        ReplCommand::ConnInfo(target) => {
            let conn_ref = require_conn_or(state, target.as_deref(), locale)?;
            handle_conn_info(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::ConnTest(target) => {
            let conn_ref = require_conn_or(state, target.as_deref(), locale)?;
            handle_conn_test(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::SchemaShow => {
            match &state.schema {
                Some(s) => println!("{}", i18n::format_repl_active_schema(s, locale)),
                None => println!("{}", CliMsg::ReplSchemaDefault.get(locale)),
            }
            Ok(true)
        }
        ReplCommand::SchemaList => {
            let conn_ref = require_conn(state, locale)?;
            handle_meta_namespaces(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::SchemaSet(name) => {
            state.schema = Some(name.clone());
            println!("{}", i18n::format_repl_schema_set(&name, locale));
            Ok(true)
        }
        ReplCommand::SchemaClear => {
            state.schema = None;
            println!("{}", CliMsg::ReplSchemaCleared.get(locale));
            Ok(true)
        }
        ReplCommand::Tables { schema, keyword } => {
            let conn_ref = require_conn(state, locale)?;
            let eff_schema = schema.as_deref().or(state.schema.as_deref());
            handle_meta_objects(
                ctx,
                &conn_ref,
                eff_schema,
                None,
                keyword.as_deref(),
                None,
                None,
            )
            .await?;
            Ok(true)
        }
        ReplCommand::Describe(obj) => {
            let conn_ref = require_conn(state, locale)?;
            handle_meta_describe(ctx, &conn_ref, &obj, state.schema.as_deref()).await?;
            Ok(true)
        }
        ReplCommand::Ddl(obj) => {
            let conn_ref = require_conn(state, locale)?;
            handle_meta_ddl(ctx, &conn_ref, &obj, state.schema.as_deref()).await?;
            Ok(true)
        }
        ReplCommand::Search(kw) => {
            let conn_ref = require_conn(state, locale)?;
            handle_meta_search(ctx, &conn_ref, &kw, state.schema.as_deref(), None).await?;
            Ok(true)
        }
        ReplCommand::FormatShow => {
            println!("{}", i18n::format_repl_output_format(state.format, locale));
            Ok(true)
        }
        ReplCommand::FormatSet(fmt) => {
            state.format = fmt;
            ctx.format = fmt;
            println!("{}", i18n::format_repl_output_format_set(fmt, locale));
            Ok(true)
        }
        ReplCommand::TxBegin => {
            let conn_ref = require_conn(state, locale)?;
            let schema = state.schema.clone();
            let conn_name = state.connection.as_ref().map(|c| c.name.as_str());
            let ctx_ref: &CommandContext = &*ctx;
            let tx = execute_with_repl_confirmations(
                locale,
                conn_name,
                false,
                prompter,
                |confirm_prod, _| {
                    let conn_ref = conn_ref.clone();
                    let schema = schema.clone();
                    async move {
                        tx_begin(
                            ctx_ref,
                            &conn_ref,
                            schema.as_deref(),
                            confirm_prod.as_deref(),
                        )
                        .await
                    }
                },
            )
            .await?;
            println!("{}", i18n::format_repl_tx_started(&tx.id, locale));
            state.active_tx = Some(tx);
            Ok(true)
        }
        ReplCommand::TxStatus => {
            let conn_ref = require_conn(state, locale)?;
            let tx = tx_status(ctx, &conn_ref).await?;
            state.active_tx = tx.clone();
            match tx {
                Some(t) => println!(
                    "{}",
                    i18n::format_repl_tx_active(
                        &t.id,
                        t.statement_count,
                        t.schema_name.as_deref().unwrap_or("-"),
                        locale,
                    )
                ),
                None => println!("{}", CliMsg::NoActiveTransaction.get(locale)),
            }
            Ok(true)
        }
        ReplCommand::TxCommit => {
            let tx_id = state
                .active_tx
                .as_ref()
                .map(|t| t.id.clone())
                .ok_or_else(|| {
                    CliError::usage(
                        "NO_ACTIVE_TRANSACTION",
                        CliMsg::NoActiveTransactionToCommit.get(locale),
                    )
                })?;
            match tx_commit(ctx, &tx_id).await {
                Ok(_) => {
                    state.active_tx = None;
                    println!("{}", i18n::format_repl_tx_committed(&tx_id, locale));
                    Ok(true)
                }
                Err(err) => {
                    if matches!(
                        err.code.as_str(),
                        "TRANSACTION_NOT_FOUND" | "TRANSACTION_NOT_OWNED"
                    ) {
                        state.active_tx = None;
                    }
                    Err(err)
                }
            }
        }
        ReplCommand::TxRollback => {
            let tx_id = state
                .active_tx
                .as_ref()
                .map(|t| t.id.clone())
                .ok_or_else(|| {
                    CliError::usage(
                        "NO_ACTIVE_TRANSACTION",
                        CliMsg::NoActiveTransactionToRollback.get(locale),
                    )
                })?;
            match tx_rollback(ctx, &tx_id).await {
                Ok(_) => {
                    state.active_tx = None;
                    println!("{}", i18n::format_repl_tx_rolled_back(&tx_id, locale));
                    Ok(true)
                }
                Err(err) => {
                    if matches!(
                        err.code.as_str(),
                        "TRANSACTION_NOT_FOUND" | "TRANSACTION_NOT_OWNED"
                    ) {
                        state.active_tx = None;
                    }
                    Err(err)
                }
            }
        }
        ReplCommand::SqlQuery(sql) => {
            let conn_ref = require_conn(state, locale)?;
            let schema = state.schema.clone();
            let conn_name = state.connection.as_ref().map(|c| c.name.as_str());
            let ctx_ref: &CommandContext = &*ctx;
            execute_with_repl_confirmations(
                locale,
                conn_name,
                false,
                prompter,
                |confirm_prod, _| {
                    let conn_ref = conn_ref.clone();
                    let sql = sql.clone();
                    let schema = schema.clone();
                    async move {
                        execute_sql_query_inner(
                            ctx_ref,
                            &conn_ref,
                            &sql,
                            schema.as_deref(),
                            None,
                            None,
                            None,
                            confirm_prod.as_deref(),
                        )
                        .await
                    }
                },
            )
            .await?;
            Ok(true)
        }
        ReplCommand::SqlExec(sql) => {
            let conn_ref = require_conn(state, locale)?;
            let schema = state.schema.clone();
            let conn_name = state.connection.as_ref().map(|c| c.name.as_str());
            let ctx_ref: &CommandContext = &*ctx;
            execute_with_repl_confirmations(
                locale,
                conn_name,
                true,
                prompter,
                |confirm_prod, confirm_unscoped| {
                    let conn_ref = conn_ref.clone();
                    let sql = sql.clone();
                    let schema = schema.clone();
                    async move {
                        execute_sql_exec_inline(
                            ctx_ref,
                            &conn_ref,
                            &sql,
                            schema.as_deref(),
                            confirm_prod.as_deref(),
                            confirm_unscoped,
                        )
                        .await
                    }
                },
            )
            .await?;
            Ok(true)
        }
        ReplCommand::SqlExplain(sql) => {
            let conn_ref = require_conn(state, locale)?;
            let schema = state.schema.clone();
            let conn_name = state.connection.as_ref().map(|c| c.name.as_str());
            let ctx_ref: &CommandContext = &*ctx;
            execute_with_repl_confirmations(
                locale,
                conn_name,
                false,
                prompter,
                |confirm_prod, _| {
                    let conn_ref = conn_ref.clone();
                    let sql = sql.clone();
                    let schema = schema.clone();
                    async move {
                        execute_sql_explain_inner(
                            ctx_ref,
                            &conn_ref,
                            &sql,
                            schema.as_deref(),
                            confirm_prod.as_deref(),
                        )
                        .await
                    }
                },
            )
            .await?;
            Ok(true)
        }
        ReplCommand::RawSql(sql) => {
            execute_raw_sql(ctx, state, &sql, prompter).await?;
            Ok(true)
        }
    }
}

async fn execute_raw_sql(
    ctx: &CommandContext,
    state: &mut ReplState,
    raw: &str,
    prompter: &mut dyn ReplPrompter,
) -> CliResult<()> {
    let locale = ctx.locale();
    let conn_ref = require_conn(state, locale)?;
    let trimmed = raw.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let conn_name = state.connection.as_ref().map(|c| c.name.clone());
    let db_type = state.connection.as_ref().map(|c| c.db_type.clone());
    if let Some(tx_id) = state.active_tx.as_ref().map(|t| t.id.clone()) {
        let res = execute_with_repl_confirmations(
            locale,
            conn_name.as_deref(),
            true,
            prompter,
            |_, confirm_unscoped| {
                let tx_id = tx_id.clone();
                let trimmed = trimmed.to_string();
                async move { tx_exec(ctx, &tx_id, &trimmed, None, confirm_unscoped).await }
            },
        )
        .await;
        if let Err(ref err) = res
            && matches!(
                err.code.as_str(),
                "TRANSACTION_NOT_FOUND" | "TRANSACTION_NOT_OWNED"
            )
        {
            state.active_tx = None;
        }
        res
    } else if is_readonly_sql_statement_for_db(trimmed, db_type.as_deref()) {
        let schema = state.schema.clone();
        execute_with_repl_confirmations(
            locale,
            conn_name.as_deref(),
            false,
            prompter,
            |confirm_prod, _| {
                let conn_ref = conn_ref.clone();
                let trimmed = trimmed.to_string();
                let schema = schema.clone();
                async move {
                    execute_sql_query_inner(
                        ctx,
                        &conn_ref,
                        &trimmed,
                        schema.as_deref(),
                        None,
                        None,
                        None,
                        confirm_prod.as_deref(),
                    )
                    .await
                }
            },
        )
        .await
    } else {
        let schema = state.schema.clone();
        execute_with_repl_confirmations(
            locale,
            conn_name.as_deref(),
            true,
            prompter,
            |confirm_prod, confirm_unscoped| {
                let conn_ref = conn_ref.clone();
                let trimmed = trimmed.to_string();
                let schema = schema.clone();
                async move {
                    execute_sql_exec_inline(
                        ctx,
                        &conn_ref,
                        &trimmed,
                        schema.as_deref(),
                        confirm_prod.as_deref(),
                        confirm_unscoped,
                    )
                    .await
                }
            },
        )
        .await
    }
}

async fn execute_with_repl_confirmations<T, F, Fut>(
    locale: Locale,
    fallback_conn_name: Option<&str>,
    allow_unscoped: bool,
    prompter: &mut dyn ReplPrompter,
    mut run: F,
) -> CliResult<T>
where
    F: FnMut(Option<String>, bool) -> Fut,
    Fut: Future<Output = CliResult<T>>,
{
    let mut confirm_prod: Option<String> = None;
    let mut confirm_unscoped = false;

    loop {
        match run(confirm_prod.clone(), confirm_unscoped).await {
            Ok(val) => return Ok(val),
            Err(err)
                if err.code == "PRODUCTION_CONFIRMATION_REQUIRED" && confirm_prod.is_none() =>
            {
                let expected = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("confirmationText"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or(fallback_conn_name)
                    .unwrap_or("<connection-name>")
                    .to_string();

                if !prompter.is_interactive() {
                    let mut out = CliError::execution(
                        "PRODUCTION_CONFIRMATION_REQUIRED",
                        i18n::format_repl_confirm_prod_non_interactive(&expected, locale),
                    );
                    if let Some(details) = err.details {
                        out = out.with_details(details);
                    }
                    return Err(out);
                }

                eprintln!(
                    "{}",
                    i18n::format_repl_confirm_prod_notice(&expected, locale)
                );
                let prompt = i18n::format_repl_confirm_prod_prompt(&expected, locale);
                let Some(typed) = prompter.prompt_line(&prompt)? else {
                    return Err(CliError::usage(
                        "CONFIRMATION_CANCELLED",
                        CliMsg::ReplConfirmationCancelled.get(locale),
                    ));
                };
                let trimmed = typed.trim();
                if trimmed.is_empty() {
                    return Err(CliError::usage(
                        "CONFIRMATION_CANCELLED",
                        CliMsg::ReplConfirmationCancelled.get(locale),
                    ));
                }
                if trimmed != expected {
                    return Err(CliError::usage(
                        "PRODUCTION_CONFIRMATION_MISMATCH",
                        i18n::format_repl_confirm_prod_mismatch(&expected, locale),
                    ));
                }
                confirm_prod = Some(expected);
            }
            Err(err)
                if err.code == "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED"
                    && allow_unscoped
                    && !confirm_unscoped =>
            {
                if !prompter.is_interactive() {
                    let mut out = CliError::usage(
                        "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED",
                        CliMsg::ReplConfirmUnscopedNonInteractive.get(locale),
                    );
                    if let Some(details) = err.details {
                        out = out.with_details(details);
                    }
                    return Err(out);
                }

                let statements: Vec<String> = err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("statements"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();

                eprintln!(
                    "{}",
                    i18n::format_repl_confirm_unscoped_notice(statements.len().max(1), locale)
                );
                for stmt in &statements {
                    eprintln!("  - {stmt}");
                }

                let prompt = CliMsg::ReplConfirmUnscopedPrompt.get(locale);
                let Some(answer) = prompter.prompt_line(prompt)? else {
                    return Err(CliError::usage(
                        "CONFIRMATION_CANCELLED",
                        CliMsg::ReplConfirmationCancelled.get(locale),
                    ));
                };
                if !answer.trim().eq_ignore_ascii_case("yes") {
                    return Err(CliError::usage(
                        "CONFIRMATION_CANCELLED",
                        CliMsg::ReplConfirmationCancelled.get(locale),
                    ));
                }
                confirm_unscoped = true;
            }
            Err(err) => return Err(err),
        }
    }
}

fn require_conn(state: &ReplState, locale: Locale) -> CliResult<String> {
    state
        .connection
        .as_ref()
        .map(|c| c.id.to_string())
        .ok_or_else(|| {
            CliError::usage("MISSING_CONNECTION", CliMsg::ReplNoConnSelected.get(locale))
        })
}

fn require_conn_or(state: &ReplState, explicit: Option<&str>, locale: Locale) -> CliResult<String> {
    if let Some(target) = explicit {
        return Ok(target.to_string());
    }
    require_conn(state, locale)
}
