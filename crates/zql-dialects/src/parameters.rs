use crate::lex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use zql_core::{CellValue, DbType, ZqlError, ZqlResult};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BoundSql {
    pub sql: String,
    pub values: Vec<CellValue>,
    pub parameter_order: Vec<String>,
}

/// Parses `:paramName` placeholders (skipping `::cast`, `:=`, strings, comments, quoted idents)
/// and binds parameter values into positional placeholders (`?` or `$1, $2, ...`).
pub struct SqlParameters;

impl SqlParameters {
    /// Extract distinct parameter names in order of first appearance (dialect-agnostic).
    pub fn parse(sql: &str) -> Vec<String> {
        Self::parse_inner(sql, None)
    }

    /// Dialect-aware parameter extraction: only enables backslash quote escaping for MySQL-family,
    /// ClickHouse, and PostgreSQL `E'...'` literals so standard SQL trailing-backslash strings
    /// like `SELECT '\', :id FROM t` never swallow subsequent `:param` placeholders (P2-5).
    pub fn parse_for_dialect(sql: &str, db_type: DbType) -> Vec<String> {
        Self::parse_inner(sql, Some(db_type))
    }

    fn parse_inner(sql: &str, db_type: Option<DbType>) -> Vec<String> {
        let spans = scan_param_spans(sql, db_type);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (_, _, name) in spans {
            if seen.insert(name.clone()) {
                out.push(name);
            }
        }
        out
    }

    /// Replace `:param` occurrences with `?` (or `$N` when `numbered == true`) and return bound values.
    pub fn bind(
        sql: &str,
        params: &HashMap<String, CellValue>,
        numbered: bool,
    ) -> ZqlResult<BoundSql> {
        let inferred_dialect = if numbered {
            Some(DbType::PostgreSql)
        } else {
            None
        };
        Self::bind_inner(sql, params, numbered, inferred_dialect)
    }

    /// Dialect-aware variant of [`Self::bind`].
    pub fn bind_for_dialect(
        sql: &str,
        params: &HashMap<String, CellValue>,
        numbered: bool,
        db_type: DbType,
    ) -> ZqlResult<BoundSql> {
        Self::bind_inner(sql, params, numbered, Some(db_type))
    }

    fn bind_inner(
        sql: &str,
        params: &HashMap<String, CellValue>,
        numbered: bool,
        db_type: Option<DbType>,
    ) -> ZqlResult<BoundSql> {
        let spans = scan_param_spans(sql, db_type);
        let mut out = String::with_capacity(sql.len());
        let mut values = Vec::with_capacity(spans.len());
        let mut order = Vec::with_capacity(spans.len());
        let mut cursor = 0usize;

        for (start, end, name) in spans {
            let val = params.get(&name).ok_or_else(|| {
                ZqlError::bad_request(crate::i18n::format_missing_sql_param(&name))
            })?;
            out.push_str(&sql[cursor..start]);
            values.push(val.clone());
            order.push(name);
            if numbered {
                out.push_str(&format!("${}", values.len()));
            } else {
                out.push('?');
            }
            cursor = end;
        }
        out.push_str(&sql[cursor..]);

        Ok(BoundSql {
            sql: out,
            values,
            parameter_order: order,
        })
    }
}

