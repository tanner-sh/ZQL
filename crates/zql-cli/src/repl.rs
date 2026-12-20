use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;
use std::path::Path;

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
use crate::commands::{CommandContext, match_dollar_tag, resolve_connection};
use crate::config::profiles::resolve_history_path_with;
use crate::errors::{CliError, CliResult};
use crate::format::format_error_output;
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
                        CliError::usage("MISSING_CONNECTION", "Usage: \\conn use <name|id>")
                    })?;
                    Ok(ReplCommand::ConnUse(target.clone()))
                }
                "info" => Ok(ReplCommand::ConnInfo(tokens.get(2).cloned())),
                "test" => Ok(ReplCommand::ConnTest(tokens.get(2).cloned())),
                _ if cmd == "\\conn" => Ok(ReplCommand::ConnUse(sub.clone())),
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    format!("Unknown conn subcommand '{other}' (expected: ls, use, info, test)."),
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
                CliError::usage("MISSING_OBJECT", "Usage: \\describe <object>")
            })?;
            Ok(ReplCommand::Describe(target.clone()))
        }

        "\\ddl" => {
            let target = tokens
                .get(1)
                .ok_or_else(|| CliError::usage("MISSING_OBJECT", "Usage: \\ddl <object>"))?;
            Ok(ReplCommand::Ddl(target.clone()))
        }

        "\\search" => {
            let kw = tokens
                .get(1)
                .ok_or_else(|| CliError::usage("MISSING_KEYWORD", "Usage: \\search <keyword>"))?;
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
                format!("Unknown \\tx subcommand '{other}' (expected: begin, status, commit, rollback)."),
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
                        CliError::usage("MISSING_OBJECT", "Usage: meta describe <object>")
                    })?;
                    Ok(ReplCommand::Describe(target.clone()))
                }
                "ddl" => {
                    let target = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_OBJECT", "Usage: meta ddl <object>")
                    })?;
                    Ok(ReplCommand::Ddl(target.clone()))
                }
                "search" => {
                    let kw = tokens.get(2).ok_or_else(|| {
                        CliError::usage("MISSING_KEYWORD", "Usage: meta search <keyword>")
                    })?;
                    Ok(ReplCommand::Search(kw.clone()))
                }
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    format!("Unknown meta subcommand '{other}'."),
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
                return Err(CliError::usage("EMPTY_SQL", "SQL statement cannot be empty."));
            }
            match sub.as_str() {
                "query" => Ok(ReplCommand::SqlQuery(rest)),
                "exec" => Ok(ReplCommand::SqlExec(rest)),
                "explain" => Ok(ReplCommand::SqlExplain(rest)),
                other => Err(CliError::usage(
                    "UNKNOWN_SUBCOMMAND",
                    format!("Unknown sql subcommand '{other}' (expected: query, exec, explain)."),
                )),
            }
        }

        other if other.starts_with('\\') => Err(CliError::usage(
            "UNKNOWN_COMMAND",
            format!("Unknown meta-command '{other}'. Type \\help for available commands."),
        )),

        _ => Ok(ReplCommand::RawSql(line.to_string())),
    }
}

/// Returns `true` when the accumulated SQL buffer terminates with a semicolon `;`
/// outside string literals (including `\'` and PG `$$...$$`), quoted identifiers
/// (`"..."` and `` `...` ``), and SQL comments.
pub fn sql_statement_complete(sql: &str) -> bool {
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
        // Line comment --
        if ch == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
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
                return false;
            }
            continue;
        }
        // Single-quoted string (supports '' and MySQL/ClickHouse \' / \\)
        if ch == b'\'' {
            i += 1;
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
}

/// Returns `true` if every SQL statement in `sql` is a read-only query, properly skipping
/// leading/inline `--` and `/* */` comments, string literals, quoted identifiers, and dollar-quotes,
/// while rejecting data-modifying CTEs, `EXPLAIN ANALYZE <DML>`, `FOR UPDATE`, and multi-statement writes.
pub fn is_readonly_sql_statement(sql: &str) -> bool {
    let statements = tokenize_statements(sql);
    if statements.is_empty() {
        return false;
    }
    statements.iter().all(|stmt| is_single_statement_readonly(stmt))
}

