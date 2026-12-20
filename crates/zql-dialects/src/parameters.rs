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
                ZqlError::bad_request(format!("缺少 SQL 参数值：:{name}"))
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
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Single/double/backtick quotes
        if matches!(b, b'\'' | b'"' | b'`') {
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
        i += 1;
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
}
