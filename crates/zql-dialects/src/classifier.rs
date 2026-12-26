use crate::lex;
use crate::splitter::SqlSplitter;
use serde::{Deserialize, Serialize};
use sqlparser::ast::{
    Expr, FunctionArg, FunctionArgExpr, FunctionArguments, InTarget, JoinConstraint, JoinOperator,
    SelectItem, Statement, TableFactor, TableWithJoins, UtilityOption, Value,
};
use sqlparser::dialect::{
    ClickHouseDialect as ParserClickHouse, Dialect, MsSqlDialect as ParserMsSql,
    MySqlDialect as ParserMySql, OracleDialect as ParserOracle, PostgreSqlDialect as ParserPg,
    SQLiteDialect as ParserSqlite,
};
use sqlparser::parser::Parser;
use zql_core::{DbType, StatementKind};

/// Lightweight sqlparser dialect for H2 that explicitly disables nested block comments
/// (unlike `GenericDialect` / `AnsiDialect`, H2 terminates `/* ... */` at the first `*/`).
#[derive(Debug)]
struct ParserH2;

impl Dialect for ParserH2 {
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        ch == '"' || ch == '`'
    }

    fn is_identifier_start(&self, ch: char) -> bool {
        ch.is_alphabetic() || ch == '_'
    }

    fn is_identifier_part(&self, ch: char) -> bool {
        ch.is_alphabetic() || ch.is_ascii_digit() || ch == '_' || ch == '$'
    }

    fn supports_nested_comments(&self) -> bool {
        false
    }

    fn supports_string_literal_backslash_escape(&self) -> bool {
        false
    }

    fn supports_group_by_expr(&self) -> bool {
        true
    }

    fn supports_filter_during_aggregation(&self) -> bool {
        true
    }

    fn supports_within_after_array_aggregation(&self) -> bool {
        true
    }

    fn supports_comment_on(&self) -> bool {
        true
    }
}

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
        DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => {
            Parser::parse_sql(&ParserOracle {}, sql)
        }
        DbType::H2 => Parser::parse_sql(&ParserH2, sql),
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
    let normalized = lex::unwrap_mysql_conditional_comments(sql, db_type);
    let effective_sql = normalized.as_ref();
    let routine_header = detect_routine_header(effective_sql, db_type);
    if let Some((classified, ast)) =
        parse_and_classify_via_ast(effective_sql, db_type, routine_header.clone())
    {
        return ParsedStatement {
            sql: sql.to_string(),
            start_line,
            end_line,
            classified,
            ast,
        };
    }

    let classified = classify_after_ast_miss(effective_sql, db_type, routine_header, 0);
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
    // Unwrap MySQL/MariaDB executable conditional comments (`/*!...*/`, `/*!50000 ... */`,
    // `/*M!...*/`) once at top level so both AST parsing and lexical fallback inspect the
    // executable SQL hidden inside them (P0-3 / R-01).
    let normalized = if recursion_depth == 0 {
        lex::unwrap_mysql_conditional_comments(sql, db_type)
    } else {
        std::borrow::Cow::Borrowed(sql)
    };
    let effective_sql = normalized.as_ref();
    let routine_header = detect_routine_header(effective_sql, db_type);

    // 1. Try sqlparser AST first (handles single AND multi-statement batches by merging all statements)
    if let Some((ast_result, _)) =
        parse_and_classify_via_ast(effective_sql, db_type, routine_header.clone())
    {
        return ast_result;
    }

    classify_after_ast_miss(effective_sql, db_type, routine_header, recursion_depth)
}

