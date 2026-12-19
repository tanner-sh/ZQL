use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KnownSchemaObjects {
    /// If `true`, catalog is paginated/incomplete — diagnostics are disabled to prevent false positives.
    pub has_more: bool,
    /// If non-empty, catalog was filtered by keyword — diagnostics are disabled.
    pub loaded_keyword: String,
    pub schema_name: String,
    pub names: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnknownObjectMark {
    /// Byte offset start in SQL string.
    pub start: usize,
    /// Byte offset end in SQL string.
    pub end: usize,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Word,
    QuotedIdent,
    Symbol,
    StringLiteral,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    text: String,
    value: String,
    start: usize,
    end: usize,
}

#[derive(Clone, Debug)]
struct TableRef {
    source_keyword: String,
    schema_name: Option<String>,
    table_part: Token,
    start: usize,
}

/// Find unknown table references in SQL with strict "never false-positive" guards:
/// skips incomplete/filtered catalogs, CTEs, `DUAL`, temp tables (`#`, `@`, `:`),
/// table-valued functions (`name(`), cross-schema refs, PL/SQL `SELECT INTO`, and `MERGE THEN UPDATE`.
pub fn find_unknown_objects(sql: &str, known: &KnownSchemaObjects) -> Vec<UnknownObjectMark> {
    if known.has_more
        || !known.loaded_keyword.trim().is_empty()
        || known.names.is_empty()
        || sql.trim().is_empty()
    {
        return Vec::new();
    }

    let known_names: HashSet<String> = known.names.iter().map(|n| fold(n)).collect();
    let active_schema = fold(&known.schema_name);
    let tokens = tokenize_sql(sql);
    let cte_names = extract_cte_names(&tokens);
    let refs = extract_table_refs(&tokens);

    let mut marks = Vec::new();
    for r in refs {
        let part = &r.table_part;
        let folded = fold(&part.value);
        if cte_names.contains(&folded) {
            continue;
        }
        if r.source_keyword == "INTO" && !is_insert_target(&tokens, r.start) {
            continue;
        }
        if r.source_keyword == "UPDATE" && !is_update_target(&tokens, r.start) {
            continue;
        }
        if is_temporary(&part.value) {
            continue;
        }
        if r.schema_name.is_none() && folded == "dual" {
            continue;
        }
        if let Some(ref s) = r.schema_name {
            if fold(s) != active_schema {
                continue;
            }
        }
        if is_function_call(&tokens, part.end) {
            continue;
        }
        if known_names.contains(&folded) {
            continue;
        }
        marks.push(UnknownObjectMark {
            start: part.start,
            end: part.end,
            name: part.value.clone(),
        });
    }
    marks
}

fn tokenize_sql(sql: &str) -> Vec<Token> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment --
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let text = sql[start..i].to_string();
            tokens.push(Token {
                kind: TokenKind::StringLiteral,
                value: text.clone(),
                text,
                start,
                end: i,
            });
            continue;
        }
        // Quoted identifiers: "...", `...`, [...]
        if b == b'"' || b == b'`' || b == b'[' {
            let close = if b == b'[' { b']' } else { b };
            let start = i;
            i += 1;
            let mut val = String::new();
            while i < len {
                if bytes[i] == close {
                    if close != b']' && i + 1 < len && bytes[i + 1] == close {
                        val.push(close as char);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                let ch = sql[i..].chars().next().unwrap();
                val.push(ch);
                i += ch.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::QuotedIdent,
                text: sql[start..i].to_string(),
                value: val,
                start,
                end: i,
            });
            continue;
        }
        // Word / identifier (including #, @, :, $, _, unicode letters)
        let ch = sql[i..].chars().next().unwrap();
        if ch.is_alphanumeric() || matches!(ch, '_' | '#' | '@' | ':' | '$') {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                if c.is_alphanumeric() || matches!(c, '_' | '$' | '#') {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let text = sql[start..i].to_string();
            tokens.push(Token {
                kind: TokenKind::Word,
                value: text.clone(),
                text,
                start,
                end: i,
            });
            continue;
        }
        // Single-char symbol
        let start = i;
        i += ch.len_utf8();
        let text = sql[start..i].to_string();
        tokens.push(Token {
            kind: TokenKind::Symbol,
            value: text.clone(),
            text,
            start,
            end: i,
        });
    }
    tokens
}

fn is_ident(tok: &Token) -> bool {
    matches!(tok.kind, TokenKind::Word | TokenKind::QuotedIdent)
}

fn extract_cte_names(tokens: &[Token]) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::Word && tokens[i].text.eq_ignore_ascii_case("WITH") {
            i += 1;
            if i < tokens.len() && tokens[i].text.eq_ignore_ascii_case("RECURSIVE") {
                i += 1;
            }
            loop {
                if i >= tokens.len() || !is_ident(&tokens[i]) {
                    break;
                }
                let candidate = fold(&tokens[i].value);
                i += 1;
                // Optional column list: cte(a, b)
                if i < tokens.len() && tokens[i].text == "(" {
                    let mut depth = 0usize;
                    while i < tokens.len() {
                        if tokens[i].text == "(" {
                            depth += 1;
                        } else if tokens[i].text == ")" {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        i += 1;
                    }
                }
                if i < tokens.len() && tokens[i].text.eq_ignore_ascii_case("AS") {
                    names.insert(candidate);
                    i += 1;
                    // Skip optional MATERIALIZED / NOT MATERIALIZED
                    if i < tokens.len() && tokens[i].text.eq_ignore_ascii_case("NOT") {
                        i += 1;
                    }
                    if i < tokens.len() && tokens[i].text.eq_ignore_ascii_case("MATERIALIZED") {
                        i += 1;
                    }
                    // Skip balanced (...) body
                    if i < tokens.len() && tokens[i].text == "(" {
                        let mut depth = 0usize;
                        while i < tokens.len() {
                            if tokens[i].text == "(" {
                                depth += 1;
                            } else if tokens[i].text == ")" {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    i += 1;
                                    break;
                                }
                            }
                            i += 1;
                        }
                    }
                    if i < tokens.len() && tokens[i].text == "," {
                        i += 1;
                        continue;
                    }
                }
                break;
            }
            continue;
        }
        i += 1;
    }
    names
}