fn is_single_statement_readonly(tokens: &[ReplLexTok]) -> bool {
    let top: Vec<&ReplLexTok> = tokens.iter().filter(|t| t.depth == 0).collect();
    let Some(first) = top.first().map(|t| t.word.as_str()) else {
        return false;
    };

    match first {
        "EXPLAIN" | "DESCRIBE" | "DESC" => {
            if let Some(inner_idx) = explain_analyze_inner_index(tokens) {
                if inner_idx >= tokens.len() {
                    return false;
                }
                return is_single_statement_readonly(&tokens[inner_idx..]);
            }
            true
        }
        "SELECT" | "WITH" | "VALUES" | "SHOW" | "PRAGMA" => {
            if has_write_keyword(tokens) {
                return false;
            }
            if matches!(first, "SELECT" | "WITH") && top.iter().any(|t| t.word == "INTO") {
                return false;
            }
            if top
                .windows(2)
                .any(|w| w[0].word == "FOR" && matches!(w[1].word.as_str(), "UPDATE" | "SHARE" | "NO" | "KEY"))
            {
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
            if tok.word == "ANALYZE" {
                let next_false = tokens
                    .get(idx + 1)
                    .is_some_and(|n| n.depth == 1 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0"));
                if !next_false {
                    has_analyze = true;
                }
            }
            continue;
        }
        if tok.depth == 0 {
            if tok.word == "ANALYZE" {
                let next_false = tokens
                    .get(idx + 1)
                    .is_some_and(|n| n.depth == 0 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0"));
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
        if tok.followed_by_lparen {
            continue;
        }
        let prev = idx.checked_sub(1).map(|p| tokens[p].word.as_str());
        match tok.word.as_str() {
            "DELETE" | "INSERT" | "REPLACE" | "MERGE" | "DROP" | "ALTER" | "TRUNCATE"
            | "CREATE" | "GRANT" | "REVOKE" | "CALL" | "EXEC" | "EXECUTE" => return true,
            "UPDATE" if !matches!(prev, Some("FOR" | "KEY")) => return true,
            _ => {}
        }
    }
    false
}

fn tokenize_statements(sql: &str) -> Vec<Vec<ReplLexTok>> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut statements = Vec::new();
    let mut current = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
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
        if b == b'\'' {
            i += 1;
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
        if b == b'"' || b == b'`' {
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
        if b == b'$'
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
            continue;
        }
        if b == b'(' {
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if b == b';' && depth == 0 {
            if !current.is_empty() {
                statements.push(std::mem::take(&mut current));
            }
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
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
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            current.push(ReplLexTok {
                word: sql[start..i].to_string(),
                depth,
                followed_by_lparen: false,
            });
            continue;
        }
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

pub async fn run_repl(base_ctx: &CommandContext, args: &ReplArgs) -> CliResult<()> {
    let info = base_ctx.client.probe_system_info(true).await?;
    let mut ctx = base_ctx.clone();
    let mut state = ReplState::new(&ctx.client.instance.label, ctx.format);

    if let Some(conn_ref) = args.connection.as_deref() {
        let conn = resolve_connection(&ctx.client, conn_ref).await?;
        state.schema = args.schema.clone().or_else(|| conn.default_schema.clone());
        state.connection = Some(conn);
    } else if let Some(s) = &args.schema {
        state.schema = Some(s.clone());
    }

    if !ctx.quiet {
        let target = if ctx.client.instance.source == InstanceSource::Desktop {
            format!("Desktop ({})", ctx.client.instance.url)
        } else {
            format!("{} ({})", ctx.client.instance.label, ctx.client.instance.url)
        };
        println!("ZQL {} · {target}", info.version);
        println!("Type \\help for commands, end SQL statements with ';', \\q to exit.");
    }

    let history_path = resolve_history_path_with(&ctx.env, None);
    let mut editor = DefaultEditor::new().map_err(|err| {
        CliError::execution("REPL_INIT_FAILED", format!("Failed to initialize REPL: {err}"))
    })?;
    let _ = editor.load_history(&history_path);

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
                            if !sql_statement_complete(&state.buffer) {
                                state.buffer.push('\n');
                                continue;
                            }
                            let full_sql = std::mem::take(&mut state.buffer);
                            let _ = editor.add_history_entry(&full_sql);
                            if let Err(err) = execute_raw_sql(&ctx, &state, &full_sql).await {
                                eprintln!("{}", format_error_output(&err, ctx.format));
                            }
                        }
                        Ok(cmd) => {
                            let _ = editor.add_history_entry(trimmed);
                            match dispatch_repl_command(&mut ctx, &mut state, cmd).await {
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
                    if sql_statement_complete(&state.buffer) {
                        let full_sql = std::mem::take(&mut state.buffer);
                        let _ = editor.add_history_entry(&full_sql);
                        if let Err(err) = execute_raw_sql(&ctx, &state, &full_sql).await {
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
                    eprintln!("^C (buffer cleared)");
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

/// Persist REPL history with restrictive Unix permissions (`0700` dir, `0600` file).
pub fn save_history_secure(editor: &mut DefaultEditor, history_path: &Path) {
    if let Some(parent) = history_path.parent() {
        let _ = std::fs::create_dir_all(parent);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if !history_path.exists() {
            let _ = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(history_path);
        }
    }
    let _ = editor.save_history(history_path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(history_path, std::fs::Permissions::from_mode(0o600));
    }
}

async fn dispatch_repl_command(
    ctx: &mut CommandContext,
    state: &mut ReplState,
    cmd: ReplCommand,
) -> CliResult<bool> {
    match cmd {
        ReplCommand::Empty => Ok(true),
        ReplCommand::Quit => Ok(false),
        ReplCommand::Help => {
            println!(
                "{}",
                [
                    "Interactive REPL commands:",
                    "  \\conn [ls | use <conn> | info [conn] | test [conn]]  Manage active connection",
                    "  \\schema [name | ls | clear]                          Show, list, set, or clear active schema",
                    "  \\tables [schema] [keyword]                           List tables/objects",
                    "  \\describe <object>   (\\d <object>)                   Describe table/view structure",
                    "  \\ddl <object>                                        Show object DDL",
                    "  \\search <keyword>                                    Search database objects",
                    "  \\format [table|json|ndjson|csv]                      Get or set output format",
                    "  \\tx [begin | status | commit | rollback]             Manage interactive transaction",
                    "  \\status                                              Show instance & identity status",
                    "  sql query|exec|explain <SQL>                         Run explicit SQL subcommand",
                    "  <SQL ...;>                                           Multi-line SQL terminated with ';'",
                    "  \\q | exit                                            Quit REPL",
                ]
                .join("\n")
            );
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
                "Selected connection: {} (#{}, {}, {})",
                conn.name, conn.id, conn.db_type, conn.environment
            );
            state.connection = Some(conn);
            Ok(true)
        }
        ReplCommand::ConnInfo(target) => {
            let conn_ref = require_conn_or(state, target.as_deref())?;
            handle_conn_info(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::ConnTest(target) => {
            let conn_ref = require_conn_or(state, target.as_deref())?;
            handle_conn_test(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::SchemaShow => {
            match &state.schema {
                Some(s) => println!("Active schema: {s}"),
                None => println!("Active schema: (default)"),
            }
            Ok(true)
        }
        ReplCommand::SchemaList => {
            let conn_ref = require_conn(state)?;
            handle_meta_namespaces(ctx, &conn_ref).await?;
            Ok(true)
        }
        ReplCommand::SchemaSet(name) => {
            state.schema = Some(name.clone());
            println!("Active schema set to '{name}'.");
            Ok(true)
        }
        ReplCommand::SchemaClear => {
            state.schema = None;
            println!("Cleared active schema.");
            Ok(true)
        }
        ReplCommand::Tables { schema, keyword } => {
            let conn_ref = require_conn(state)?;
            let eff_schema = schema.as_deref().or(state.schema.as_deref());
            handle_meta_objects(ctx, &conn_ref, eff_schema, None, keyword.as_deref(), None, None)
                .await?;
            Ok(true)
        }
        ReplCommand::Describe(obj) => {
            let conn_ref = require_conn(state)?;
            handle_meta_describe(ctx, &conn_ref, &obj, state.schema.as_deref()).await?;
            Ok(true)
        }
        ReplCommand::Ddl(obj) => {
            let conn_ref = require_conn(state)?;
            handle_meta_ddl(ctx, &conn_ref, &obj, state.schema.as_deref()).await?;
            Ok(true)
        }
        ReplCommand::Search(kw) => {
            let conn_ref = require_conn(state)?;
            handle_meta_search(ctx, &conn_ref, &kw, state.schema.as_deref(), None).await?;
            Ok(true)
        }
        ReplCommand::FormatShow => {
            println!("Output format: {}", state.format);
            Ok(true)
        }
        ReplCommand::FormatSet(fmt) => {
            state.format = fmt;
            ctx.format = fmt;
            println!("Output format set to '{fmt}'.");
            Ok(true)
        }
        ReplCommand::TxBegin => {
            let conn_ref = require_conn(state)?;
            let tx = tx_begin(ctx, &conn_ref, state.schema.as_deref(), None).await?;
            println!("Transaction started: {}", tx.id);
            state.active_tx = Some(tx);
            Ok(true)
        }
        ReplCommand::TxStatus => {
            let conn_ref = require_conn(state)?;
            let tx = tx_status(ctx, &conn_ref).await?;
            state.active_tx = tx.clone();
            match tx {
                Some(t) => println!(
                    "Active transaction: {} (statements: {}, schema: {})",
                    t.id,
                    t.statement_count,
                    t.schema_name.as_deref().unwrap_or("-")
                ),
                None => println!("No active transaction."),
            }
            Ok(true)
        }
        ReplCommand::TxCommit => {
            let tx_id = state
                .active_tx
                .as_ref()
                .map(|t| t.id.clone())
                .ok_or_else(|| {
                    CliError::usage("NO_ACTIVE_TRANSACTION", "No active transaction to commit.")
                })?;
            tx_commit(ctx, &tx_id).await?;
            state.active_tx = None;
            println!("Transaction {tx_id} committed.");
            Ok(true)
        }
        ReplCommand::TxRollback => {
            let tx_id = state
                .active_tx
                .as_ref()
                .map(|t| t.id.clone())
                .ok_or_else(|| {
                    CliError::usage("NO_ACTIVE_TRANSACTION", "No active transaction to roll back.")
                })?;
            tx_rollback(ctx, &tx_id).await?;
            state.active_tx = None;
            println!("Transaction {tx_id} rolled back.");
            Ok(true)
        }
        ReplCommand::SqlQuery(sql) => {
            let conn_ref = require_conn(state)?;
            execute_sql_query_inner(
                ctx,
                &conn_ref,
                &sql,
                state.schema.as_deref(),
                None,
                None,
                None,
                None,
            )
            .await?;
            Ok(true)
        }
        ReplCommand::SqlExec(sql) => {
            let conn_ref = require_conn(state)?;
            execute_sql_exec_inline(ctx, &conn_ref, &sql, state.schema.as_deref(), None, false)
                .await?;
            Ok(true)
        }
        ReplCommand::SqlExplain(sql) => {
            let conn_ref = require_conn(state)?;
            execute_sql_explain_inner(ctx, &conn_ref, &sql, state.schema.as_deref(), None).await?;
            Ok(true)
        }
        ReplCommand::RawSql(sql) => {
            execute_raw_sql(ctx, state, &sql).await?;
            Ok(true)
        }
    }
}

async fn execute_raw_sql(ctx: &CommandContext, state: &ReplState, raw: &str) -> CliResult<()> {
    let conn_ref = require_conn(state)?;
    let trimmed = raw.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if let Some(tx) = &state.active_tx {
        tx_exec(ctx, &tx.id, trimmed, None, false).await
    } else if is_readonly_sql_statement(trimmed) {
        execute_sql_query_inner(
            ctx,
            &conn_ref,
            trimmed,
            state.schema.as_deref(),
            None,
            None,
            None,
            None,
        )
        .await
    } else {
        execute_sql_exec_inline(ctx, &conn_ref, trimmed, state.schema.as_deref(), None, false).await
    }
}

fn require_conn(state: &ReplState) -> CliResult<String> {
    state
        .connection
        .as_ref()
        .map(|c| c.id.to_string())
        .ok_or_else(|| {
            CliError::usage(
                "MISSING_CONNECTION",
                "No connection selected. Run `\\conn use <name|id>` first.",
            )
        })
}

fn require_conn_or(state: &ReplState, explicit: Option<&str>) -> CliResult<String> {
    if let Some(target) = explicit {
        return Ok(target.to_string());
    }
    require_conn(state)
}