fn classify_after_ast_miss(
    effective_sql: &str,
    db_type: DbType,
    routine_header: Option<RoutineHeader>,
    recursion_depth: usize,
) -> ClassifiedStatement {
    // 2. When AST parsing fails (dialect extensions, T-SQL batches, PL/SQL, etc.),
    //    split top-level statements safely (including `;` for SQL Server) and merge every statement.
    let spans = SqlSplitter::split_for_classification(effective_sql, db_type);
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

    // 3. Single-statement lexical fallback (scans all paren depths and handles EXPLAIN ANALYZE/ANALYSE)
    classify_lexically(effective_sql, db_type, routine_header, recursion_depth)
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

fn statement_kind_rank(kind: StatementKind) -> u8 {
    match kind {
        StatementKind::Query => 0,
        StatementKind::Unknown => 1,
        StatementKind::Mutation => 2,
        StatementKind::Ddl => 3,
    }
}

fn merge_kind(a: DetailedStatementKind, b: DetailedStatementKind) -> DetailedStatementKind {
    if detailed_kind_rank(b) > detailed_kind_rank(a) {
        b
    } else {
        a
    }
}

fn merge_statement_kind(a: StatementKind, b: StatementKind) -> StatementKind {
    if statement_kind_rank(b) > statement_kind_rank(a) {
        b
    } else {
        a
    }
}

fn merge_classified(a: ClassifiedStatement, b: ClassifiedStatement) -> ClassifiedStatement {
    let detailed_kind = merge_kind(a.detailed_kind, b.detailed_kind);
    let kind = merge_statement_kind(
        merge_statement_kind(a.kind, b.kind),
        detailed_kind.to_statement_kind(),
    );
    ClassifiedStatement {
        detailed_kind,
        kind,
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
    let mut worst_kind = StatementKind::Query;
    let mut any_unscoped = false;

    for stmt in &parsed {
        let (detailed, unscoped) = classify_ast_statement(stmt);
        worst_detailed = Some(match worst_detailed {
            None => detailed,
            Some(prev) => merge_kind(prev, detailed),
        });
        worst_kind = merge_statement_kind(worst_kind, detailed.to_statement_kind());
        any_unscoped |= unscoped;
    }

    let mut detailed = worst_detailed?;
    let mut tsql_escalated = false;
    // Defense-in-depth for SQL Server semicolon-less batches: `sqlparser::MsSqlDialect`
    // does not treat zero-argument T-SQL reserved commands (`RECONFIGURE`, `SHUTDOWN`,
    // `CHECKPOINT`, etc.) as reserved keywords and can absorb `SELECT 1\nRECONFIGURE` or
    // `SELECT * FROM t\nSHUTDOWN` as an implicit unquoted alias on a single `Query`.
    if db_type == DbType::SqlServer
        && let Some(tsql_kind) = scan_tsql_reserved_commands(sql)
    {
        detailed = merge_kind(detailed, tsql_kind);
        worst_kind = merge_statement_kind(worst_kind, tsql_kind.to_statement_kind());
        tsql_escalated = true;
    }
    let single_ast = if parsed.len() == 1 && !tsql_escalated {
        parsed.pop()
    } else {
        None
    };
    Some((
        ClassifiedStatement {
            detailed_kind: detailed,
            kind: worst_kind,
            readonly_safe: detailed.is_readonly_safe(),
            is_unscoped_mutation: any_unscoped,
            routine_header,
        },
        single_ast,
    ))
}

/// Scans unquoted top-level T-SQL tokens for reserved command verbs that `sqlparser::MsSqlDialect`
/// could mistakenly swallow as implicit column/table aliases in semicolon-less batches.
fn scan_tsql_reserved_commands(sql: &str) -> Option<DetailedStatementKind> {
    let tokens = scan_lex_tokens(sql, DbType::SqlServer);
    let mut worst: Option<DetailedStatementKind> = None;
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.depth != 0 || tok.preceded_by_dot {
            continue;
        }
        let next_word = tokens.get(idx + 1).map(|n| n.word.as_str());
        let kind = match tok.word.as_str() {
            "SHUTDOWN" | "RECONFIGURE" | "CHECKPOINT" | "DBCC" | "WAITFOR" | "WRITETEXT"
            | "UPDATETEXT" | "KILL" => Some(DetailedStatementKind::Other),
            "EXEC" | "EXECUTE" => Some(DetailedStatementKind::RoutineCall),
            "BULK" => Some(DetailedStatementKind::Dml),
            "DENY" => Some(DetailedStatementKind::Ddl),
            "COMMIT" | "ROLLBACK" => Some(DetailedStatementKind::TransactionControl),
            "USE" if !matches!(next_word, Some("INDEX" | "KEY")) => {
                Some(DetailedStatementKind::Other)
            }
            "BACKUP"
                if idx == 0
                    || matches!(
                        next_word,
                        Some(
                            "DATABASE"
                                | "LOG"
                                | "CERTIFICATE"
                                | "MASTER"
                                | "SERVICE"
                                | "SYMMETRIC"
                                | "ASYMMETRIC"
                        )
                    ) =>
            {
                Some(DetailedStatementKind::Other)
            }
            "RESTORE"
                if idx == 0
                    || matches!(
                        next_word,
                        Some(
                            "DATABASE"
                                | "LOG"
                                | "FILELISTONLY"
                                | "HEADERONLY"
                                | "LABELONLY"
                                | "VERIFYONLY"
                                | "REWINDONLY"
                                | "MASTER"
                                | "SERVICE"
                        )
                    ) =>
            {
                Some(DetailedStatementKind::Other)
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
    worst
}

fn is_explain_analyze(analyze: bool, options: Option<&[UtilityOption]>) -> bool {
    if analyze {
        return true;
    }
    let Some(opts) = options else {
        return false;
    };
    for opt in opts {
        if opt.name.value.eq_ignore_ascii_case("ANALYZE")
            || opt.name.value.eq_ignore_ascii_case("ANALYSE")
        {
            let explicitly_false = match &opt.arg {
                None => false,
                Some(Expr::Value(v)) => match &v.value {
                    Value::Boolean(b) => !*b,
                    Value::Number(n, _) => n == "0",
                    Value::SingleQuotedString(s) | Value::DoubleQuotedString(s) => {
                        matches!(
                            s.trim().to_ascii_lowercase().as_str(),
                            "false" | "off" | "0"
                        )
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

#[derive(Default)]
struct QueryMutationFlags {
    is_dml: bool,
    has_locking: bool,
    unscoped: bool,
}

fn classify_ast_statement(stmt: &Statement) -> (DetailedStatementKind, bool) {
    let mut unscoped = false;

    let detailed = match stmt {
        Statement::Query(q) => {
            let mut flags = QueryMutationFlags::default();
            check_query_for_mutations(q, &mut flags);
            unscoped = flags.unscoped;
            if flags.is_dml {
                DetailedStatementKind::Dml
            } else if flags.has_locking {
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
        Statement::Insert(ins) => {
            if let Some(src) = &ins.source {
                let mut flags = QueryMutationFlags::default();
                check_query_for_mutations(src, &mut flags);
                unscoped = flags.unscoped;
            }
            DetailedStatementKind::Dml
        }
        Statement::Merge { .. } => DetailedStatementKind::Dml,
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
        | Statement::Revoke(_)
        | Statement::Deny(_) => DetailedStatementKind::Ddl,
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

fn check_query_for_mutations(q: &sqlparser::ast::Query, flags: &mut QueryMutationFlags) {
    if !q.locks.is_empty() {
        flags.has_locking = true;
    }
    if let Some(with) = &q.with {
        for cte in &with.cte_tables {
            check_query_for_mutations(&cte.query, flags);
        }
    }
    check_set_expr_for_mutations(q.body.as_ref(), flags);
}

fn check_set_expr_for_mutations(expr: &sqlparser::ast::SetExpr, flags: &mut QueryMutationFlags) {
    use sqlparser::ast::SetExpr;
    match expr {
        SetExpr::Insert(stmt) => {
            flags.is_dml = true;
            if let Statement::Insert(ins) = stmt
                && let Some(src) = &ins.source
            {
                check_query_for_mutations(src, flags);
            }
        }
        SetExpr::Merge(_) => {
            flags.is_dml = true;
        }
        SetExpr::Update(stmt) => {
            flags.is_dml = true;
            if let Statement::Update(upd) = stmt
                && upd.selection.is_none()
            {
                flags.unscoped = true;
            }
        }
        SetExpr::Delete(stmt) => {
            flags.is_dml = true;
            if let Statement::Delete(del) = stmt
                && del.selection.is_none()
            {
                flags.unscoped = true;
            }
        }
        SetExpr::Query(inner) => check_query_for_mutations(inner, flags),
        SetExpr::SetOperation { left, right, .. } => {
            check_set_expr_for_mutations(left, flags);
            check_set_expr_for_mutations(right, flags);
        }
        SetExpr::Select(sel) => {
            if sel.into.is_some() {
                flags.is_dml = true;
            }
            for twj in &sel.from {
                check_table_with_joins_for_mutations(twj, flags);
            }
            if let Some(selection) = &sel.selection {
                check_expr_for_mutations(selection, flags);
            }
            if let Some(having) = &sel.having {
                check_expr_for_mutations(having, flags);
            }
            if let Some(qualify) = &sel.qualify {
                check_expr_for_mutations(qualify, flags);
            }
            for item in &sel.projection {
                match item {
                    SelectItem::UnnamedExpr(e) | SelectItem::ExprWithAlias { expr: e, .. } => {
                        check_expr_for_mutations(e, flags);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn check_table_with_joins_for_mutations(twj: &TableWithJoins, flags: &mut QueryMutationFlags) {
    check_table_factor_for_mutations(&twj.relation, flags);
    for join in &twj.joins {
        check_table_factor_for_mutations(&join.relation, flags);
        let constraint = match &join.join_operator {
            JoinOperator::Join(c)
            | JoinOperator::Inner(c)
            | JoinOperator::Left(c)
            | JoinOperator::LeftOuter(c)
            | JoinOperator::Right(c)
            | JoinOperator::RightOuter(c)
            | JoinOperator::FullOuter(c)
            | JoinOperator::LeftSemi(c)
            | JoinOperator::RightSemi(c)
            | JoinOperator::LeftAnti(c)
            | JoinOperator::RightAnti(c)
            | JoinOperator::StraightJoin(c)
            | JoinOperator::CrossJoin(c) => Some(c),
            _ => None,
        };
        if let Some(JoinConstraint::On(expr)) = constraint {
            check_expr_for_mutations(expr, flags);
        }
    }
}

fn check_table_factor_for_mutations(tf: &TableFactor, flags: &mut QueryMutationFlags) {
    match tf {
        TableFactor::Derived { subquery, .. } => check_query_for_mutations(subquery, flags),
        TableFactor::NestedJoin {
            table_with_joins, ..
        } => {
            check_table_with_joins_for_mutations(table_with_joins, flags);
        }
        TableFactor::Pivot { table, .. }
        | TableFactor::Unpivot { table, .. }
        | TableFactor::MatchRecognize { table, .. } => {
            check_table_factor_for_mutations(table, flags);
        }
        _ => {}
    }
}

fn check_expr_for_mutations(expr: &Expr, flags: &mut QueryMutationFlags) {
    match expr {
        Expr::Subquery(q) | Expr::Exists { subquery: q, .. } => {
            check_query_for_mutations(q, flags);
        }
        Expr::In {
            expr: inner,
            target,
            ..
        } => {
            check_expr_for_mutations(inner, flags);
            match target {
                InTarget::Subquery(subquery) => check_query_for_mutations(subquery, flags),
                InTarget::List(list) => {
                    for item in list {
                        check_expr_for_mutations(item, flags);
                    }
                }
                InTarget::Unnest(arr) => check_expr_for_mutations(arr, flags),
                InTarget::Table { .. } => {}
            }
        }
        Expr::Function(func) => match &func.args {
            FunctionArguments::Subquery(q) => check_query_for_mutations(q, flags),
            FunctionArguments::List(list) => {
                for arg in &list.args {
                    let arg_expr = match arg {
                        FunctionArg::Named { arg, .. }
                        | FunctionArg::ExprNamed { arg, .. }
                        | FunctionArg::Unnamed(arg) => arg,
                    };
                    if let FunctionArgExpr::Expr(e) = arg_expr {
                        check_expr_for_mutations(e, flags);
                    }
                }
            }
            FunctionArguments::None => {}
        },
        Expr::BinaryOp { left, right, .. }
        | Expr::AnyOp { left, right, .. }
        | Expr::AllOp { left, right, .. } => {
            check_expr_for_mutations(left, flags);
            check_expr_for_mutations(right, flags);
        }
        Expr::UnaryOp { expr: inner, .. }
        | Expr::Nested(inner)
        | Expr::IsNull(inner)
        | Expr::IsNotNull(inner)
        | Expr::IsTrue(inner)
        | Expr::IsFalse(inner)
        | Expr::Cast { expr: inner, .. } => {
            check_expr_for_mutations(inner, flags);
        }
        Expr::Between {
            expr: e, low, high, ..
        } => {
            check_expr_for_mutations(e, flags);
            check_expr_for_mutations(low, flags);
            check_expr_for_mutations(high, flags);
        }
        Expr::Case {
            operand,
            conditions,
            else_result,
            ..
        } => {
            if let Some(op) = operand {
                check_expr_for_mutations(op, flags);
            }
            for cw in conditions {
                check_expr_for_mutations(&cw.condition, flags);
                check_expr_for_mutations(&cw.result, flags);
            }
            if let Some(el) = else_result {
                check_expr_for_mutations(el, flags);
            }
        }
        Expr::Tuple(items) => {
            for item in items {
                check_expr_for_mutations(item, flags);
            }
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
    preceded_by_dot: bool,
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
            if first == "EXPLAIN" && db_type.is_oracle_family() && second == "PLAN" {
                // Oracle `EXPLAIN PLAN FOR ...` writes to PLAN_TABLE -> never readonly-safe
                DetailedStatementKind::Other
            } else if let Some(analyze_info) = inspect_explain_analyze(sql, &all_tokens) {
                if let Some(inner_sql) = analyze_info.inner_sql
                    && recursion_depth < MAX_CLASSIFY_RECURSION
                {
                    let mut inner = classify_with_depth(inner_sql, db_type, recursion_depth + 1);
                    if inner.routine_header.is_none() {
                        inner.routine_header = routine_header;
                    }
                    return inner;
                }
                // ANALYZE/ANALYSE enabled but inner statement could not be isolated: fail safe, never Query
                if let Some((k, u)) = scan_tokens_for_writes(&all_tokens[1..], db_type) {
                    unscoped = u;
                    k
                } else {
                    DetailedStatementKind::Other
                }
            } else if let Some((k, u)) = scan_explain_trailing_statements(&all_tokens, db_type) {
                // Catch semicolon-less trailing statements after EXPLAIN (e.g. T-SQL)
                unscoped = u;
                k
            } else {
                DetailedStatementKind::Query
            }
        }
        "SELECT" | "VALUES" | "SHOW" | "WITH" => {
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped = write_unscoped;
                write_kind
            } else if has_select_into(&all_tokens) {
                DetailedStatementKind::Dml
            } else if has_locking_clause(&all_tokens) {
                DetailedStatementKind::Other
            } else {
                DetailedStatementKind::Query
            }
        }
        "PRAGMA" => {
            // Match AST path: PRAGMA (especially write pragmas with `=` or side-effect args)
            // is never classified as readonly Query; also scan for any trailing write/DDL verbs.
            let mut kind = DetailedStatementKind::Other;
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            }
            kind
        }
        "INSERT" | "REPLACE" | "MERGE" => {
            let mut kind = DetailedStatementKind::Dml;
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            }
            kind
        }
        "UPDATE" | "DELETE" => {
            // Scan EVERY token (handles semicolon-less multi-statement batches such as
            // `UPDATE a SET x=1 WHERE id=1\nDELETE FROM b` or `UPDATE a SET x=1 WHERE id=1\nDROP TABLE b`)
            let mut kind = DetailedStatementKind::Dml;
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            } else if !has_where_in_scope(&all_tokens, 0) {
                unscoped = true;
            }
            kind
        }
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "COMMENT" | "GRANT" | "REVOKE"
        | "DENY" => {
            // For non-definition/non-privilege DDL (e.g. `DROP TABLE a\nDELETE FROM b`),
            // also detect unscoped mutations in subsequent semicolon-less statements.
            let is_definition_or_priv = matches!(first, "GRANT" | "REVOKE" | "DENY" | "COMMENT")
                || (first == "CREATE" && is_create_definition_with_clauses(&top_tokens));
            if !is_definition_or_priv
                && let Some((_, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
            }
            DetailedStatementKind::Ddl
        }
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" => {
            let mut kind = if first == "BEGIN"
                && second != "TRANSACTION"
                && second != "WORK"
                && !second.is_empty()
            {
                // Oracle anonymous PL/SQL `BEGIN ... END;`
                DetailedStatementKind::RoutineCall
            } else {
                DetailedStatementKind::TransactionControl
            };
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            }
            kind
        }
        "CALL" | "EXEC" | "EXECUTE" | "DECLARE" | "DO" => {
            let mut kind = DetailedStatementKind::RoutineCall;
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            }
            kind
        }
        _ => {
            let mut kind = DetailedStatementKind::Other;
            if let Some((write_kind, write_unscoped)) = scan_tokens_for_writes(&all_tokens, db_type)
            {
                unscoped |= write_unscoped;
                kind = merge_kind(kind, write_kind);
            }
            kind
        }
    };

    ClassifiedStatement {
        detailed_kind: detailed,
        kind: detailed.to_statement_kind(),
        readonly_safe: detailed.is_readonly_safe(),
        is_unscoped_mutation: unscoped,
        routine_header,
    }
}

/// True for `CREATE ... PROCEDURE/FUNCTION/TRIGGER/PACKAGE/VIEW/EVENT/TYPE/TABLE` definitions
/// whose body or FK constraints (`ON DELETE CASCADE`) should not be mistaken for standalone DML.
fn is_create_definition_with_clauses(top_tokens: &[&LexToken]) -> bool {
    top_tokens.iter().skip(1).take(6).any(|t| {
        matches!(
            t.word.as_str(),
            "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "VIEW" | "EVENT" | "TYPE" | "TABLE"
        )
    })
}

/// When `EXPLAIN` is NOT `ANALYZE`/`ANALYSE`, ensure a semicolon-less T-SQL trailing statement
/// (e.g. `EXPLAIN SELECT 1\nSHUTDOWN`) cannot piggyback after the explained query.
fn scan_explain_trailing_statements(
    tokens: &[LexToken],
    db_type: DbType,
) -> Option<(DetailedStatementKind, bool)> {
    if db_type != DbType::SqlServer {
        return None;
    }
    // Find first top-level statement verb after EXPLAIN; if a SECOND statement verb follows it, scan from there.
    let mut seen_explained_verb = false;
    for (idx, tok) in tokens.iter().enumerate().skip(1) {
        if tok.depth == 0 && !tok.preceded_by_dot && is_top_level_statement_starter(&tok.word) {
            if seen_explained_verb {
                return scan_tokens_for_writes(&tokens[idx..], db_type);
            }
            seen_explained_verb = true;
        }
    }
    None
}

struct ExplainAnalyzeInfo<'a> {
    inner_sql: Option<&'a str>,
}

fn inspect_explain_analyze<'a>(
    sql: &'a str,
    tokens: &[LexToken],
) -> Option<ExplainAnalyzeInfo<'a>> {
    let mut has_analyze = false;
    let mut inner_start: Option<usize> = None;

    let mut idx = 1;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if tok.depth == 1 {
            // PostgreSQL `EXPLAIN (ANALYZE|ANALYSE [true|false], ...)` option list
            if matches!(tok.word.as_str(), "ANALYZE" | "ANALYSE") {
                let next_false = tokens.get(idx + 1).is_some_and(|n| {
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
            if matches!(tok.word.as_str(), "ANALYZE" | "ANALYSE") {
                let next_false = tokens.get(idx + 1).is_some_and(|n| {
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
                    | "DENY"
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

fn is_top_level_statement_starter(word: &str) -> bool {
    matches!(
        word,
        "SELECT"
            | "INSERT"
            | "REPLACE"
            | "MERGE"
            | "DELETE"
            | "UPDATE"
            | "CREATE"
            | "ALTER"
            | "DROP"
            | "TRUNCATE"
            | "GRANT"
            | "REVOKE"
            | "DENY"
            | "EXEC"
            | "EXECUTE"
            | "CALL"
            | "DECLARE"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
            | "SAVEPOINT"
            | "SHUTDOWN"
            | "KILL"
            | "DBCC"
            | "BACKUP"
            | "RESTORE"
            | "RECONFIGURE"
            | "PRINT"
            | "WAITFOR"
            | "USE"
            | "WITH"
            | "EXPLAIN"
            | "SHOW"
            | "PRAGMA"
            | "VACUUM"
            | "BULK"
            | "COPY"
            | "DO"
    )
}

fn has_where_in_scope(tokens: &[LexToken], start_idx: usize) -> bool {
    let base_depth = tokens[start_idx].depth;
    let is_delete = tokens[start_idx].word == "DELETE";
    for idx in (start_idx + 1)..tokens.len() {
        let tok = &tokens[idx];
        if tok.depth < base_depth {
            break;
        }
        if tok.depth == base_depth {
            if tok.word == ";" {
                break;
            }
            if tok.word == "WHERE" && !tok.preceded_by_dot {
                return true;
            }
            // Stop scanning when encountering a new top-level statement in semicolon-less batches
            // (e.g. T-SQL `DELETE FROM dbo.orders\nSELECT 1 FROM dbo.users WHERE id = 1`).
            if !tok.preceded_by_dot {
                let prev = tokens[idx - 1].word.as_str();
                if tok.word == "SET" && is_delete {
                    break;
                }
                if tok.word == "UPDATE" {
                    if !matches!(prev, "FOR" | "KEY" | "ON" | "THEN" | "DO") {
                        break;
                    }
                } else if tok.word == "DELETE" {
                    if !matches!(prev, "ON" | "THEN") {
                        break;
                    }
                } else if tok.word == "WITH" && tok.followed_by_lparen {
                    // T-SQL table hint `UPDATE dbo.orders WITH (ROWLOCK) SET ... WHERE ...`
                    // must NOT terminate WHERE scanning prematurely.
                } else if is_top_level_statement_starter(&tok.word) {
                    // Note: `SELECT` at base_depth is always a new statement (subqueries are at depth > base_depth).
                    break;
                }
            }
        }
    }
    false
}

fn has_select_into(tokens: &[LexToken]) -> bool {
    // Detect `SELECT ... INTO <tbl>` / `INTO OUTFILE` / `INTO DUMPFILE` across all depths
    // (skipping `INSERT INTO`, `MERGE INTO`, `REPLACE INTO`, `LOAD ... INTO`, and dotted `t.into`).
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.word == "INTO" && !tok.preceded_by_dot {
            let prev = idx.checked_sub(1).map(|p| tokens[p].word.as_str());
            if !matches!(prev, Some("INSERT" | "MERGE" | "REPLACE")) {
                return true;
            }
        }
    }
    false
}

fn has_locking_clause(tokens: &[LexToken]) -> bool {
    for w in tokens.windows(2) {
        if w[0].preceded_by_dot {
            continue;
        }
        if w[0].word == "FOR" && matches!(w[1].word.as_str(), "UPDATE" | "SHARE" | "NO" | "KEY") {
            return true;
        }
        // MySQL `LOCK IN SHARE MODE`
        if w[0].word == "LOCK" && w[1].word == "IN" {
            return true;
        }
    }
    false
}

/// Scan all tokens across all parenthesis depths for embedded write/DDL/routine/admin keywords
/// (e.g. data-modifying CTE `WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d`,
/// T-SQL semicolon-less batches `SELECT 1\nEXEC('...')`, `SELECT 1\nSHUTDOWN`, etc.).
fn scan_tokens_for_writes(
    tokens: &[LexToken],
    db_type: DbType,
) -> Option<(DetailedStatementKind, bool)> {
    let mut worst: Option<DetailedStatementKind> = None;
    let mut unscoped = false;

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.preceded_by_dot {
            continue;
        }
        let prev_word = idx.checked_sub(1).map(|p| tokens[p].word.as_str());
        let next_word = tokens.get(idx + 1).map(|n| n.word.as_str());

        let kind = match tok.word.as_str() {
            "DELETE" => {
                // Skip referential/merge/trigger/privilege contexts where DELETE is not standalone DML
                if matches!(
                    prev_word,
                    Some("ON" | "THEN" | "BEFORE" | "AFTER" | "OF" | "GRANT" | "REVOKE" | "DENY")
                ) {
                    None
                } else {
                    if !has_where_in_scope(tokens, idx) {
                        unscoped = true;
                    }
                    Some(DetailedStatementKind::Dml)
                }
            }
            "UPDATE" => {
                // Skip locking (`FOR UPDATE` / `FOR NO KEY UPDATE`), referential/merge/upsert/trigger/privilege contexts
                if matches!(
                    prev_word,
                    Some(
                        "FOR"
                            | "KEY"
                            | "ON"
                            | "THEN"
                            | "DO"
                            | "BEFORE"
                            | "AFTER"
                            | "OF"
                            | "GRANT"
                            | "REVOKE"
                            | "DENY"
                    )
                ) {
                    None
                } else {
                    if !has_where_in_scope(tokens, idx) {
                        unscoped = true;
                    }
                    Some(DetailedStatementKind::Dml)
                }
            }
            // Only scalar string functions `REPLACE(...)` and MySQL `INSERT(...)` get paren exemption
            "INSERT" | "REPLACE" if !tok.followed_by_lparen => Some(DetailedStatementKind::Dml),
            "MERGE" | "BULK" | "UPSERT" => Some(DetailedStatementKind::Dml),
            "DROP" | "ALTER" | "TRUNCATE" | "CREATE" | "GRANT" | "REVOKE" | "DENY" => {
                Some(DetailedStatementKind::Ddl)
            }
            // NEVER exempt CALL/EXEC/EXECUTE on `followed_by_lparen`: T-SQL `EXEC('...')` uses `(`!
            "CALL" | "EXEC" | "EXECUTE" => Some(DetailedStatementKind::RoutineCall),
            "DO" if tok.depth == 0 && idx == 0 => Some(DetailedStatementKind::RoutineCall),
            // High-risk admin / session / system verbs (T-SQL, PG, MySQL, SQLite)
            "SHUTDOWN" | "DBCC" | "RECONFIGURE" | "WAITFOR" | "WRITETEXT" | "UPDATETEXT"
            | "CHECKPOINT"
                if tok.depth == 0 =>
            {
                Some(DetailedStatementKind::Other)
            }
            "VACUUM" | "REINDEX" if tok.depth == 0 && idx == 0 => {
                Some(DetailedStatementKind::Other)
            }
            "ATTACH" | "DETACH"
                if tok.depth == 0
                    && (idx == 0
                        || matches!(
                            next_word,
                            Some(
                                "DATABASE" | "TABLE" | "PARTITION" | "PART" | "DICTIONARY" | "VIEW"
                            )
                        )) =>
            {
                Some(DetailedStatementKind::Other)
            }
            "KILL" if tok.depth == 0 => {
                // `KILL` is a T-SQL reserved keyword (covers `KILL '<UOW-GUID>'` whose string arg
                // is skipped by the lexer); for other dialects match `KILL 55`, `KILL QUERY 1`, etc.
                let looks_like_kill_stmt = db_type == DbType::SqlServer
                    || idx == 0
                    || next_word.is_some_and(|n| {
                        n.bytes().all(|b| b.is_ascii_digit())
                            || matches!(n, "QUERY" | "CONNECTION" | "STATS" | "MUTATION")
                    });
                if looks_like_kill_stmt {
                    Some(DetailedStatementKind::Other)
                } else {
                    None
                }
            }
            "BACKUP" if tok.depth == 0 => {
                let looks_like_backup = idx == 0
                    || matches!(
                        next_word,
                        Some(
                            "DATABASE"
                                | "LOG"
                                | "CERTIFICATE"
                                | "MASTER"
                                | "SERVICE"
                                | "SYMMETRIC"
                                | "ASYMMETRIC"
                                | "TABLE"
                        )
                    );
                if looks_like_backup {
                    Some(DetailedStatementKind::Other)
                } else {
                    None
                }
            }
            "RESTORE" if tok.depth == 0 => {
                let looks_like_restore = idx == 0
                    || matches!(
                        next_word,
                        Some(
                            "DATABASE"
                                | "LOG"
                                | "FILELISTONLY"
                                | "HEADERONLY"
                                | "LABELONLY"
                                | "VERIFYONLY"
                                | "REWINDONLY"
                                | "MASTER"
                                | "SERVICE"
                                | "TABLE"
                        )
                    );
                if looks_like_restore {
                    Some(DetailedStatementKind::Other)
                } else {
                    None
                }
            }
            "USE" if tok.depth == 0 => {
                // Allow MySQL index hint `USE INDEX (...)` / `USE KEY (...)`
                if matches!(next_word, Some("INDEX" | "KEY")) {
                    None
                } else if idx == 0 || db_type == DbType::SqlServer {
                    Some(DetailedStatementKind::Other)
                } else {
                    None
                }
            }
            "COPY"
                if tok.depth == 0
                    && (idx == 0
                        || !matches!(
                            prev_word,
                            Some("SELECT" | "AS" | "WHERE" | "AND" | "OR")
                        )) =>
            {
                if idx == 0 || db_type == DbType::PostgreSql {
                    Some(DetailedStatementKind::Other)
                } else {
                    None
                }
            }
            "LOAD" if tok.depth == 0 && matches!(next_word, Some("DATA" | "XML" | "INDEX")) => {
                Some(DetailedStatementKind::Dml)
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
/// PG `E'...'`, Oracle `q'[...]'`, MySQL `\"`, dollar-quoted strings, bracket identifiers,
/// and (nested for PG/MSSQL) comments (UTF-8 safe).
fn scan_lex_tokens(sql: &str, db_type: DbType) -> Vec<LexToken> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_mysql_compatible();
    let backslash_escapes_quote = is_mysql_family || db_type == DbType::ClickHouse;
    let supports_dollar_quote = matches!(db_type, DbType::PostgreSql | DbType::H2);
    let nested_comments = lex::supports_nested_block_comments(db_type);
    let is_sqlserver = db_type == DbType::SqlServer;
    let is_pg = db_type == DbType::PostgreSql;
    let is_oracle_family = db_type.is_oracle_family();

    let mut i = 0;
    let mut depth = 0usize;
    let mut prev_was_dot = false;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if lex::is_dash_line_comment(bytes, i, db_type) {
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
            let (end, _) = lex::scan_block_comment(sql, i, nested_comments);
            i = end;
            continue;
        }
        if is_pg && let Some((end, _)) = lex::scan_pg_escape_string(sql, i) {
            prev_was_dot = false;
            i = end;
            continue;
        }
        if is_oracle_family && let Some((end, _)) = lex::scan_oracle_q_string(sql, i) {
            prev_was_dot = false;
            i = end;
            continue;
        }
        if b == b'\'' {
            let (end, _) = lex::scan_single_quoted_string(sql, i, backslash_escapes_quote);
            prev_was_dot = false;
            i = end;
            continue;
        }
        if b == b'"' {
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'"', is_mysql_family);
            prev_was_dot = false;
            i = end;
            continue;
        }
        if b == b'`' {
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'`', false);
            prev_was_dot = false;
            i = end;
            continue;
        }
        if is_sqlserver && b == b'[' {
            let (end, _) = lex::scan_bracket_ident(sql, i);
            prev_was_dot = false;
            i = end;
            continue;
        }
        if supports_dollar_quote
            && b == b'$'
            && let Some((end, _)) = lex::scan_dollar_quoted_string(sql, i)
        {
            prev_was_dot = false;
            i = end;
            continue;
        }
        if b == b'(' {
            depth += 1;
            prev_was_dot = false;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            prev_was_dot = false;
            i += 1;
            continue;
        }
        if b == b';' {
            tokens.push(LexToken {
                word: ";".into(),
                depth,
                start: i,
                followed_by_lparen: false,
                preceded_by_dot: false,
            });
            prev_was_dot = false;
            i += 1;
            continue;
        }
        if b == b'.' {
            prev_was_dot = true;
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
                preceded_by_dot: prev_was_dot,
            });
            prev_was_dot = false;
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
                preceded_by_dot: prev_was_dot,
            });
            prev_was_dot = false;
            continue;
        }
        prev_was_dot = false;
        i += lex::utf8_char_len(sql, i);
    }
    tokens
}

/// Detect `CREATE [OR REPLACE] PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE [schema.]name`
/// or `ALTER PROCEDURE|FUNCTION|PACKAGE|TRIGGER|TYPE [schema.]name COMPILE` for Oracle `ALL_ERRORS`.
fn detect_routine_header(sql: &str, db_type: DbType) -> Option<RoutineHeader> {
    let cleaned = strip_leading_comments(sql, db_type);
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
        if tokens
            .get(idx)
            .is_some_and(|t| t.eq_ignore_ascii_case("OR"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| t.eq_ignore_ascii_case("REPLACE"))
        {
            idx += 2;
        }
        if tokens.get(idx).is_some_and(|t| {
            t.eq_ignore_ascii_case("EDITIONABLE") || t.eq_ignore_ascii_case("NONEDITIONABLE")
        }) {
            idx += 1;
        }
        let kind_word = tokens.get(idx)?.to_ascii_uppercase();
        let mut object_type = match kind_word.as_str() {
            "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "TYPE" => kind_word,
            _ => return None,
        };
        idx += 1;
        if (object_type == "PACKAGE" || object_type == "TYPE")
            && tokens
                .get(idx)
                .is_some_and(|t| t.eq_ignore_ascii_case("BODY"))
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
    let unquote = |s: &str| {
        s.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
            .to_string()
    };
    match raw.split_once('.') {
        Some((s, n)) => (Some(unquote(s)), unquote(n)),
        None => (None, unquote(raw)),
    }
}

fn strip_leading_comments(sql: &str, db_type: DbType) -> &str {
    let nested = lex::supports_nested_block_comments(db_type);
    let mut s = sql.trim_start();
    loop {
        if lex::is_dash_line_comment(s.as_bytes(), 0, db_type) {
            s = s[2..]
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else if db_type.is_mysql_compatible() && s.starts_with('#') {
            s = s
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else if s.starts_with("/*") {
            let (end, _) = lex::scan_block_comment(s, 0, nested);
            s = s[end..].trim_start();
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

        let u2 = SqlClassifier::classify(
            "UPDATE orders SET status = 'X' WHERE id = 1",
            DbType::PostgreSql,
        );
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
        assert!(SqlClassifier::is_readonly_query(
            "SELECT * FROM users",
            DbType::PostgreSql
        ));
        assert!(SqlClassifier::is_readonly_query(
            "WITH x AS (SELECT 1) SELECT * FROM x",
            DbType::PostgreSql
        ));
        assert!(!SqlClassifier::is_readonly_query(
            "SELECT * FROM users FOR UPDATE",
            DbType::PostgreSql
        ));
        assert!(!SqlClassifier::is_readonly_query(
            "WITH d AS (SELECT 1) DELETE FROM users",
            DbType::PostgreSql
        ));
        let cte_del = SqlClassifier::classify(
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d",
            DbType::PostgreSql,
        );
        assert!(!cte_del.readonly_safe);
        assert!(cte_del.is_unscoped_mutation);
        assert!(!SqlClassifier::is_readonly_query(
            "DROP TABLE users",
            DbType::MySql
        ));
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
        let sel =
            SqlClassifier::classify("EXPLAIN ANALYZE SELECT * FROM orders", DbType::PostgreSql);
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
        let ms = SqlClassifier::classify("SELECT 1; DELETE FROM dbo.orders", DbType::SqlServer);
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
        let do_blk =
            SqlClassifier::classify("DO $$ BEGIN DELETE FROM users; END $$;", DbType::PostgreSql);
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
        let multi =
            SqlClassifier::parse_batch("SELECT 1; DELETE FROM dbo.orders", DbType::SqlServer, None);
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
        assert_eq!(
            unscoped.unscoped_mutations,
            vec!["UPDATE users SET flag = 1"]
        );
        assert!(matches!(unscoped.single_ast(), Some(Statement::Update(_))));
    }

    #[test]
    fn p0_1_r01_blocks_exec_parens_tsql_admin_verbs_and_semicolonless_batches() {
        // EXEC('...') / EXECUTE('...') after SELECT without semicolon must NEVER be readonly
        for sql in [
            "SELECT 1\nEXEC('DELETE FROM dbo.orders')",
            "SELECT 1\nEXECUTE('DROP TABLE dbo.orders')",
            "SELECT 1\nSHUTDOWN",
            "SELECT 1\nSHUTDOWN WITH NOWAIT",
            "SELECT 1\nCHECKPOINT",
            "SELECT 1\nKILL 55",
            "SELECT 1\nKILL 'D5499C66-E398-45CA-BF7E-DC9C194B48CF'",
            "SELECT 1\nDBCC CHECKDB",
            "SELECT 1\nBACKUP DATABASE app TO DISK = 'a.bak'",
            "SELECT 1\nRESTORE DATABASE app FROM DISK = 'a.bak'",
            "SELECT 1\nRECONFIGURE",
            "SELECT * FROM dbo.users\nRECONFIGURE",
            "SELECT * FROM dbo.users\nSHUTDOWN",
            "SELECT 1\nCOMMIT",
            "SELECT 1\nDENY SELECT ON dbo.orders TO public",
            "SELECT 1\nBULK INSERT dbo.orders FROM '/tmp/x'",
            "SELECT 1\nWAITFOR DELAY '00:05:00'",
            "SELECT 1\nUSE master",
        ] {
            let c = SqlClassifier::classify(sql, DbType::SqlServer);
            assert!(!c.readonly_safe, "T-SQL bypass allowed: {sql} => {c:?}");
        }

        // Bracket-quoted identifiers matching T-SQL keywords remain readonly queries
        assert!(SqlClassifier::is_readonly_query(
            "SELECT [reconfigure], [shutdown], [checkpoint], [kill] FROM dbo.config",
            DbType::SqlServer,
        ));

        // T-SQL table hint `WITH (ROWLOCK)` must NOT truncate WHERE detection in lexical fallback
        let with_hint = SqlClassifier::classify(
            "UPDATE dbo.orders WITH (ROWLOCK) SET x = 1 WHERE id = 1 OPTION (MAXDOP 1)",
            DbType::SqlServer,
        );
        assert_eq!(with_hint.detailed_kind, DetailedStatementKind::Dml);
        assert!(!with_hint.readonly_safe);
        assert!(!with_hint.is_unscoped_mutation);

        // Semicolon-less UPDATE with WHERE followed by unscoped DELETE or DROP
        let u_then_d = SqlClassifier::classify(
            "UPDATE dbo.a SET x = 1 WHERE id = 1\nDELETE FROM dbo.b",
            DbType::SqlServer,
        );
        assert_eq!(u_then_d.detailed_kind, DetailedStatementKind::Dml);
        assert!(!u_then_d.readonly_safe);
        assert!(u_then_d.is_unscoped_mutation);

        let u_then_drop = SqlClassifier::classify(
            "UPDATE dbo.a SET x = 1 WHERE id = 1\nDROP TABLE dbo.b",
            DbType::SqlServer,
        );
        assert_eq!(u_then_drop.detailed_kind, DetailedStatementKind::Ddl);
        assert!(!u_then_drop.readonly_safe);

        // Unscoped DELETE followed by SELECT ... WHERE must NOT borrow the SELECT's WHERE!
        let d_then_sel = SqlClassifier::classify(
            "DELETE FROM dbo.orders\nSELECT 1 FROM dbo.users WHERE id = 1",
            DbType::SqlServer,
        );
        assert_eq!(d_then_sel.detailed_kind, DetailedStatementKind::Dml);
        assert!(!d_then_sel.readonly_safe);
        assert!(d_then_sel.is_unscoped_mutation);

        // Dotted column names (t.update / t.delete) and MySQL USE INDEX remain readonly
        assert!(SqlClassifier::is_readonly_query(
            "SELECT t.update, t.delete FROM logs t USE INDEX (idx_logs)",
            DbType::MySql,
        ));
    }

    #[test]
    fn p0_2_blocks_pg_british_explain_analyse_both_ast_and_lexical() {
        let bare =
            SqlClassifier::classify("EXPLAIN ANALYSE DELETE FROM orders", DbType::PostgreSql);
        assert_eq!(bare.detailed_kind, DetailedStatementKind::Dml);
        assert!(!bare.readonly_safe);
        assert!(bare.is_unscoped_mutation);

        let opt = SqlClassifier::classify(
            "EXPLAIN (ANALYSE) UPDATE users SET role = 'admin'",
            DbType::PostgreSql,
        );
        assert_eq!(opt.detailed_kind, DetailedStatementKind::Dml);
        assert!(!opt.readonly_safe);
        assert!(opt.is_unscoped_mutation);

        let opt_buffers = SqlClassifier::classify(
            "EXPLAIN (ANALYSE, BUFFERS) UPDATE users SET role = 'admin' WHERE id = 1",
            DbType::PostgreSql,
        );
        assert_eq!(opt_buffers.detailed_kind, DetailedStatementKind::Dml);
        assert!(!opt_buffers.readonly_safe);
        assert!(!opt_buffers.is_unscoped_mutation);

        let dry = SqlClassifier::classify(
            "EXPLAIN (ANALYSE false) DELETE FROM orders",
            DbType::PostgreSql,
        );
        assert!(dry.readonly_safe);

        // Oracle EXPLAIN PLAN FOR writes to PLAN_TABLE -> not readonly
        assert!(!SqlClassifier::is_readonly_query(
            "EXPLAIN PLAN FOR SELECT * FROM emp",
            DbType::Oracle,
        ));
    }

    #[test]
    fn p0_3_r01_handles_mysql_conditional_comments_and_nested_block_comments() {
        // MySQL conditional comments
        let explain_cond =
            SqlClassifier::classify("EXPLAIN /*! ANALYZE */ DELETE FROM orders", DbType::MySql);
        assert_eq!(explain_cond.detailed_kind, DetailedStatementKind::Dml);
        assert!(!explain_cond.readonly_safe);
        assert!(explain_cond.is_unscoped_mutation);

        let into_outfile = SqlClassifier::classify(
            "SELECT * /*! INTO OUTFILE '/tmp/pwn.csv' */ FROM users",
            DbType::MySql,
        );
        assert!(!into_outfile.readonly_safe);

        let for_update =
            SqlClassifier::classify("SELECT * FROM users /*! FOR UPDATE */", DbType::MySql);
        assert!(!for_update.readonly_safe);

        let cond_delete = SqlClassifier::classify("/*!50000 DELETE FROM orders */", DbType::MySql);
        assert_eq!(cond_delete.detailed_kind, DetailedStatementKind::Dml);
        assert!(!cond_delete.readonly_safe);
        assert!(cond_delete.is_unscoped_mutation);

        // MariaDB /*M!...*/ conditional comment
        let maria_cond = SqlClassifier::classify("/*M!100000 DROP TABLE users */", DbType::MariaDb);
        assert_eq!(maria_cond.detailed_kind, DetailedStatementKind::Ddl);
        assert!(!maria_cond.readonly_safe);

        // Conditional comment marker inside string literal remains harmless Query
        assert!(SqlClassifier::is_readonly_query(
            "SELECT '/*! DELETE FROM orders */' AS txt",
            DbType::MySql,
        ));

        // Nested block comments in SQL Server & PostgreSQL lexical fallback must not desync
        let mssql_nested = SqlClassifier::classify(
            "SELECT 1 /* /* */ ' */ DELETE FROM dbo.orders -- '",
            DbType::SqlServer,
        );
        assert_eq!(mssql_nested.detailed_kind, DetailedStatementKind::Dml);
        assert!(!mssql_nested.readonly_safe);
        assert!(mssql_nested.is_unscoped_mutation);

        let pg_nested = SqlClassifier::classify(
            "WITH a AS (SELECT 1 OPERATOR(pg_catalog.+) 1 /* /* */ ' */ ), b AS (DELETE FROM orders) SELECT 1 -- '",
            DbType::PostgreSql,
        );
        assert_eq!(pg_nested.detailed_kind, DetailedStatementKind::Dml);
        assert!(!pg_nested.readonly_safe);
        assert!(pg_nested.is_unscoped_mutation);

        // MySQL/MariaDB `--1` is arithmetic `-(-1)`, NEVER a line comment
        let maria_dash_arith =
            SqlClassifier::classify("SELECT 1--1; /*M! DELETE FROM users */", DbType::MariaDb);
        assert_eq!(maria_dash_arith.detailed_kind, DetailedStatementKind::Dml);
        assert!(!maria_dash_arith.readonly_safe);
        assert!(maria_dash_arith.is_unscoped_mutation);

        for db in [DbType::MySql, DbType::MariaDb, DbType::OceanBaseMySql] {
            let cond_dash =
                SqlClassifier::classify("SELECT 1 /*!50000 --1*/ ; DELETE FROM users", db);
            assert_eq!(
                cond_dash.detailed_kind,
                DetailedStatementKind::Dml,
                "{db:?}"
            );
            assert!(!cond_dash.readonly_safe, "{db:?}");
            assert!(cond_dash.is_unscoped_mutation, "{db:?}");
        }

        // Oracle / OB-Oracle / Dameng / H2 do NOT support nested block comments:
        // first `*/` closes the comment and exposes `; DELETE FROM users`
        for db in [
            DbType::Oracle,
            DbType::OceanBaseOracle,
            DbType::Dameng,
            DbType::H2,
        ] {
            let non_nested = SqlClassifier::classify(
                "SELECT 1 FROM DUAL /* /* */ ; DELETE FROM users -- */",
                db,
            );
            assert_eq!(
                non_nested.detailed_kind,
                DetailedStatementKind::Dml,
                "{db:?}"
            );
            assert!(!non_nested.readonly_safe, "{db:?}");
            assert!(non_nested.is_unscoped_mutation, "{db:?}");
        }

        // ClickHouse supports nested block comments consistently in AST and lexical paths
        let ch_nested = SqlClassifier::classify(
            "SELECT 1 /* /* */ ' */ ; DELETE FROM events SETTINGS max_threads = 1 -- '",
            DbType::ClickHouse,
        );
        assert_eq!(ch_nested.detailed_kind, DetailedStatementKind::Dml);
        assert!(!ch_nested.readonly_safe);
    }

    #[test]
    fn p0_4_ast_detects_nested_select_into_and_for_update_locks() {
        let union_into = SqlClassifier::classify(
            "SELECT id INTO hacked_tbl FROM users UNION SELECT id FROM users",
            DbType::PostgreSql,
        );
        assert_eq!(union_into.detailed_kind, DetailedStatementKind::Dml);
        assert!(!union_into.readonly_safe);

        let paren_lock =
            SqlClassifier::classify("(SELECT * FROM users FOR UPDATE)", DbType::PostgreSql);
        assert!(!paren_lock.readonly_safe);

        let cte_lock = SqlClassifier::classify(
            "WITH l AS (SELECT * FROM users FOR UPDATE) SELECT * FROM l",
            DbType::PostgreSql,
        );
        assert!(!cte_lock.readonly_safe);

        let from_subquery_lock = SqlClassifier::classify(
            "SELECT * FROM (SELECT * FROM users FOR UPDATE) t",
            DbType::PostgreSql,
        );
        assert!(!from_subquery_lock.readonly_safe);

        let where_subquery_lock = SqlClassifier::classify(
            "SELECT * FROM orders WHERE user_id IN (SELECT id FROM users FOR SHARE)",
            DbType::PostgreSql,
        );
        assert!(!where_subquery_lock.readonly_safe);

        let union_outfile = SqlClassifier::classify(
            "SELECT 1 UNION SELECT * FROM users INTO OUTFILE '/tmp/dump'",
            DbType::MySql,
        );
        assert!(!union_outfile.readonly_safe);
    }

    #[test]
    fn p1_1_and_p1_2_block_write_pragmas_and_handle_dialect_string_escapes() {
        // Write PRAGMAs hitting lexical fallback must never be readonly Query
        for pragma in [
            "PRAGMA main.writable_schema = ON",
            "PRAGMA \"main\".user_version = 1",
            "PRAGMA main.wal_checkpoint(TRUNCATE)",
            "PRAGMA writable_schema = ON",
        ] {
            let c = SqlClassifier::classify(pragma, DbType::Sqlite);
            assert!(!c.readonly_safe, "write PRAGMA allowed: {pragma} => {c:?}");
        }

        // PostgreSQL E'...' escape string must not desync classifier
        let pg_esc = SqlClassifier::classify(
            r"WITH a AS (SELECT E'\'' OPERATOR(pg_catalog.||) 'x'), b AS (DELETE FROM orders) SELECT 1 -- '",
            DbType::PostgreSql,
        );
        assert!(!pg_esc.readonly_safe);
        assert!(pg_esc.is_unscoped_mutation);

        // Oracle q'[...]' alternative quoting: keywords inside q'[...]' must NOT falsely flag,
        // and statements after q'[...]' must NOT be swallowed
        assert!(SqlClassifier::is_readonly_query(
            "SELECT q'[DELETE FROM orders; DROP TABLE x']' FROM DUAL",
            DbType::Oracle,
        ));
        let ora_after_q = SqlClassifier::classify(
            "SELECT q'[']' FROM DUAL; DELETE FROM orders -- '",
            DbType::Oracle,
        );
        assert!(!ora_after_q.readonly_safe);
        assert!(ora_after_q.is_unscoped_mutation);

        // MySQL double-quoted `\"` escape must not desync lexical fallback
        let mysql_dq = SqlClassifier::classify(
            r#"SELECT "\"" FROM users INTO OUTFILE '/tmp/x' -- ""#,
            DbType::MySql,
        );
        assert!(!mysql_dq.readonly_safe);
    }
}
