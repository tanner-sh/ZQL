use crate::splitter::{SqlSplitter, match_dollar_tag};
use zql_core::{DbType, StatementKind};
use serde::{Deserialize, Serialize};
use sqlparser::ast::{Expr, Statement, UtilityOption, Value};
use sqlparser::dialect::{
    ClickHouseDialect as ParserClickHouse, GenericDialect, MsSqlDialect as ParserMsSql,
    MySqlDialect as ParserMySql, PostgreSqlDialect as ParserPg, SQLiteDialect as ParserSqlite,
};
use sqlparser::parser::Parser;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DetailedStatementKind {
    Query,
    Dml,
    Ddl,
    TransactionControl,
    RoutineCall,
    Other,
}

impl DetailedStatementKind {
    pub fn to_statement_kind(self) -> StatementKind {
        match self {
            Self::Query => StatementKind::Query,
            Self::Dml => StatementKind::Mutation,
            Self::Ddl => StatementKind::Ddl,
            Self::TransactionControl | Self::RoutineCall | Self::Other => StatementKind::Unknown,
        }
    }

    pub fn is_readonly_safe(self) -> bool {
        self == Self::Query
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineHeader {
    pub object_type: String,
    pub schema_name: Option<String>,
    pub object_name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClassifiedStatement {
    pub detailed_kind: DetailedStatementKind,
    pub kind: StatementKind,
    pub readonly_safe: bool,
    pub is_unscoped_mutation: bool,
    pub routine_header: Option<RoutineHeader>,
}

/// Result of a single SQL statement parse, retaining both the safety classification and the
/// parsed `sqlparser` AST (when single-statement parsing succeeded) so downstream consumers
/// (execution policy, row-limit pushdown, editability, column enrichment, RBAC) avoid redundant
/// re-parsing.
#[derive(Clone, Debug)]
pub struct ParsedStatement {
    pub sql: String,
    pub start_line: usize,
    pub end_line: usize,
    pub classified: ClassifiedStatement,
    pub ast: Option<Statement>,
}

impl ParsedStatement {
    pub fn ast(&self) -> Option<&Statement> {
        self.ast.as_ref()
    }
}

/// Result of a single-pass split + parse + classification of an entire SQL batch.
#[derive(Clone, Debug)]
pub struct ParsedSqlBatch {
    pub statements: Vec<ParsedStatement>,
    pub merged: ClassifiedStatement,
    pub unscoped_mutations: Vec<String>,
}

impl ParsedSqlBatch {
    pub fn statement_count(&self) -> usize {
        self.statements.len()
    }

    /// Borrow the single parsed AST when the batch contains exactly one statement whose AST parsed cleanly.
    pub fn single_ast(&self) -> Option<&Statement> {
        if self.statements.len() == 1 {
            self.statements[0].ast.as_ref()
        } else {
            None
        }
    }
}

/// Parse `sql` once using the `sqlparser` dialect matching `db_type`.
pub fn parse_dialect_ast(sql: &str, db_type: DbType) -> Option<Vec<Statement>> {
    match db_type {
        DbType::PostgreSql => Parser::parse_sql(&ParserPg {}, sql),
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
            Parser::parse_sql(&ParserMySql {}, sql)
        }
        DbType::SqlServer => Parser::parse_sql(&ParserMsSql {}, sql),
        DbType::Sqlite => Parser::parse_sql(&ParserSqlite {}, sql),
        DbType::ClickHouse => Parser::parse_sql(&ParserClickHouse {}, sql),
        _ => Parser::parse_sql(&GenericDialect {}, sql),
    }
    .ok()
    .filter(|v| !v.is_empty())
}

/// Classifies SQL statements, validates read-only safety, detects Oracle routine headers,
/// and accurately flags `UPDATE` / `DELETE` statements lacking a top-level `WHERE` clause.
pub struct SqlClassifier;

impl SqlClassifier {
    pub fn classify(sql: &str, db_type: DbType) -> ClassifiedStatement {
        classify_with_depth(sql, db_type, 0)
    }

    /// Parse and classify a single SQL statement in one `sqlparser` pass, retaining the AST when
    /// parsing succeeds with a single top-level statement.
    pub fn parse_statement(sql: &str, db_type: DbType) -> ParsedStatement {
        parse_statement_with_lines(sql, 1, 1, db_type)
    }

    /// Split and parse an entire SQL batch in a single pass, never double-parsing single-statement inputs.
    pub fn parse_batch(sql: &str, db_type: DbType, delimiter: Option<&str>) -> ParsedSqlBatch {
        let spans = match delimiter {
            Some(_) => SqlSplitter::split(sql, db_type, delimiter),
            None => SqlSplitter::split_for_classification(sql, db_type),
        };

        if spans.is_empty() {
            let whole = Self::classify(sql, db_type);
            let unscoped_mutations = if whole.is_unscoped_mutation {
                vec![sql.to_string()]
            } else {
                vec![]
            };
            return ParsedSqlBatch {
                statements: Vec::new(),
                merged: whole,
                unscoped_mutations,
            };
        }

        if spans.len() == 1 {
            let span = spans.into_iter().next().expect("len == 1");
            let parsed =
                parse_statement_with_lines(&span.sql, span.start_line, span.end_line, db_type);
            let mut merged = parsed.classified.clone();
            // Defense-in-depth: only re-check whole input when AST failed AND span text differs from trimmed input.
            if parsed.ast.is_none() && span.sql.trim() != sql.trim().trim_end_matches(';') {
                let whole = Self::classify(sql, db_type);
                merged = merge_classified(merged, whole);
            }
            let unscoped_mutations = if merged.is_unscoped_mutation {
                vec![parsed.sql.clone()]
            } else {
                vec![]
            };
            return ParsedSqlBatch {
                statements: vec![parsed],
                merged,
                unscoped_mutations,
            };
        }

        let mut statements = Vec::with_capacity(spans.len());
        let mut combined: Option<ClassifiedStatement> = None;
        let mut unscoped_mutations = Vec::new();

        for span in spans {
            let parsed =
                parse_statement_with_lines(&span.sql, span.start_line, span.end_line, db_type);
            if parsed.classified.is_unscoped_mutation {
                unscoped_mutations.push(parsed.sql.clone());
            }
            combined = Some(match combined {
                None => parsed.classified.clone(),
                Some(prev) => merge_classified(prev, parsed.classified.clone()),
            });
            statements.push(parsed);
        }

        let mut merged = combined.expect("spans non-empty");
        merged.is_unscoped_mutation = !unscoped_mutations.is_empty();

        ParsedSqlBatch {
            statements,
            merged,
            unscoped_mutations,
        }
    }

    pub fn is_readonly_query(sql: &str, db_type: DbType) -> bool {
        Self::classify(sql, db_type).readonly_safe
    }

    pub fn is_unscoped_mutation(sql: &str, db_type: DbType) -> bool {
        Self::classify(sql, db_type).is_unscoped_mutation
    }
}

fn parse_statement_with_lines(
    sql: &str,
    start_line: usize,
    end_line: usize,
    db_type: DbType,
) -> ParsedStatement {
    let routine_header = detect_routine_header(sql);
    if let Some((classified, ast)) = parse_and_classify_via_ast(sql, db_type, routine_header.clone())
    {
        return ParsedStatement {
            sql: sql.to_string(),
            start_line,
            end_line,
            classified,
            ast,
        };
    }

    let classified = classify_after_ast_miss(sql, db_type, routine_header, 0);
    ParsedStatement {
        sql: sql.to_string(),
        start_line,
        end_line,
        classified,
        ast: None,
    }
}

const MAX_CLASSIFY_RECURSION: usize = 4;

fn classify_with_depth(sql: &str, db_type: DbType, recursion_depth: usize) -> ClassifiedStatement {
    let routine_header = detect_routine_header(sql);

    // 1. Try sqlparser AST first (handles single AND multi-statement batches by merging all statements)
    if let Some((ast_result, _)) = parse_and_classify_via_ast(sql, db_type, routine_header.clone())
    {
        return ast_result;
    }

    classify_after_ast_miss(sql, db_type, routine_header, recursion_depth)
}

fn classify_after_ast_miss(
    sql: &str,
    db_type: DbType,
    routine_header: Option<RoutineHeader>,
    recursion_depth: usize,
) -> ClassifiedStatement {
    // 2. When AST parsing fails (dialect extensions, T-SQL batches, PL/SQL, etc.),
    //    split top-level statements safely (including `;` for SQL Server) and merge every statement.
    let spans = SqlSplitter::split_for_classification(sql, db_type);
    if spans.len() > 1 && recursion_depth < MAX_CLASSIFY_RECURSION {
        let mut combined: Option<ClassifiedStatement> = None;
        for span in &spans {
            let part = classify_with_depth(&span.sql, db_type, recursion_depth + 1);
            combined = Some(match combined {
                None => part,
                Some(prev) => merge_classified(prev, part),
            });
        }
        if let Some(mut res) = combined {
            if res.routine_header.is_none() {
                res.routine_header = routine_header;
            }
            return res;
        }
    }

    // 3. Single-statement lexical fallback (scans all paren depths and handles EXPLAIN ANALYZE)
    classify_lexically(sql, db_type, routine_header, recursion_depth)
}

fn detailed_kind_rank(kind: DetailedStatementKind) -> u8 {
    match kind {
        DetailedStatementKind::Query => 0,
        DetailedStatementKind::TransactionControl => 1,
        DetailedStatementKind::Other => 2,
        DetailedStatementKind::RoutineCall => 3,
        DetailedStatementKind::Dml => 4,
        DetailedStatementKind::Ddl => 5,
    }
}

fn merge_kind(a: DetailedStatementKind, b: DetailedStatementKind) -> DetailedStatementKind {
    if detailed_kind_rank(b) > detailed_kind_rank(a) {
        b
    } else {
        a
    }
}

fn merge_classified(a: ClassifiedStatement, b: ClassifiedStatement) -> ClassifiedStatement {
    let detailed_kind = merge_kind(a.detailed_kind, b.detailed_kind);
    ClassifiedStatement {
        detailed_kind,
        kind: detailed_kind.to_statement_kind(),
        readonly_safe: a.readonly_safe && b.readonly_safe && detailed_kind.is_readonly_safe(),
        is_unscoped_mutation: a.is_unscoped_mutation || b.is_unscoped_mutation,
        routine_header: a.routine_header.or(b.routine_header),
    }
}

fn parse_and_classify_via_ast(
    sql: &str,
    db_type: DbType,
    routine_header: Option<RoutineHeader>,
) -> Option<(ClassifiedStatement, Option<Statement>)> {
    let mut parsed = parse_dialect_ast(sql, db_type)?;

    let mut worst_detailed: Option<DetailedStatementKind> = None;
    let mut any_unscoped = false;

    for stmt in &parsed {
        let (detailed, unscoped) = classify_ast_statement(stmt);
        worst_detailed = Some(match worst_detailed {
            None => detailed,
            Some(prev) => merge_kind(prev, detailed),
        });
        any_unscoped |= unscoped;
    }

    let detailed = worst_detailed?;
    let single_ast = if parsed.len() == 1 {
        parsed.pop()
    } else {
        None
    };
    Some((
        ClassifiedStatement {
            detailed_kind: detailed,
            kind: detailed.to_statement_kind(),
            readonly_safe: detailed.is_readonly_safe(),
            is_unscoped_mutation: any_unscoped,
            routine_header,
        },
        single_ast,
    ))
}

fn is_explain_analyze(analyze: bool, options: Option<&[UtilityOption]>) -> bool {
    if analyze {
        return true;
    }
    let Some(opts) = options else {
        return false;
    };
    for opt in opts {
        if opt.name.value.eq_ignore_ascii_case("ANALYZE") {
            let explicitly_false = match &opt.arg {
                None => false,
                Some(Expr::Value(v)) => match &v.value {
                    Value::Boolean(b) => !*b,
                    Value::Number(n, _) => n == "0",
                    Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => {
                        matches!(s.trim().to_ascii_lowercase().as_str(), "false" | "off" | "0")
                    }
                    _ => false,
                },
                Some(Expr::Identifier(ident)) => {
                    matches!(
                        ident.value.trim().to_ascii_lowercase().as_str(),
                        "false" | "off" | "0"
                    )
                }
                _ => false,
            };
            if !explicitly_false {
                return true;
            }
        }
    }
    false
}

fn classify_ast_statement(stmt: &Statement) -> (DetailedStatementKind, bool) {
    let mut unscoped = false;

    let detailed = match stmt {
        Statement::Query(q) => {
            let mut is_dml = false;
            check_query_for_mutations(q, &mut is_dml, &mut unscoped);
            let has_into = matches!(
                q.body.as_ref(),
                sqlparser::ast::SetExpr::Select(sel) if sel.into.is_some()
            );
            let has_locking = !q.locks.is_empty();
            if is_dml || has_into {
                DetailedStatementKind::Dml
            } else if has_locking {
                DetailedStatementKind::Other
            } else {
                DetailedStatementKind::Query
            }
        }
        Statement::Explain {
            analyze,
            options,
            statement,
            ..
        } => {
            if is_explain_analyze(*analyze, options.as_deref()) {
                return classify_ast_statement(statement);
            }
            DetailedStatementKind::Query
        }
        Statement::ShowTables { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowFunctions { .. } => DetailedStatementKind::Query,
        Statement::Insert(_) | Statement::Merge { .. } => DetailedStatementKind::Dml,
        Statement::Update(upd) => {
            if upd.selection.is_none() {
                unscoped = true;
            }
            DetailedStatementKind::Dml
        }
        Statement::Delete(del) => {
            if del.selection.is_none() {
                unscoped = true;
            }
            DetailedStatementKind::Dml
        }
        Statement::Truncate(_)
        | Statement::CreateTable(_)
        | Statement::CreateView { .. }
        | Statement::CreateIndex(_)
        | Statement::CreateSchema { .. }
        | Statement::CreateDatabase { .. }
        | Statement::CreateFunction(_)
        | Statement::CreateProcedure { .. }
        | Statement::CreateTrigger(_)
        | Statement::CreateSequence { .. }
        | Statement::AlterTable(_)
        | Statement::AlterIndex { .. }
        | Statement::AlterView { .. }
        | Statement::Drop { .. }
        | Statement::DropFunction(_)
        | Statement::DropProcedure { .. }
        | Statement::DropTrigger(_)
        | Statement::Comment { .. }
        | Statement::Grant(_)
        | Statement::Revoke(_) => DetailedStatementKind::Ddl,
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. } => DetailedStatementKind::TransactionControl,
        Statement::Call(_) | Statement::Execute { .. } => DetailedStatementKind::RoutineCall,
        _ => DetailedStatementKind::Other,
    };

    (detailed, unscoped)
}

fn check_query_for_mutations(
    q: &sqlparser::ast::Query,
    is_dml: &mut bool,
    unscoped: &mut bool,
) {
    if let Some(with) = &q.with {
        for cte in &with.cte_tables {
            check_query_for_mutations(&cte.query, is_dml, unscoped);
        }
    }
    check_set_expr_for_mutations(q.body.as_ref(), is_dml, unscoped);
}

fn check_set_expr_for_mutations(
    expr: &sqlparser::ast::SetExpr,
    is_dml: &mut bool,
    unscoped: &mut bool,
) {
    use sqlparser::ast::SetExpr;
    match expr {
        SetExpr::Insert(_) | SetExpr::Merge(_) => {
            *is_dml = true;
        }
        SetExpr::Update(stmt) => {
            *is_dml = true;
            if let Statement::Update(upd) = stmt
                && upd.selection.is_none()
            {
                *unscoped = true;
            }
        }
        SetExpr::Delete(stmt) => {
            *is_dml = true;
            if let Statement::Delete(del) = stmt
                && del.selection.is_none()
            {
                *unscoped = true;
            }
        }
        SetExpr::Query(inner) => check_query_for_mutations(inner, is_dml, unscoped),
        SetExpr::SetOperation { left, right, .. } => {
            check_set_expr_for_mutations(left, is_dml, unscoped);
            check_set_expr_for_mutations(right, is_dml, unscoped);
        }
        _ => {}
    }
}

#[derive(Clone, Debug)]
struct LexToken {
    word: String,
    depth: usize,
    start: usize,
    followed_by_lparen: bool,
}

fn classify_lexically(
    sql: &str,
    db_type: DbType,
    routine_header: Option<RoutineHeader>,
    recursion_depth: usize,
) -> ClassifiedStatement {
    let all_tokens = scan_lex_tokens(sql, db_type);
    let top_tokens: Vec<&LexToken> = all_tokens.iter().filter(|t| t.depth == 0).collect();
    let first = top_tokens.first().map(|t| t.word.as_str()).unwrap_or("");
    let second = top_tokens.get(1).map(|t| t.word.as_str()).unwrap_or("");

    let mut unscoped = false;
    let detailed = match first {
        "EXPLAIN" | "DESCRIBE" | "DESC" => {
            if let Some(analyze_info) = inspect_explain_analyze(sql, &all_tokens) {
                if let Some(inner_sql) = analyze_info.inner_sql
                    && recursion_depth < MAX_CLASSIFY_RECURSION
                {
                    let mut inner = classify_with_depth(inner_sql, db_type, recursion_depth + 1);
                    if inner.routine_header.is_none() {
                        inner.routine_header = routine_header;
                    }
                    return inner;
                }
                // ANALYZE enabled but inner statement could not be isolated: fail safe, never Query
                if let Some((k, u)) = scan_tokens_for_writes(&all_tokens[1..]) {
                    unscoped = u;
                    k
                } else {
                    DetailedStatementKind::Other
                }
            } else {
                DetailedStatementKind::Query
            }
        }
        "SELECT" | "VALUES" | "SHOW" | "PRAGMA" | "WITH" => {
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens) {
                unscoped = write_unscoped;
                write_kind
            } else if has_top_level_select_into(&top_tokens) {
                DetailedStatementKind::Dml
            } else if has_locking_clause(&top_tokens) {
                DetailedStatementKind::Other
            } else {
                DetailedStatementKind::Query
            }
        }
        "INSERT" | "REPLACE" | "MERGE" => {
            if let Some((_, write_unscoped)) = scan_tokens_for_writes(&all_tokens) {
                unscoped = write_unscoped;
            }
            DetailedStatementKind::Dml
        }
        "UPDATE" | "DELETE" => {
            unscoped = !has_where_in_scope(&all_tokens, 0);
            DetailedStatementKind::Dml
        }
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "COMMENT" | "GRANT" | "REVOKE" => {
            DetailedStatementKind::Ddl
        }
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" => {
            if first == "BEGIN"
                && second != "TRANSACTION"
                && second != "WORK"
                && !second.is_empty()
            {
                // Oracle anonymous PL/SQL `BEGIN ... END;`
                DetailedStatementKind::RoutineCall
            } else {
                DetailedStatementKind::TransactionControl
            }
        }
        "CALL" | "EXEC" | "EXECUTE" | "DECLARE" | "DO" => DetailedStatementKind::RoutineCall,
        _ => DetailedStatementKind::Other,
    };

