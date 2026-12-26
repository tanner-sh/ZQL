//! Lexically-safe DDL rewriting & extraction helpers for same-dialect index migration (#05)
//! and SQLite generated column expression preservation (#07).

use crate::lex::{
    is_dash_line_comment, is_ident_continue, match_mysql_conditional_comment_open,
    scan_block_comment, scan_bracket_ident, scan_dollar_quoted_string, scan_oracle_q_string,
    scan_pg_escape_string, scan_quoted_ident_or_str, scan_single_quoted_string,
    supports_nested_block_comments, utf8_char_len,
};
use crate::traits::DatabaseDialect;
use std::collections::HashMap;
use zql_core::DbType;

#[derive(Clone, Debug, PartialEq, Eq)]
struct LexToken<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    quoted: bool,
}

impl<'a> LexToken<'a> {
    fn is_keyword(&self, kw: &str) -> bool {
        !self.quoted && self.text.eq_ignore_ascii_case(kw)
    }

    fn unquoted_ident(&self) -> String {
        if !self.quoted {
            return self.text.to_string();
        }
        let s = self.text;
        if s.len() >= 2 {
            let bytes = s.as_bytes();
            if bytes[0] == b'"' && bytes[s.len() - 1] == b'"' {
                return s[1..s.len() - 1].replace("\"\"", "\"");
            }
            if bytes[0] == b'`' && bytes[s.len() - 1] == b'`' {
                return s[1..s.len() - 1].replace("``", "`");
            }
            if bytes[0] == b'[' && bytes[s.len() - 1] == b']' {
                return s[1..s.len() - 1].replace("]]", "]");
            }
        }
        s.to_string()
    }
}

/// Skip whitespace and SQL comments starting at `pos`.
fn skip_ws_and_comments(sql: &str, mut pos: usize, db_type: DbType) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let nested_block = supports_nested_block_comments(db_type);
    while pos < len {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if is_dash_line_comment(bytes, pos, db_type) {
            pos += 2;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if db_type.is_mysql_compatible() && b == b'#' {
            pos += 1;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < len && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
            if match_mysql_conditional_comment_open(bytes, pos, db_type).is_some() {
                break;
            }
            let (end, _) = scan_block_comment(sql, pos, nested_block);
            pos = end;
            continue;
        }
        break;
    }
    pos
}

