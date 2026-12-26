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

/// Physical database object reference resolved at a byte offset in SQL source
/// (used for `Command/Ctrl + hover` link underline and `Command/Ctrl + click` Go-to-Definition).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlObjectRef {
    /// Optional explicit schema qualifier (e.g. `Some("Trade")` in `"Trade"."Order"`).
    pub schema_name: Option<String>,
    /// Unquoted object name (`"Order"` -> `"Order"`, `ififiqsjk_report_plan` -> `ififiqsjk_report_plan`).
    pub name: String,
    /// UTF-8 byte start of the object-name token in the SQL document (excludes schema prefix & alias).
    pub start: usize,
    /// UTF-8 byte end of the object-name token in the SQL document.
    pub end: usize,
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
    followed_by_paren: bool,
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
    let refs = extract_table_refs(&tokens, false);

    let mut marks = Vec::new();
    for r in refs {
        let part = &r.table_part;
        let folded = fold(&part.value);
        if cte_names.contains(&folded) {
            continue;
        }
        if is_temporary(&part.value) {
            continue;
        }
        if r.schema_name.is_none() && folded == "dual" {
            continue;
        }
        if let Some(ref s) = r.schema_name
            && fold(s) != active_schema
        {
            continue;
        }
        if r.followed_by_paren {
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

/// Resolve the physical database object reference (`FROM`, `JOIN`, `UPDATE`, `INSERT/MERGE INTO`,
/// comma-separated `FROM a, b`, `ALTER/DROP/TRUNCATE TABLE`, `CALL/EXEC`) whose object-name token
/// contains `offset` (UTF-8 byte index into `sql`).
///
/// Schema prefixes, aliases, columns, string literals, comments, CTEs, temporary tables, `DUAL`,
/// and table-valued functions return `None`.
pub fn find_sql_object_ref_at_offset(sql: &str, offset: usize) -> Option<SqlObjectRef> {
    if sql.is_empty() || offset >= sql.len() {
        return None;
    }
    let all_tokens = tokenize_sql(sql);
    if all_tokens.is_empty() {
        return None;
    }

    // Scope to the semicolon-delimited top-level statement containing `offset` so CTEs from an
    // earlier statement never shadow physical objects in later statements.
    let mut stmt_start_idx = 0usize;
    let mut stmt_end_idx = all_tokens.len();
    let mut paren_depth = 0usize;
    for (idx, tok) in all_tokens.iter().enumerate() {
        if tok.kind == TokenKind::Symbol {
            match tok.text.as_str() {
                "(" => paren_depth += 1,
                ")" => paren_depth = paren_depth.saturating_sub(1),
                ";" if paren_depth == 0 => {
                    if tok.end <= offset {
                        stmt_start_idx = idx + 1;
                    } else if tok.start > offset {
                        stmt_end_idx = idx;
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    if stmt_start_idx >= stmt_end_idx {
        return None;
    }
    let tokens = &all_tokens[stmt_start_idx..stmt_end_idx];
    let cte_names = extract_cte_names(tokens);
    let refs = extract_table_refs(tokens, true);

    for r in refs {
        let part = &r.table_part;
        if !(part.start <= offset && offset < part.end) {
            continue;
        }
        let folded = fold(&part.value);
        if r.schema_name.is_none() && cte_names.contains(&folded) {
            return None;
        }
        if is_temporary(&part.value) {
            return None;
        }
        if r.schema_name.is_none() && folded == "dual" {
            return None;
        }
        let allow_paren_after = matches!(
            r.source_keyword.as_str(),
            "INTO" | "CALL" | "EXEC" | "EXECUTE"
        );
        if !allow_paren_after && r.followed_by_paren {
            return None;
        }
        return Some(SqlObjectRef {
            schema_name: r.schema_name,
            name: part.value.clone(),
            start: part.start,
            end: part.end,
        });
    }
    None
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
        // Line comment -- or MySQL `# ` comment (preserving `#temp` identifiers)
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-')
            || (b == b'#' && (i + 1 >= len || bytes[i + 1].is_ascii_whitespace()))
        {
            i += if b == b'#' { 1 } else { 2 };
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */ (supports nested comments /* /* */ */)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            continue;
        }
        // PostgreSQL C-style escape string literal `E'...'` / `e'...'`
        if matches!(b, b'E' | b'e')
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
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
        // Oracle alternative quoting literal `q'<delim>...<delim>'` / `nq'...'`
        if let Some(q_end) = scan_oracle_q_literal(sql, i) {
            let text = sql[i..q_end].to_string();
            tokens.push(Token {
                kind: TokenKind::StringLiteral,
                value: text.clone(),
                text,
                start: i,
                end: q_end,
            });
            i = q_end;
            continue;
        }
        // PostgreSQL dollar-quoted string literal `$tag$...$tag$`
        if b == b'$'
            && let Some(tag_end) = match_dollar_tag(bytes, i)
        {
            let start = i;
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
                let ch_len = sql[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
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
        // Quoted identifiers: "...", `...`, [...] (supports doubled `""`, `` `` ``, `]]`)
        if b == b'"' || b == b'`' || b == b'[' {
            let close = if b == b'[' { b']' } else { b };
            let start = i;
            i += 1;
            let mut val = String::new();
            while i < len {
                if bytes[i] == close {
                    if i + 1 < len && bytes[i + 1] == close {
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

fn parse_qualified_table_at(
    tokens: &[Token],
    start_idx: usize,
    source_keyword: &str,
) -> Option<(TableRef, usize)> {
    let mut j = start_idx;
    while j < tokens.len()
        && tokens[j].kind == TokenKind::Word
        && matches!(
            tokens[j].text.to_ascii_uppercase().as_str(),
            "LATERAL" | "ONLY" | "IF" | "EXISTS"
        )
    {
        j += 1;
    }
    if j >= tokens.len() || !is_ident(&tokens[j]) {
        return None;
    }
    let first = &tokens[j];
    if first.kind == TokenKind::Word && is_non_table_keyword(&first.text) {
        return None;
    }
    let mut schema_name = None;
    while j + 2 < tokens.len() && tokens[j + 1].text == "." && is_ident(&tokens[j + 2]) {
        schema_name = Some(tokens[j].value.clone());
        j += 2;
    }
    // 分词已经略过空白与注释，限定名后的首个记号即可判断是否紧跟括号。
    let next = j + 1;
    Some((
        TableRef {
            source_keyword: source_keyword.to_string(),
            schema_name,
            table_part: tokens[j].clone(),
            followed_by_paren: tokens.get(next).is_some_and(|t| t.text == "("),
        },
        next,
    ))
}

fn is_from_clause_boundary(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "WHERE"
            | "GROUP"
            | "ORDER"
            | "HAVING"
            | "QUALIFY"
            | "LIMIT"
            | "OFFSET"
            | "FETCH"
            | "UNION"
            | "EXCEPT"
            | "INTERSECT"
            | "MINUS"
            | "RETURNING"
            | "CONNECT"
            | "START"
            | "WINDOW"
            | "FOR"
            | "INTO"
            | "SET"
            | "VALUES"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "CROSS"
            | "NATURAL"
            | "STRAIGHT_JOIN"
            | "ON"
            | "USING"
    )
}

fn extract_table_refs(tokens: &[Token], include_ddl_and_calls: bool) -> Vec<TableRef> {
    let mut refs = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let upper = if tokens[i].kind == TokenKind::Word {
            tokens[i].text.to_ascii_uppercase()
        } else {
            i += 1;
            continue;
        };

        let is_ddl_table = include_ddl_and_calls
            && upper == "TABLE"
            && i > 0
            && tokens[i - 1].kind == TokenKind::Word
            && matches!(
                tokens[i - 1].text.to_ascii_uppercase().as_str(),
                "ALTER" | "DROP" | "TRUNCATE" | "DESCRIBE"
            );
        let is_routine_or_desc = include_ddl_and_calls
            && (matches!(upper.as_str(), "CALL" | "EXEC" | "EXECUTE" | "DESCRIBE")
                || (upper == "DESC" && i == 0));

        if matches!(upper.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE")
            || is_ddl_table
            || is_routine_or_desc
        {
            let kw = upper;
            let mut next_idx = i + 1;
            if let Some((tref, after_ref)) = parse_qualified_table_at(tokens, i + 1, &kw) {
                // 直接检查关键字的前一个记号，避免逐个对象从语句开头回扫。
                let is_target = match kw.as_str() {
                    "INTO" | "UPDATE" => {
                        let prev = i
                            .checked_sub(1)
                            .map(|idx| tokens[idx].text.to_ascii_uppercase())
                            .unwrap_or_default();
                        if kw == "INTO" {
                            matches!(prev.as_str(), "INSERT" | "MERGE" | "REPLACE")
                        } else {
                            !matches!(prev.as_str(), "THEN" | "FOR")
                        }
                    }
                    _ => true,
                };
                if is_target {
                    refs.push(tref);
                }
                next_idx = after_ref;
            }

            // Also scan comma-separated table list in `FROM a t1, b AS t2` at the same paren depth
            if kw == "FROM" {
                let mut scan = next_idx;
                let mut depth = 0usize;
                while scan < tokens.len() {
                    let tok = &tokens[scan];
                    if tok.kind == TokenKind::Symbol {
                        if tok.text == "(" {
                            depth += 1;
                            scan += 1;
                            continue;
                        }
                        if tok.text == ")" {
                            if depth == 0 {
                                break;
                            }
                            depth -= 1;
                            scan += 1;
                            continue;
                        }
                        if tok.text == ";" && depth == 0 {
                            break;
                        }
                        if tok.text == ","
                            && depth == 0
                            && let Some((comma_ref, _)) =
                                parse_qualified_table_at(tokens, scan + 1, "FROM")
                        {
                            refs.push(comma_ref);
                        }
                    } else if depth == 0
                        && tok.kind == TokenKind::Word
                        && is_from_clause_boundary(&tok.text)
                    {
                        break;
                    }
                    scan += 1;
                }
            }
            i = next_idx;
            continue;
        }
        i += 1;
    }
    refs
}

fn is_non_table_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "SELECT"
            | "WHERE"
            | "SET"
            | "VALUES"
            | "ON"
            | "AS"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "OUTER"
            | "CROSS"
    )
}

fn is_temporary(name: &str) -> bool {
    name.starts_with('#') || name.starts_with('@') || name.starts_with(':')
}

fn fold(s: &str) -> String {
    s.trim().to_lowercase()
}

fn match_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if j == start + 1 && b.is_ascii_digit() {
            return None;
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        if j - start > 32 {
            return None;
        }
        j += 1;
    }
    None
}

fn scan_oracle_q_literal(sql: &str, start: usize) -> Option<usize> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        return None;
    }
    let delim_pos =
        if matches!(bytes[start], b'q' | b'Q') && start + 2 < len && bytes[start + 1] == b'\'' {
            start + 2
        } else if matches!(bytes[start], b'n' | b'N')
            && start + 3 < len
            && matches!(bytes[start + 1], b'q' | b'Q')
            && bytes[start + 2] == b'\''
        {
            start + 3
        } else {
            return None;
        };
    let open_ch = sql[delim_pos..].chars().next()?;
    if open_ch.is_ascii_whitespace() {
        return None;
    }
    let close_ch = match open_ch {
        '[' => ']',
        '(' => ')',
        '{' => '}',
        '<' => '>',
        other => other,
    };
    let mut i = delim_pos + open_ch.len_utf8();
    while i < len {
        let ch = sql[i..].chars().next()?;
        let next = i + ch.len_utf8();
        if ch == close_ch && next < len && bytes[next] == b'\'' {
            return Some(next + 1);
        }
        i = next;
    }
    Some(len)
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
    fn qualified_function_uses_only_the_next_token() {
        let sql = r#"SELECT * FROM db.public."函数" /* 参数 */ (1), "缺表" a WHERE (a.id > 0);
                     SELECT * FROM last_table"#;
        let marks = find_unknown_objects(sql, &known(&["orders"]));
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].name, "缺表");
        assert_eq!(marks[1].name, "last_table");
        assert!(find_sql_object_ref_at_offset(sql, sql.find("函数").unwrap()).is_none());
        let table = find_sql_object_ref_at_offset(sql, sql.find("缺表").unwrap()).unwrap();
        assert_eq!((table.start, table.end), (marks[0].start, marks[0].end));
        assert_eq!(&sql[table.start..table.end], r#""缺表""#);
        let call = "CALL public.proc /* 参数 */ (1)";
        let routine = find_sql_object_ref_at_offset(call, call.find("proc").unwrap()).unwrap();
        assert_eq!(routine.name, "proc");
    }

    #[test]
    fn target_checks_use_the_local_keyword_context() {
        let sql = "SELECT x INTO v FROM orders FOR UPDATE NOWAIT; UPDATE changed SET x=0;
                   INSERT INTO inserted SELECT 1; MERGE INTO merged USING orders ON true
                   WHEN MATCHED THEN UPDATE SET x=1";
        let marks = find_unknown_objects(sql, &known(&["orders"]));
        let names: Vec<_> = marks.iter().map(|mark| mark.name.as_str()).collect();
        assert_eq!(names, ["changed", "inserted", "merged"]);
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
        assert!(
            find_unknown_objects("SELECT id INTO v_id FROM orders FOR UPDATE NOWAIT", &k)
                .is_empty()
        );
    }

    #[test]
    fn object_ref_at_offset_resolves_tables_views_qualified_names_and_skips_non_objects() {
        for (sql, target) in [
            (
                "SELECT * FROM ififiqsjk_report_plan",
                "ififiqsjk_report_plan",
            ),
            ("select * from account_view", "account_view"),
            ("update users set active = 1", "users"),
            ("insert into audit_log(message) values ('ok')", "audit_log"),
            ("delete from old_sessions where expired = 1", "old_sessions"),
            (
                "select * from orders o, customers c where o.cid = c.id",
                "customers",
            ),
        ] {
            let off = sql.find(target).unwrap() + 1;
            let resolved = find_sql_object_ref_at_offset(sql, off).expect(sql);
            assert_eq!(resolved.name, target);
            assert_eq!(&sql[resolved.start..resolved.end], target);
        }

        let qualified =
            r#"select * from "Trade"."Order" o join [dbo].[User] u on u.id = o.user_id"#;
        let order =
            find_sql_object_ref_at_offset(qualified, qualified.find("Order").unwrap() + 1).unwrap();
        assert_eq!(order.schema_name.as_deref(), Some("Trade"));
        assert_eq!(order.name, "Order");
        let user =
            find_sql_object_ref_at_offset(qualified, qualified.find("User").unwrap() + 1).unwrap();
        assert_eq!(user.schema_name.as_deref(), Some("dbo"));
        assert_eq!(user.name, "User");
        // Schema prefix and alias must not resolve as object links
        assert!(
            find_sql_object_ref_at_offset(qualified, qualified.find("Trade").unwrap() + 1)
                .is_none()
        );
        assert!(
            find_sql_object_ref_at_offset(qualified, qualified.find("o.user_id").unwrap())
                .is_none()
        );

        // Statement-scoped CTEs, comments, strings, fields, aliases, and subqueries
        let complex = [
            "with recent as (select * from audit_log)",
            "select r.id, recent_text",
            "from recent r join (select * from users) u on u.id = r.user_id -- from ignored_table",
            "where r.note = 'from string_table';",
            "select * from recent",
        ]
        .join("\n");
        assert_eq!(
            find_sql_object_ref_at_offset(&complex, complex.find("audit_log").unwrap() + 2)
                .unwrap()
                .name,
            "audit_log"
        );
        assert_eq!(
            find_sql_object_ref_at_offset(&complex, complex.find("users").unwrap() + 2)
                .unwrap()
                .name,
            "users"
        );
        assert!(
            find_sql_object_ref_at_offset(&complex, complex.find("recent r").unwrap() + 1)
                .is_none()
        );
        assert!(find_sql_object_ref_at_offset(&complex, complex.find("r.id").unwrap()).is_none());
        assert!(
            find_sql_object_ref_at_offset(&complex, complex.find("recent_text").unwrap() + 2)
                .is_none()
        );
        assert!(
            find_sql_object_ref_at_offset(&complex, complex.find("ignored_table").unwrap() + 2)
                .is_none()
        );
        assert!(
            find_sql_object_ref_at_offset(&complex, complex.find("string_table").unwrap() + 2)
                .is_none()
        );
        // In the second statement `recent` is no longer shadowed by the first statement's CTE
        assert_eq!(
            find_sql_object_ref_at_offset(&complex, complex.rfind("recent").unwrap() + 2)
                .unwrap()
                .name,
            "recent"
        );
    }

    #[test]
    fn p3_2_handles_mssql_escaped_brackets_dollar_quotes_pg_escape_and_oracle_q_strings() {
        let k = known(&["orders", "odd]table"]);
        // T-SQL `]]` inside bracketed identifier unescapes to `odd]table`
        let mssql = "SELECT * FROM [odd]]table] JOIN orders ON 1 = 1";
        assert!(find_unknown_objects(mssql, &k).is_empty());
        let resolved = find_sql_object_ref_at_offset(mssql, mssql.find("odd").unwrap()).unwrap();
        assert_eq!(resolved.name, "odd]table");

        // PG dollar-quoted string and E'...' escape string must not trigger false unknown tables
        let pg = r"SELECT $$FROM fake_dollar_tbl$$, E'it\'s FROM fake_escape_tbl' FROM orders";
        assert!(find_unknown_objects(pg, &k).is_empty());

        // Oracle q'[...]' alternative quoting must not leak table names
        let ora = "SELECT q'[FROM fake_q_tbl']' FROM orders";
        assert!(find_unknown_objects(ora, &k).is_empty());

        // Nested block comment must not leak table names
        let nested = "SELECT /* outer /* inner */ FROM fake_comment_tbl */ 1 FROM orders";
        assert!(find_unknown_objects(nested, &k).is_empty());
    }
}