    ClassifiedStatement {
        detailed_kind: detailed,
        kind: detailed.to_statement_kind(),
        readonly_safe: detailed.is_readonly_safe(),
        is_unscoped_mutation: unscoped,
        routine_header,
    }
}

struct ExplainAnalyzeInfo<'a> {
    inner_sql: Option<&'a str>,
}

fn inspect_explain_analyze<'a>(sql: &'a str, tokens: &[LexToken]) -> Option<ExplainAnalyzeInfo<'a>> {
    let mut has_analyze = false;
    let mut inner_start: Option<usize> = None;

    let mut idx = 1;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if tok.depth == 1 {
            // PostgreSQL `EXPLAIN (ANALYZE [true|false], ...)` option list
            if tok.word == "ANALYZE" {
                let next_false = tokens
                    .get(idx + 1)
                    .is_some_and(|n| {
                        n.depth == 1 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0")
                    });
                if !next_false {
                    has_analyze = true;
                }
            }
            idx += 1;
            continue;
        }
        if tok.depth == 0 {
            if tok.word == "ANALYZE" {
                let next_false = tokens
                    .get(idx + 1)
                    .is_some_and(|n| {
                        n.depth == 0 && matches!(n.word.as_str(), "FALSE" | "OFF" | "0")
                    });
                if !next_false {
                    has_analyze = true;
                }
                idx += 1;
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
                inner_start = Some(tok.start);
                break;
            }
        }
        idx += 1;
    }

    if !has_analyze {
        return None;
    }

    Some(ExplainAnalyzeInfo {
        inner_sql: inner_start.map(|s| &sql[s..]),
    })
}

