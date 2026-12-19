use mdd_core::{DbType, StatementKind};
use serde::{Deserialize, Serialize};
use sqlparser::ast::Statement;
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

/// Classifies SQL statements, validates read-only safety, detects Oracle routine headers,
/// and accurately flags `UPDATE` / `DELETE` statements lacking a top-level `WHERE` clause.
pub struct SqlClassifier;

impl SqlClassifier {
    pub fn classify(sql: &str, db_type: DbType) -> ClassifiedStatement {
        let routine_header = detect_routine_header(sql);

        // Try sqlparser AST first for high-accuracy classification & unscoped mutation check
        if let Some(ast_result) = classify_via_ast(sql, db_type, routine_header.clone()) {
            return ast_result;
        }

        // Lexical fallback for dialect extensions (Oracle PL/SQL, SHOWPLAN, etc.)
        classify_lexically(sql, routine_header)
    }

    pub fn is_readonly_query(sql: &str, db_type: DbType) -> bool {
        Self::classify(sql, db_type).readonly_safe
    }

    pub fn is_unscoped_mutation(sql: &str, db_type: DbType) -> bool {
        Self::classify(sql, db_type).is_unscoped_mutation
    }
}

fn classify_via_ast(
    sql: &str,
    db_type: DbType,
    routine_header: Option<RoutineHeader>,
) -> Option<ClassifiedStatement> {
    let parsed = match db_type {
        DbType::PostgreSql => Parser::parse_sql(&ParserPg {}, sql),
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
            Parser::parse_sql(&ParserMySql {}, sql)
        }
        DbType::SqlServer => Parser::parse_sql(&ParserMsSql {}, sql),
        DbType::Sqlite => Parser::parse_sql(&ParserSqlite {}, sql),
        DbType::ClickHouse => Parser::parse_sql(&ParserClickHouse {}, sql),
        _ => Parser::parse_sql(&GenericDialect {}, sql),
    }
    .ok()?;

    if parsed.len() != 1 {
        return None;
    }

    let stmt = &parsed[0];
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
        Statement::Explain { .. }
        | Statement::ShowTables { .. }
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
        | Statement::Comment { .. } => DetailedStatementKind::Ddl,
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. } => DetailedStatementKind::TransactionControl,
        Statement::Call(_) | Statement::Execute { .. } => DetailedStatementKind::RoutineCall,
        _ => DetailedStatementKind::Other,
    };

    Some(ClassifiedStatement {
        detailed_kind: detailed,
        kind: detailed.to_statement_kind(),
        readonly_safe: detailed.is_readonly_safe(),
        is_unscoped_mutation: unscoped,
        routine_header,
    })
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
                && upd.selection.is_none() {
                    *unscoped = true;
                }
        }
        SetExpr::Delete(stmt) => {
            *is_dml = true;
            if let Statement::Delete(del) = stmt
                && del.selection.is_none() {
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

fn classify_lexically(sql: &str, routine_header: Option<RoutineHeader>) -> ClassifiedStatement {
    let tokens = top_level_words(sql);
    let first = tokens.first().map(|s| s.as_str()).unwrap_or("");
    let second = tokens.get(1).map(|s| s.as_str()).unwrap_or("");

    let mut unscoped = false;
    let detailed = match first {
        "SELECT" | "VALUES" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "PRAGMA" => {
            // Check SELECT ... FOR UPDATE or SELECT ... INTO
            let has_for_update = tokens.windows(2).any(|w| w[0] == "FOR" && w[1] == "UPDATE");
            if has_for_update {
                DetailedStatementKind::Other
            } else {
                DetailedStatementKind::Query
            }
        }
        "WITH" => {
            // CTE followed by INSERT/UPDATE/DELETE/MERGE is DML, not Query!
            if tokens.iter().any(|t| t == "DELETE") {
                unscoped = !tokens.iter().any(|t| t == "WHERE");
                DetailedStatementKind::Dml
            } else if tokens.iter().any(|t| t == "UPDATE") {
                unscoped = !tokens.iter().any(|t| t == "WHERE");
                DetailedStatementKind::Dml
            } else if tokens.iter().any(|t| matches!(t.as_str(), "INSERT" | "MERGE")) {
                DetailedStatementKind::Dml
            } else {
                DetailedStatementKind::Query
            }
        }
        "INSERT" | "REPLACE" | "MERGE" => DetailedStatementKind::Dml,
        "UPDATE" | "DELETE" => {
            unscoped = !tokens.iter().any(|t| t == "WHERE");
            DetailedStatementKind::Dml
        }
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "COMMENT" | "GRANT" | "REVOKE" => {
            DetailedStatementKind::Ddl
        }
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" => {
            if first == "BEGIN" && second != "TRANSACTION" && second != "WORK" && !second.is_empty() {
                // Oracle anonymous PL/SQL `BEGIN ... END;`
                DetailedStatementKind::RoutineCall
            } else {
                DetailedStatementKind::TransactionControl
            }
        }
        "CALL" | "EXEC" | "EXECUTE" | "DECLARE" => DetailedStatementKind::RoutineCall,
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

/// Extract top-level uppercase keywords (depth == 0, outside comments and string literals).
fn top_level_words(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut words = Vec::new();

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
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if b == b'\'' || b == b'"' || b == b'`' {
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
                i += 1;
            }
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
            if depth == 0 {
                words.push(sql[start..i].to_ascii_uppercase());
            }
            continue;
        }
        i += 1;
    }
    words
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
}