fn extract_table_refs(tokens: &[Token]) -> Vec<TableRef> {
    let mut refs = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let upper = if tokens[i].kind == TokenKind::Word {
            tokens[i].text.to_ascii_uppercase()
        } else {
            String::new()
        };
        if matches!(upper.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE") {
            let kw = upper;
            let mut j = i + 1;
            // Skip LATERAL / ONLY
            if j < tokens.len()
                && tokens[j].kind == TokenKind::Word
                && matches!(tokens[j].text.to_ascii_uppercase().as_str(), "LATERAL" | "ONLY")
            {
                j += 1;
            }
            if j < tokens.len() && is_ident(&tokens[j]) {
                let first = &tokens[j];
                if j + 2 < tokens.len() && tokens[j + 1].text == "." && is_ident(&tokens[j + 2]) {
                    // schema.table (or catalog.schema.table)
                    let mut k = j + 2;
                    let mut schema = first.value.clone();
                    while k + 2 < tokens.len()
                        && tokens[k + 1].text == "."
                        && is_ident(&tokens[k + 2])
                    {
                        schema = tokens[k].value.clone();
                        k += 2;
                    }
                    refs.push(TableRef {
                        source_keyword: kw,
                        schema_name: Some(schema),
                        table_part: tokens[k].clone(),
                        start: first.start,
                    });
                    i = k + 1;
                    continue;
                } else {
                    // Guard against SQL keywords directly after FROM/JOIN
                    if !is_non_table_keyword(&first.text) {
                        refs.push(TableRef {
                            source_keyword: kw,
                            schema_name: None,
                            table_part: first.clone(),
                            start: first.start,
                        });
                    }
                    i = j + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    refs
}

fn is_non_table_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "SELECT" | "WHERE" | "SET" | "VALUES" | "ON" | "AS" | "INNER" | "LEFT" | "RIGHT" | "FULL" | "OUTER" | "CROSS"
    )
}

fn token_before_keyword(tokens: &[Token], ref_start: usize, keyword: &str) -> String {
    let mut kw_idx: Option<usize> = None;
    for (idx, t) in tokens.iter().enumerate() {
        if t.end > ref_start {
            break;
        }
        if t.kind == TokenKind::Word && t.text.eq_ignore_ascii_case(keyword) {
            kw_idx = Some(idx);
        }
    }
    match kw_idx {
        Some(idx) if idx > 0 => tokens[idx - 1].text.to_ascii_uppercase(),
        _ => String::new(),
    }
}

fn is_insert_target(tokens: &[Token], ref_start: usize) -> bool {
    let prev = token_before_keyword(tokens, ref_start, "INTO");
    prev == "INSERT" || prev == "MERGE"
}

fn is_update_target(tokens: &[Token], ref_start: usize) -> bool {
    let prev = token_before_keyword(tokens, ref_start, "UPDATE");
    prev != "THEN" && prev != "FOR"
}

fn is_function_call(tokens: &[Token], part_end: usize) -> bool {
    tokens
        .iter()
        .any(|t| t.start >= part_end && (t.start == part_end || tokens.iter().find(|x| x.start >= part_end).is_some_and(|first| first.text == "(" && first.start == t.start)) && t.text == "(")
}

fn is_temporary(name: &str) -> bool {
    name.starts_with('#') || name.starts_with('@') || name.starts_with(':')
}

fn fold(s: &str) -> String {
    s.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(names: &[&str]) -> KnownSchemaObjects {
        KnownSchemaObjects {
            has_more: false,
            loaded_keyword: String::new(),
            schema_name: "public".into(),
            names: names.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn flags_unknown_table_but_skips_ctes_dual_temp_tvf_and_other_schema() {
        let k = known(&["orders", "users"]);
        let sql = "WITH recent AS (SELECT * FROM orders) \
                   SELECT * FROM recent \
                   JOIN ghost_table g ON g.id = recent.id \
                   JOIN other_schema.remote_tbl r ON r.id = g.id \
                   JOIN unnest(ARRAY[1,2]) u ON true \
                   JOIN #temp_ids t ON t.id = g.id";
        let marks = find_unknown_objects(sql, &k);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].name, "ghost_table");
        assert_eq!(&sql[marks[0].start..marks[0].end], "ghost_table");
    }

    #[test]
    fn disabled_when_catalog_incomplete_or_filtered() {
        let mut k = known(&["orders"]);
        k.has_more = true;
        assert!(find_unknown_objects("SELECT * FROM missing", &k).is_empty());

        k.has_more = false;
        k.loaded_keyword = "ord".into();
        assert!(find_unknown_objects("SELECT * FROM missing", &k).is_empty());
    }

    #[test]
    fn skips_dual_plsql_select_into_and_for_update() {
        let k = known(&["orders"]);
        assert!(find_unknown_objects("SELECT 1 FROM DUAL", &k).is_empty());
        assert!(find_unknown_objects("SELECT id INTO v_id FROM orders FOR UPDATE NOWAIT", &k).is_empty());
    }
}