fn scan_param_spans(sql: &str, db_type: Option<DbType>) -> Vec<(usize, usize, String)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_some_and(|d| d.is_mysql_compatible());
    let backslash_escapes_single = match db_type {
        Some(d) => d.is_mysql_compatible() || d == DbType::ClickHouse,
        None => true,
    };
    let nested_comments = db_type.is_some_and(lex::supports_nested_block_comments);
    let allow_pg_escape = db_type.is_none() || db_type == Some(DbType::PostgreSql);
    let allow_oracle_q = db_type.is_none() || db_type.is_some_and(|d| d.is_oracle_family());
    let allow_dollar_quote =
        db_type.is_none() || matches!(db_type, Some(DbType::PostgreSql | DbType::H2));
    let allow_bracket_ident = db_type.is_none() || db_type == Some(DbType::SqlServer);

    let mut i = 0;
    let mut spans = Vec::new();

    while i < len {
        let b = bytes[i];
        // Line comment `--` (enforces MySQL trailing whitespace/control/EOF rule when dialect known)
        let is_dash_comment = match db_type {
            Some(d) => lex::is_dash_line_comment(bytes, i, d),
            None => b == b'-' && i + 1 < len && bytes[i + 1] == b'-',
        };
        if is_dash_comment {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // MySQL `#` line comment
        if is_mysql_family && b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */` (nested for PG / SQL Server)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (end, _) = lex::scan_block_comment(sql, i, nested_comments);
            i = end;
            continue;
        }
        // PostgreSQL C-style escape string `E'...'` / `e'...'`
        if allow_pg_escape && let Some((end, _)) = lex::scan_pg_escape_string(sql, i) {
            i = end;
            continue;
        }
        // Oracle alternative quoting `q'[...]'`
        if allow_oracle_q && let Some((end, _)) = lex::scan_oracle_q_string(sql, i) {
            i = end;
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            let (end, _) = lex::scan_single_quoted_string(sql, i, backslash_escapes_single);
            i = end;
            continue;
        }
        // Double-quoted string/identifier (supports `\"` escape in MySQL family)
        if b == b'"' {
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'"', is_mysql_family);
            i = end;
            continue;
        }
        // Backtick identifier
        if b == b'`' {
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'`', false);
            i = end;
            continue;
        }
        // SQL Server bracket identifier `[...]`
        if allow_bracket_ident && b == b'[' {
            let (end, _) = lex::scan_bracket_ident(sql, i);
            i = end;
            continue;
        }
        // PostgreSQL / H2 dollar-quoted strings `$tag$...$tag$`
        if allow_dollar_quote
            && b == b'$'
            && let Some((end, _)) = lex::scan_dollar_quoted_string(sql, i)
        {
            i = end;
            continue;
        }
        // Skip `::` PostgreSQL cast and `:=` PL/SQL assignment
        if b == b':' {
            if i + 1 < len && matches!(bytes[i + 1], b':' | b'=') {
                i += 2;
                continue;
            }
            // Don't match `foo:bar` inside an identifier/URL
            let prev_is_ident =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_is_ident
                && i + 1 < len
                && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
            {
                let start = i;
                i += 1;
                let name_start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                spans.push((start, i, sql[name_start..i].to_string()));
                continue;
            }
        }
        i += lex::utf8_char_len(sql, i);
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_params_skipping_casts_strings_comments_and_assignments() {
        let sql = "SELECT id::text, ':not_a_param' /* :comment_param */ -- :line_param\n\
                   FROM orders WHERE user_id = :user_id AND total >= :min_total AND creator = :user_id";
        assert_eq!(SqlParameters::parse(sql), vec!["user_id", "min_total"]);

        let mut map = HashMap::new();
        map.insert("user_id".into(), CellValue::Int(42));
        map.insert("min_total".into(), CellValue::Float(99.5));

        let bound_q = SqlParameters::bind(sql, &map, false).unwrap();
        assert_eq!(bound_q.values.len(), 3);
        assert!(
            bound_q
                .sql
                .contains("user_id = ? AND total >= ? AND creator = ?")
        );
        assert!(bound_q.sql.contains("id::text"));

        let bound_pg = SqlParameters::bind(sql, &map, true).unwrap();
        assert!(
            bound_pg
                .sql
                .contains("user_id = $1 AND total >= $2 AND creator = $3")
        );
    }

    #[test]
    fn missing_param_errors_clearly() {
        let err = SqlParameters::bind("SELECT * FROM t WHERE id = :id", &HashMap::new(), false)
            .unwrap_err();
        assert!(err.message.contains(":id"));
    }

    #[test]
    fn skips_dollar_quotes_mysql_backslash_escapes_and_brackets() {
        let pg_sql =
            "SELECT $$:inside_dollar$$, $tag$中文 :also_inside$tag$ FROM t WHERE id = :real_id";
        assert_eq!(SqlParameters::parse(pg_sql), vec!["real_id"]);

        let mysql_sql = r"SELECT 'it\'s :not_param', 'slash\\' FROM t WHERE name = :user_name";
        assert_eq!(SqlParameters::parse(mysql_sql), vec!["user_name"]);

        let mssql_sql = "SELECT [col:not_param] FROM dbo.t WHERE id = :id";
        assert_eq!(SqlParameters::parse(mssql_sql), vec!["id"]);

        // Unterminated dollar quote with UTF-8 must not panic
        assert!(SqlParameters::parse("SELECT $$中文 :ignored").is_empty());
    }

    #[test]
    fn p2_5_dialect_aware_backslash_handling_and_quoting() {
        // Standard SQL dialects: trailing backslash inside '...' does NOT escape closing quote
        let std_sql = r"SELECT '\', :id FROM t WHERE x = '\''";
        for db in [
            DbType::PostgreSql,
            DbType::Sqlite,
            DbType::Oracle,
            DbType::SqlServer,
        ] {
            assert_eq!(
                SqlParameters::parse_for_dialect(std_sql, db),
                vec!["id"],
                "{db:?} should extract :id after trailing-backslash string"
            );
        }

        let mut map = HashMap::new();
        map.insert("id".into(), CellValue::Int(7));
        let bound_pg =
            SqlParameters::bind_for_dialect(std_sql, &map, true, DbType::PostgreSql).unwrap();
        assert_eq!(bound_pg.sql, r"SELECT '\', $1 FROM t WHERE x = '\''");
        assert_eq!(bound_pg.values, vec![CellValue::Int(7)]);

        // PG E'...' DOES use backslash escaping
        assert_eq!(
            SqlParameters::parse_for_dialect(
                r"SELECT E'it\'s :not_param', :real_id FROM t",
                DbType::PostgreSql
            ),
            vec!["real_id"]
        );

        // MySQL still escapes \' and ignores # line comments; `--1` is arithmetic, not a comment
        assert_eq!(
            SqlParameters::parse_for_dialect(
                "SELECT 'it\\'s :not_param', 1--1 # :hash_comment\nFROM t WHERE id = :real_id",
                DbType::MySql
            ),
            vec!["real_id"]
        );
        assert_eq!(
            SqlParameters::parse_for_dialect("SELECT 1--1, :real_id FROM t", DbType::MySql),
            vec!["real_id"]
        );

        // Oracle q'[...]' and PG nested block comments skip embedded :not_param
        assert_eq!(
            SqlParameters::parse_for_dialect(
                "SELECT q'[:not_param']' FROM DUAL WHERE id = :real_id",
                DbType::Oracle
            ),
            vec!["real_id"]
        );
        assert_eq!(
            SqlParameters::parse_for_dialect(
                "SELECT /* outer /* inner */ :not_param */ :real_id",
                DbType::PostgreSql
            ),
            vec!["real_id"]
        );
    }
}