fn has_where_in_scope(tokens: &[LexToken], start_idx: usize) -> bool {
    let base_depth = tokens[start_idx].depth;
    for tok in &tokens[start_idx + 1..] {
        if tok.depth < base_depth {
            break;
        }
        if tok.depth == base_depth && tok.word == "WHERE" {
            return true;
        }
    }
    false
}

fn has_top_level_select_into(top_tokens: &[&LexToken]) -> bool {
    // Detect `SELECT ... INTO <tbl>` (excluding `INSERT INTO`, `MERGE INTO`, etc.)
    if !matches!(top_tokens.first().map(|t| t.word.as_str()), Some("SELECT" | "WITH")) {
        return false;
    }
    top_tokens.iter().any(|t| t.word == "INTO")
}

fn has_locking_clause(top_tokens: &[&LexToken]) -> bool {
    top_tokens.windows(2).any(|w| {
        w[0].word == "FOR"
            && matches!(w[1].word.as_str(), "UPDATE" | "SHARE" | "NO" | "KEY")
    })
}

/// Scan all tokens across all parenthesis depths for embedded write/DDL/routine keywords
/// (e.g. data-modifying CTE `WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d`).
fn scan_tokens_for_writes(tokens: &[LexToken]) -> Option<(DetailedStatementKind, bool)> {
    let mut worst: Option<DetailedStatementKind> = None;
    let mut unscoped = false;

    for (idx, tok) in tokens.iter().enumerate() {
        let prev_word = idx.checked_sub(1).map(|p| tokens[p].word.as_str());
        let kind = match tok.word.as_str() {
            "DELETE" if !tok.followed_by_lparen => {
                if !has_where_in_scope(tokens, idx) {
                    unscoped = true;
                }
                Some(DetailedStatementKind::Dml)
            }
            "UPDATE" if !tok.followed_by_lparen => {
                // Ignore `FOR UPDATE` / `FOR NO KEY UPDATE` locking clause (handled separately as Other)
                let is_locking = matches!(prev_word, Some("FOR" | "KEY"));
                if is_locking {
                    None
                } else {
                    if !has_where_in_scope(tokens, idx) {
                        unscoped = true;
                    }
                    Some(DetailedStatementKind::Dml)
                }
            }
            "INSERT" | "REPLACE" | "MERGE" if !tok.followed_by_lparen => {
                Some(DetailedStatementKind::Dml)
            }
            "DROP" | "ALTER" | "TRUNCATE" | "CREATE" | "GRANT" | "REVOKE"
                if !tok.followed_by_lparen =>
            {
                Some(DetailedStatementKind::Ddl)
            }
            "CALL" | "EXEC" | "EXECUTE" if !tok.followed_by_lparen => {
                Some(DetailedStatementKind::RoutineCall)
            }
            _ => None,
        };
        if let Some(k) = kind {
            worst = Some(match worst {
                None => k,
                Some(prev) => merge_kind(prev, k),
            });
        }
    }

    worst.map(|k| (k, unscoped))
}