/// Read the next lexical token starting at or after `pos`.
fn next_token(sql: &str, pos: usize, db_type: DbType) -> Option<LexToken<'_>> {
    let start = skip_ws_and_comments(sql, pos, db_type);
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start >= len {
        return None;
    }
    let b = bytes[start];
    let backslash_str = db_type.is_mysql_compatible() || db_type == DbType::ClickHouse;
    if db_type == DbType::PostgreSql
        && let Some((end, _)) = scan_pg_escape_string(sql, start)
    {
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if db_type.is_oracle_family()
        && let Some((end, _)) = scan_oracle_q_string(sql, start)
    {
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if matches!(db_type, DbType::PostgreSql | DbType::H2)
        && b == b'$'
        && let Some((end, _)) = scan_dollar_quoted_string(sql, start)
    {
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if b == b'\'' {
        let (end, _) = scan_single_quoted_string(sql, start, backslash_str);
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if b == b'"' {
        let (end, _) = scan_quoted_ident_or_str(sql, start, b'"', db_type.is_mysql_compatible());
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if b == b'`' {
        let (end, _) = scan_quoted_ident_or_str(sql, start, b'`', false);
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if b == b'[' && matches!(db_type, DbType::Sqlite | DbType::SqlServer) {
        let (end, _) = scan_bracket_ident(sql, start);
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: true,
        });
    }
    if b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii() {
        let mut end = start + utf8_char_len(sql, start);
        while end < len {
            let nb = bytes[end];
            if is_ident_continue(nb) || nb == b'$' || !nb.is_ascii() {
                end += utf8_char_len(sql, end);
            } else {
                break;
            }
        }
        return Some(LexToken {
            start,
            end,
            text: &sql[start..end],
            quoted: false,
        });
    }
    let end = start + utf8_char_len(sql, start);
    Some(LexToken {
        start,
        end,
        text: &sql[start..end],
        quoted: false,
    })
}

/// Consume an identifier optionally schema-qualified (`a`, `a.b`, `"a"."b"`).
/// Returns the byte offset immediately after the identifier chain.
fn consume_qualified_ident(sql: &str, pos: usize, db_type: DbType) -> Option<usize> {
    let first = next_token(sql, pos, db_type)?;
    if matches!(first.text, "(" | ")" | "," | ";" | ".") && !first.quoted {
        return None;
    }
    let mut end = first.end;
    while let Some(dot) = next_token(sql, end, db_type) {
        if !dot.quoted && dot.text == "." {
            let next_part = next_token(sql, dot.end, db_type)?;
            if matches!(next_part.text, "(" | ")" | "," | ";" | ".") && !next_part.quoted {
                return None;
            }
            end = next_part.end;
        } else {
            break;
        }
    }
    Some(end)
}

/// Lexically rewrite a same-dialect `CREATE [UNIQUE] INDEX ... ON ... (<exprs>) [WHERE <pred>]`
/// DDL to target `(target_schema, target_table, target_index_name)`, preserving expression keys,
/// collations, sort directions, `USING`/`INCLUDE`/`WITH`, and partial-index `WHERE` predicates.
///
/// Strictly follows each dialect's schema qualification rules:
/// - SQLite qualifies the index name (`"schema"."idx" ON "table"`) and NEVER the table name.
/// - Oracle / OceanBase-Oracle / Dameng qualify both index name and table name.
/// - PostgreSQL / MySQL / SQL Server / H2 qualify the table name (`"idx" ON "schema"."table"`).
pub fn rewrite_same_dialect_index_ddl(
    definition_sql: &str,
    dialect: &dyn DatabaseDialect,
    target_schema: Option<&str>,
    target_table: &str,
    target_index_name: &str,
) -> Option<String> {
    let db_type = dialect.db_type();
    let trimmed = definition_sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return None;
    }

    let t_create = next_token(trimmed, 0, db_type)?;
    if !t_create.is_keyword("CREATE") {
        return None;
    }
    let mut pos = t_create.end;
    let mut is_unique = false;

    let mut tok = next_token(trimmed, pos, db_type)?;
    if tok.is_keyword("UNIQUE") {
        is_unique = true;
        pos = tok.end;
        tok = next_token(trimmed, pos, db_type)?;
    }
    // Optional modifiers before INDEX (e.g. SQL Server CLUSTERED / NONCLUSTERED, Oracle BITMAP)
    let mut pre_index_mods: Vec<&str> = Vec::new();
    while !tok.is_keyword("INDEX") {
        if tok.is_keyword("CLUSTERED")
            || tok.is_keyword("NONCLUSTERED")
            || tok.is_keyword("BITMAP")
            || tok.is_keyword("FULLTEXT")
            || tok.is_keyword("SPATIAL")
        {
            pre_index_mods.push(tok.text);
            pos = tok.end;
            tok = next_token(trimmed, pos, db_type)?;
        } else {
            return None;
        }
    }
    pos = tok.end;

    // Optional CONCURRENTLY / IF NOT EXISTS after INDEX
    loop {
        let peek = next_token(trimmed, pos, db_type)?;
        if peek.is_keyword("CONCURRENTLY") {
            pos = peek.end;
            continue;
        }
        if peek.is_keyword("IF") {
            let t_not = next_token(trimmed, peek.end, db_type)?;
            let t_exists = next_token(trimmed, t_not.end, db_type)?;
            if t_not.is_keyword("NOT") && t_exists.is_keyword("EXISTS") {
                pos = t_exists.end;
                continue;
            }
            return None;
        }
        break;
    }

    // Source index name (possibly schema-qualified)
    pos = consume_qualified_ident(trimmed, pos, db_type)?;

    // Keyword ON
    let t_on = next_token(trimmed, pos, db_type)?;
    if !t_on.is_keyword("ON") {
        return None;
    }
    pos = t_on.end;

    // Optional ONLY (PostgreSQL)
    if let Some(peek) = next_token(trimmed, pos, db_type)
        && peek.is_keyword("ONLY")
    {
        pos = peek.end;
    }

    // Source table name (possibly schema-qualified)
    let table_end = consume_qualified_ident(trimmed, pos, db_type)?;
    let remainder = trimmed[table_end..].trim();
    if remainder.is_empty() {
        return None;
    }

    let unique_kw = if is_unique { "UNIQUE " } else { "" };
    let mods_kw = if pre_index_mods.is_empty() {
        String::new()
    } else {
        format!("{} ", pre_index_mods.join(" "))
    };
    let (idx_ident, tbl_ident) = if db_type == DbType::Sqlite {
        (
            dialect.qualified_name(target_schema, target_index_name),
            dialect.quote_identifier(target_table),
        )
    } else if db_type.is_oracle_family() {
        (
            dialect.qualified_name(target_schema, target_index_name),
            dialect.qualified_name(target_schema, target_table),
        )
    } else {
        (
            dialect.quote_identifier(target_index_name),
            dialect.qualified_name(target_schema, target_table),
        )
    };

    Some(format!(
        "CREATE {unique_kw}{mods_kw}INDEX {idx_ident} ON {tbl_ident} {remainder}"
    ))
}

/// Extract the top-level `WHERE <predicate>` clause from a `CREATE [UNIQUE] INDEX` statement,
/// ignoring any `WHERE` keywords inside string literals, quoted identifiers, comments, or
/// parenthesized expressions.
pub fn extract_index_where_predicate(definition_sql: &str, db_type: DbType) -> Option<String> {
    let trimmed = definition_sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut pos = 0usize;
    let mut paren_depth = 0usize;
    let mut saw_key_list = false;
    while let Some(tok) = next_token(trimmed, pos, db_type) {
        pos = tok.end;
        if !tok.quoted {
            if tok.text == "(" {
                paren_depth += 1;
                saw_key_list = true;
            } else if tok.text == ")" {
                paren_depth = paren_depth.saturating_sub(1);
            } else if paren_depth == 0 && saw_key_list && tok.is_keyword("WHERE") {
                let pred = trimmed[tok.end..].trim();
                return (!pred.is_empty()).then(|| pred.to_string());
            }
        }
    }
    None
}

/// Extract all SQLite generated column expressions from a `CREATE TABLE` DDL statement,
/// returning a map keyed by lowercase column name -> raw expression text inside `AS (...)`.
///
/// Handles both `GENERATED ALWAYS AS (<expr>) [VIRTUAL|STORED]` and shorthand `AS (<expr>)`,
/// skipping comments, single/double/backtick/bracket quotes, and nested parentheses.
pub fn extract_sqlite_generated_column_expressions(table_ddl: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let trimmed = table_ddl.trim();
    if trimmed.is_empty() {
        return out;
    }

    // Locate the first top-level `(` opening the column/constraint list of CREATE TABLE.
    let mut pos = 0usize;
    let mut body_start = None;
    while let Some(tok) = next_token(trimmed, pos, DbType::Sqlite) {
        pos = tok.end;
        if !tok.quoted && tok.text == "(" {
            body_start = Some(tok.end);
            break;
        }
    }
    let Some(start) = body_start else {
        return out;
    };

    // Find matching closing `)` and split top-level comma-separated elements.
    let mut items: Vec<&str> = Vec::new();
    let mut item_start = start;
    let mut depth = 0usize;
    pos = start;
    while let Some(tok) = next_token(trimmed, pos, DbType::Sqlite) {
        pos = tok.end;
        if !tok.quoted {
            if tok.text == "(" {
                depth += 1;
            } else if tok.text == ")" {
                if depth == 0 {
                    items.push(&trimmed[item_start..tok.start]);
                    break;
                }
                depth -= 1;
            } else if tok.text == "," && depth == 0 {
                items.push(&trimmed[item_start..tok.start]);
                item_start = tok.end;
            }
        }
    }

    for item in items {
        if let Some((col_name, expr)) = extract_sqlite_column_generated_expr(item) {
            out.insert(col_name.to_ascii_lowercase(), expr);
        }
    }
    out
}

/// Extract the generated column expression for a specific `column_name` (case-insensitive)
/// from a SQLite `CREATE TABLE` DDL statement.
pub fn extract_sqlite_generated_expression(table_ddl: &str, column_name: &str) -> Option<String> {
    extract_sqlite_generated_column_expressions(table_ddl).remove(&column_name.to_ascii_lowercase())
}

fn extract_sqlite_column_generated_expr(item: &str) -> Option<(String, String)> {
    let first = next_token(item, 0, DbType::Sqlite)?;
    if !first.quoted
        && (first.is_keyword("CONSTRAINT")
            || first.is_keyword("PRIMARY")
            || first.is_keyword("UNIQUE")
            || first.is_keyword("CHECK")
            || first.is_keyword("FOREIGN"))
    {
        return None;
    }
    let col_name = first.unquoted_ident();

    // Scan remaining top-level tokens inside this column definition for `AS (<expr>)`.
    let mut pos = first.end;
    let mut depth = 0usize;
    while let Some(tok) = next_token(item, pos, DbType::Sqlite) {
        pos = tok.end;
        if !tok.quoted {
            if tok.text == "(" {
                depth += 1;
                continue;
            }
            if tok.text == ")" {
                depth = depth.saturating_sub(1);
                continue;
            }
            if depth == 0 && tok.is_keyword("AS") {
                let open = next_token(item, tok.end, DbType::Sqlite)?;
                if !open.quoted && open.text == "(" {
                    let expr_start = open.end;
                    let mut expr_depth = 0usize;
                    let mut p = open.end;
                    while let Some(inner) = next_token(item, p, DbType::Sqlite) {
                        p = inner.end;
                        if !inner.quoted {
                            if inner.text == "(" {
                                expr_depth += 1;
                            } else if inner.text == ")" {
                                if expr_depth == 0 {
                                    let expr = item[expr_start..inner.start].trim();
                                    if !expr.is_empty() {
                                        return Some((col_name, expr.to_string()));
                                    }
                                    return None;
                                }
                                expr_depth -= 1;
                            }
                        }
                    }
                    return None;
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DialectRegistry;

    #[test]
    fn rewrites_sqlite_expression_and_partial_index_preserving_semantics() {
        let reg = DialectRegistry::new();
        let sqlite = reg.dialect_for(DbType::Sqlite, "");

        let expr_ddl = "CREATE UNIQUE INDEX by_code ON items(lower(code))";
        assert_eq!(
            rewrite_same_dialect_index_ddl(
                expr_ddl,
                sqlite.as_ref(),
                Some("main"),
                "items",
                "by_code"
            )
            .as_deref(),
            Some(r#"CREATE UNIQUE INDEX "main"."by_code" ON "items" (lower(code))"#)
        );

        let partial_ddl = "CREATE UNIQUE INDEX \"main\".\"by_code\" ON \"items\"(code) WHERE id > 0 AND code <> 'a''b'";
        assert_eq!(
            rewrite_same_dialect_index_ddl(
                partial_ddl,
                sqlite.as_ref(),
                Some("main"),
                "items_dst",
                "idx_dst"
            )
            .as_deref(),
            Some(
                r#"CREATE UNIQUE INDEX "main"."idx_dst" ON "items_dst" (code) WHERE id > 0 AND code <> 'a''b'"#
            )
        );
        assert_eq!(
            extract_index_where_predicate(partial_ddl, DbType::Sqlite).as_deref(),
            Some("id > 0 AND code <> 'a''b'")
        );

        // No schema qualified when target_schema is None
        assert_eq!(
            rewrite_same_dialect_index_ddl(
                "CREATE UNIQUE INDEX primary_email ON items(code)",
                sqlite.as_ref(),
                None,
                "items",
                "primary_email"
            )
            .as_deref(),
            Some(r#"CREATE UNIQUE INDEX "primary_email" ON "items" (code)"#)
        );
    }

    #[test]
    fn rewrites_pg_index_with_using_and_where() {
        let reg = DialectRegistry::new();
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        let ddl =
            "CREATE UNIQUE INDEX by_code ON public.items USING btree (lower(code)) WHERE (id > 0)";
        assert_eq!(
            rewrite_same_dialect_index_ddl(ddl, pg.as_ref(), Some("app"), "items2", "by_code2")
                .as_deref(),
            Some(
                r#"CREATE UNIQUE INDEX "by_code2" ON "app"."items2" USING btree (lower(code)) WHERE (id > 0)"#
            )
        );
        assert_eq!(
            extract_index_where_predicate(ddl, DbType::PostgreSql).as_deref(),
            Some("(id > 0)")
        );
        // WHERE inside a quoted string inside expression must not be treated as partial predicate
        let fake_where =
            r#"CREATE INDEX idx ON items ((CASE WHEN note = ' WHERE x=1 ' THEN 1 ELSE 0 END))"#;
        assert_eq!(
            extract_index_where_predicate(fake_where, DbType::PostgreSql),
            None
        );
    }

    #[test]
    fn extracts_sqlite_generated_expressions_with_quotes_comments_and_nested_parens() {
        let ddl = r#"
            CREATE TABLE "items" (
                id INTEGER PRIMARY KEY,
                code TEXT,
                -- comment mentioning AS (fake)
                calc INT GENERATED ALWAYS AS (id + 10) VIRTUAL,
                "full""label" TEXT AS (coalesce(code, 'a,b)c') || '(' || (id * 2) || ')') STORED,
                CHECK (id > 0)
            ) STRICT
        "#;
        let map = extract_sqlite_generated_column_expressions(ddl);
        assert_eq!(map.get("calc").map(String::as_str), Some("id + 10"));
        assert_eq!(
            map.get("full\"label").map(String::as_str),
            Some("coalesce(code, 'a,b)c') || '(' || (id * 2) || ')'")
        );
        assert_eq!(map.len(), 2);
        assert_eq!(
            extract_sqlite_generated_expression(ddl, "CALC").as_deref(),
            Some("id + 10")
        );
    }
}
