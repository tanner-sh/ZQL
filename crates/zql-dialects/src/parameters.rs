use crate::splitter::match_dollar_tag;
use zql_core::{CellValue, ZqlError, ZqlResult};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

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
    /// Extract distinct parameter names in order of first appearance.
    pub fn parse(sql: &str) -> Vec<String> {
        let spans = scan_param_spans(sql);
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
        let spans = scan_param_spans(sql);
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

fn scan_param_spans(sql: &str) -> Vec<(usize, usize, String)> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut spans = Vec::new();

    while i < len {
        let b = bytes[i];
        // Line comment `--`
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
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
        // Single-quoted string literal (skips both '' and MySQL/ClickHouse \' / \\)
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
        // Double/backtick quoted identifiers
        if matches!(b, b'"' | b'`') {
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
        // SQL Server bracket identifier `[...]`
        if b == b'[' {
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
        // PostgreSQL dollar-quoted strings `$tag$...$tag$`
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
        // Skip `::` PostgreSQL cast and `:=` PL/SQL assignment
        if b == b':' {
            if i + 1 < len && matches!(bytes[i + 1], b':' | b'=') {
                i += 2;
                continue;
            }
            // Don't match `foo:bar` inside an identifier/URL
            let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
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
        let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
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
        assert!(bound_q.sql.contains("user_id = ? AND total >= ? AND creator = ?"));
        assert!(bound_q.sql.contains("id::text"));

        let bound_pg = SqlParameters::bind(sql, &map, true).unwrap();
        assert!(bound_pg.sql.contains("user_id = $1 AND total >= $2 AND creator = $3"));
    }

    #[test]
    fn missing_param_errors_clearly() {
        let err = SqlParameters::bind("SELECT * FROM t WHERE id = :id", &HashMap::new(), false).unwrap_err();
        assert!(err.message.contains(":id"));
    }

    #[test]
    fn skips_dollar_quotes_mysql_backslash_escapes_and_brackets() {
        let pg_sql = "SELECT $$:inside_dollar$$, $tag$中文 :also_inside$tag$ FROM t WHERE id = :real_id";
        assert_eq!(SqlParameters::parse(pg_sql), vec!["real_id"]);

        let mysql_sql = r"SELECT 'it\'s :not_param', 'slash\\' FROM t WHERE name = :user_name";
        assert_eq!(SqlParameters::parse(mysql_sql), vec!["user_name"]);

        let mssql_sql = "SELECT [col:not_param] FROM dbo.t WHERE id = :id";
        assert_eq!(SqlParameters::parse(mssql_sql), vec!["id"]);

        // Unterminated dollar quote with UTF-8 must not panic
        assert!(SqlParameters::parse("SELECT $$中文 :ignored").is_empty());
    }
}