/// Scan all SQL words with parenthesis depth, skipping strings, quoted identifiers,
/// dollar-quoted strings, bracket identifiers, and comments (UTF-8 safe).
fn scan_lex_tokens(sql: &str, db_type: DbType) -> Vec<LexToken> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_mysql_compatible();
    let backslash_escapes_quote = is_mysql_family || db_type == DbType::ClickHouse;
    let supports_dollar_quote = matches!(db_type, DbType::PostgreSql | DbType::H2);
    let is_sqlserver = db_type == DbType::SqlServer;

    let mut i = 0;
    let mut depth = 0usize;
    let mut tokens = Vec::new();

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
        if is_mysql_family && b == b'#' {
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
            continue;
        }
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
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let mut lookahead = i;
            while lookahead < len && bytes[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            let followed_by_lparen = lookahead < len && bytes[lookahead] == b'(';
            tokens.push(LexToken {
                word: sql[start..i].to_ascii_uppercase(),
                depth,
                start,
                followed_by_lparen,
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            tokens.push(LexToken {
                word: sql[start..i].to_string(),
                depth,
                start,
                followed_by_lparen: false,
            });
            continue;
        }
        let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }
    tokens
}

/// Detect `CREATE [OR REPLACE] PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE [schema.]name`
/// or `ALTER PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE [schema.]name COMPILE` for Oracle `ALL_ERRORS`.
fn detect_routine_header(sql: &str) -> Option<RoutineHeader> {
    let cleaned = strip_leading_comments(sql);
    let tokens: Vec<&str> = cleaned
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|s| !s.is_empty())
        .take(10)
        .collect();
    if tokens.len() < 3 {
        return None;
    }
    let first = tokens[0].to_ascii_uppercase();
    if first == "CREATE" {
        let mut idx = 1;
        if tokens.get(idx).is_some_and(|t| t.eq_ignore_ascii_case("OR"))
            && tokens.get(idx + 1).is_some_and(|t| t.eq_ignore_ascii_case("REPLACE"))
        {
            idx += 2;
        }
        if tokens.get(idx).is_some_and(|t| t.eq_ignore_ascii_case("EDITIONABLE") || t.eq_ignore_ascii_case("NONEDITIONABLE")) {
            idx += 1;
        }
        let kind_word = tokens.get(idx)?.to_ascii_uppercase();
        let mut object_type = match kind_word.as_str() {
            "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "TYPE" => kind_word,
            _ => return None,
        };
        idx += 1;
        if (object_type == "PACKAGE" || object_type == "TYPE")
            && tokens.get(idx).is_some_and(|t| t.eq_ignore_ascii_case("BODY"))
        {
            object_type.push_str(" BODY");
            idx += 1;
        }
        let raw_name = tokens.get(idx)?;
        let (schema_name, object_name) = split_qualified(raw_name);
        return Some(RoutineHeader {
            object_type,
            schema_name,
            object_name,
        });
    }
    if first == "ALTER" {
        let kind_word = tokens.get(1)?.to_ascii_uppercase();
        if !matches!(
            kind_word.as_str(),
            "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "TYPE"
        ) {
            return None;
        }
        if tokens.iter().any(|t| t.eq_ignore_ascii_case("COMPILE")) {
            let (schema_name, object_name) = split_qualified(tokens.get(2)?);
            return Some(RoutineHeader {
                object_type: kind_word,
                schema_name,
                object_name,
            });
        }
    }
    None
}

fn split_qualified(raw: &str) -> (Option<String>, String) {
    let unquote = |s: &str| s.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']')).to_string();
    match raw.split_once('.') {
        Some((s, n)) => (Some(unquote(s)), unquote(n)),
        None => (None, unquote(raw)),
    }
}

fn strip_leading_comments(sql: &str) -> &str {
    let mut s = sql.trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, tail)| tail).unwrap_or("").trim_start();
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, tail)| tail).unwrap_or("").trim_start();
        } else {
            return s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unscoped_update_and_delete() {
        let u1 = SqlClassifier::classify("UPDATE orders SET status = 'X'", DbType::PostgreSql);
        assert_eq!(u1.detailed_kind, DetailedStatementKind::Dml);
        assert!(u1.is_unscoped_mutation);

        let u2 = SqlClassifier::classify("UPDATE orders SET status = 'X' WHERE id = 1", DbType::PostgreSql);
        assert!(!u2.is_unscoped_mutation);

        let d1 = SqlClassifier::classify("DELETE FROM orders", DbType::MySql);
        assert!(d1.is_unscoped_mutation);

        // Subquery WHERE inside SET must NOT fool the top-level WHERE check!
        let u3 = SqlClassifier::classify(
            "UPDATE orders SET total = (SELECT sum(x) FROM items WHERE items.oid = orders.id)",
            DbType::PostgreSql,
        );
        assert!(u3.is_unscoped_mutation);
    }

    #[test]
    fn detects_readonly_queries_and_rejects_cte_mutations() {
        assert!(SqlClassifier::is_readonly_query("SELECT * FROM users", DbType::PostgreSql));
        assert!(SqlClassifier::is_readonly_query("WITH x AS (SELECT 1) SELECT * FROM x", DbType::PostgreSql));
        assert!(!SqlClassifier::is_readonly_query("SELECT * FROM users FOR UPDATE", DbType::PostgreSql));
        assert!(!SqlClassifier::is_readonly_query("WITH d AS (SELECT 1) DELETE FROM users", DbType::PostgreSql));
        let cte_del = SqlClassifier::classify(
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d",
            DbType::PostgreSql,
        );
        assert!(!cte_del.readonly_safe);
        assert!(cte_del.is_unscoped_mutation);
        assert!(!SqlClassifier::is_readonly_query("DROP TABLE users", DbType::MySql));
    }

    #[test]
    fn detects_oracle_routine_headers() {
        let c = SqlClassifier::classify(
            "CREATE OR REPLACE PROCEDURE hr.calc_bonus(p_id IN NUMBER) AS BEGIN NULL; END;",
            DbType::Oracle,
        );
        let h = c.routine_header.unwrap();
        assert_eq!(h.object_type, "PROCEDURE");
        assert_eq!(h.schema_name.as_deref(), Some("hr"));
        assert_eq!(h.object_name, "calc_bonus");
    }

    #[test]
    fn bug01_explain_analyze_inherits_inner_statement_classification() {
        // EXPLAIN ANALYZE DELETE (unscoped) must NOT be readonly and must flag unscoped mutation
        let del = SqlClassifier::classify("EXPLAIN ANALYZE DELETE FROM orders", DbType::PostgreSql);
        assert_eq!(del.detailed_kind, DetailedStatementKind::Dml);
        assert_eq!(del.kind, StatementKind::Mutation);
        assert!(!del.readonly_safe);
        assert!(del.is_unscoped_mutation);

        // PG option form: EXPLAIN (ANALYZE, BUFFERS) UPDATE ... WHERE ...
        let upd = SqlClassifier::classify(
            "EXPLAIN (ANALYZE, BUFFERS) UPDATE orders SET status = 'X' WHERE id = 1",
            DbType::PostgreSql,
        );
        assert_eq!(upd.detailed_kind, DetailedStatementKind::Dml);
        assert!(!upd.readonly_safe);
        assert!(!upd.is_unscoped_mutation);

        // PG option form: EXPLAIN (FORMAT JSON, ANALYZE true) INSERT ...
        let ins = SqlClassifier::classify(
            "EXPLAIN (FORMAT JSON, ANALYZE true) INSERT INTO orders VALUES (1)",
            DbType::PostgreSql,
        );
        assert_eq!(ins.detailed_kind, DetailedStatementKind::Dml);
        assert!(!ins.readonly_safe);

        // Lexical fallback EXPLAIN ANALYZE with syntax sqlparser rejects (e.g. non-standard option)
        let lex_del = SqlClassifier::classify(
            "EXPLAIN (ANALYZE, NONSTANDARD_OPT 123) DELETE FROM orders",
            DbType::PostgreSql,
        );
        assert_eq!(lex_del.detailed_kind, DetailedStatementKind::Dml);
        assert!(!lex_del.readonly_safe);
        assert!(lex_del.is_unscoped_mutation);

        // EXPLAIN ANALYZE SELECT remains read-only Query
        let sel = SqlClassifier::classify("EXPLAIN ANALYZE SELECT * FROM orders", DbType::PostgreSql);
        assert_eq!(sel.detailed_kind, DetailedStatementKind::Query);
        assert!(sel.readonly_safe);
        assert!(!sel.is_unscoped_mutation);

        // EXPLAIN (ANALYZE false) DELETE does not execute
        let dry = SqlClassifier::classify(
            "EXPLAIN (ANALYZE false) DELETE FROM orders",
            DbType::PostgreSql,
        );
        assert!(dry.readonly_safe);
    }

    #[test]
    fn bug02_multi_statement_and_lexical_fallback_block_readonly_bypass() {
        // Multi-statement parsed by sqlparser (parsed.len() > 1)
        let ms = SqlClassifier::classify(
            "SELECT 1; DELETE FROM dbo.orders",
            DbType::SqlServer,
        );
        assert_eq!(ms.detailed_kind, DetailedStatementKind::Dml);
        assert_eq!(ms.kind, StatementKind::Mutation);
        assert!(!ms.readonly_safe);
        assert!(ms.is_unscoped_mutation);

        // Multi-statement across PG/MySQL/SQLite
        for db in [DbType::PostgreSql, DbType::MySql, DbType::Sqlite] {
            let c = SqlClassifier::classify("SELECT 1; DROP TABLE users", db);
            assert_eq!(c.detailed_kind, DetailedStatementKind::Ddl, "{db:?}");
            assert!(!c.readonly_safe, "{db:?}");
        }

        // T-SQL batch that fails sqlparser AST and falls back to splitter + lexical
        let tsql = SqlClassifier::classify(
            "SELECT 1; PRINT 'hello'; DELETE FROM dbo.orders",
            DbType::SqlServer,
        );
        assert!(!tsql.readonly_safe);
        assert!(tsql.is_unscoped_mutation);
        assert_eq!(tsql.detailed_kind, DetailedStatementKind::Dml);

        // SQL Server semicolon inside string/comment does NOT falsely trigger mutation
        let safe_mssql = SqlClassifier::classify(
            "SELECT 'a; DELETE FROM dbo.orders' AS txt -- ; DROP TABLE x",
            DbType::SqlServer,
        );
        assert!(safe_mssql.readonly_safe);
        assert!(!safe_mssql.is_unscoped_mutation);

        // Data-modifying CTE in lexical fallback (unparseable outer clause + CTE DELETE without WHERE)
        let lex_cte = SqlClassifier::classify(
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d WHERE id = 1 SETTINGS max_threads = 1",
            DbType::PostgreSql,
        );
        assert!(!lex_cte.readonly_safe);
        assert!(lex_cte.is_unscoped_mutation);

        // DO $$ ... $$ block is not readonly
        let do_blk = SqlClassifier::classify(
            "DO $$ BEGIN DELETE FROM users; END $$;",
            DbType::PostgreSql,
        );
        assert!(!do_blk.readonly_safe);

        // String function REPLACE(...) / INSERT(...) in SELECT must remain readonly Query
        assert!(SqlClassifier::is_readonly_query(
            "SELECT REPLACE(name, 'a', 'b'), INSERT(code, 1, 1, 'X') FROM users",
            DbType::MySql,
        ));
    }

    #[test]
    fn parse_batch_retains_single_ast_and_matches_classify_security_semantics() {
        let single = SqlClassifier::parse_batch(
            "SELECT id, name FROM users WHERE active = 1;",
            DbType::PostgreSql,
            None,
        );
        assert_eq!(single.statement_count(), 1);
        assert!(single.merged.readonly_safe);
        assert!(!single.merged.is_unscoped_mutation);
        assert!(matches!(single.single_ast(), Some(Statement::Query(_))));

        // Multi-statement readonly + mutation must merge strictly and never claim readonly_safe
        let multi = SqlClassifier::parse_batch(
            "SELECT 1; DELETE FROM dbo.orders",
            DbType::SqlServer,
            None,
        );
        assert_eq!(multi.statement_count(), 2);
        assert!(!multi.merged.readonly_safe);
        assert!(multi.merged.is_unscoped_mutation);
        assert_eq!(multi.unscoped_mutations.len(), 1);
        assert!(multi.single_ast().is_none());

        // Multi-statement pure SELECT batch keeps readonly_safe = true (for RBAC Query permission)
        // while `statement_count() == 2` and `single_ast().is_none()` reject single-query-only channels.
        let two_selects = SqlClassifier::parse_batch("SELECT 1; SELECT 2;", DbType::Sqlite, None);
        assert_eq!(two_selects.statement_count(), 2);
        assert!(two_selects.merged.readonly_safe);
        assert!(two_selects.single_ast().is_none());
        assert!(two_selects.statements[0].classified.readonly_safe);
        assert!(two_selects.statements[1].classified.readonly_safe);

        // Unscoped mutation inside single statement
        let unscoped = SqlClassifier::parse_batch("UPDATE users SET flag = 1", DbType::MySql, None);
        assert_eq!(unscoped.statement_count(), 1);
        assert!(!unscoped.merged.readonly_safe);
        assert!(unscoped.merged.is_unscoped_mutation);
        assert_eq!(unscoped.unscoped_mutations, vec!["UPDATE users SET flag = 1"]);
        assert!(matches!(unscoped.single_ast(), Some(Statement::Update(_))));
    }
}
