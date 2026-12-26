use crate::lex;
use std::collections::{HashMap, HashSet};
use zql_core::MinedTableRelation;
use zql_core::join_inference::canonical_relation_key;

#[derive(Clone, Debug)]
struct Tok {
    word: bool,
    text: String,
    value: String,
}

/// Mines table/column join pairs from successful historical SQL statements
/// (`JOIN ... ON a.x = b.y` AND Oracle comma-join `FROM a, b WHERE a.x = b.y`),
/// resolving table aliases back to physical table names while skipping CTEs,
/// subqueries, and ambiguous duplicate aliases.
pub struct SqlJoinMiner;

impl SqlJoinMiner {
    pub fn mine(statements: &[String]) -> Vec<MinedTableRelation> {
        let mut counts: HashMap<String, (String, String, String, String, usize)> = HashMap::new();

        for sql in statements {
            let pairs = extract_pairs_from_statement(sql);
            // Count at most once per statement per relation pair
            let mut stmt_seen = HashSet::new();
            for (lt, lc, rt, rc) in pairs {
                if lt.eq_ignore_ascii_case(&rt) && lc.eq_ignore_ascii_case(&rc) {
                    continue;
                }
                let key = canonical_relation_key(&lt, &lc, &rt, &rc);
                if !stmt_seen.insert(key.clone()) {
                    continue;
                }
                counts
                    .entry(key)
                    .and_modify(|entry| entry.4 += 1)
                    .or_insert_with(|| {
                        let a = format!("{}.{}", lt.to_lowercase(), lc.to_lowercase());
                        let b = format!("{}.{}", rt.to_lowercase(), rc.to_lowercase());
                        if a <= b {
                            (lt, lc, rt, rc, 1)
                        } else {
                            (rt, rc, lt, lc, 1)
                        }
                    });
            }
        }

        let mut results: Vec<MinedTableRelation> = counts
            .into_values()
            .map(|(lt, lc, rt, rc, hits)| MinedTableRelation {
                left_table: lt,
                left_column: lc,
                right_table: rt,
                right_column: rc,
                hits,
            })
            .collect();
        results.sort_by(|a, b| {
            b.hits
                .cmp(&a.hits)
                .then_with(|| a.left_table.cmp(&b.left_table))
                .then_with(|| a.right_table.cmp(&b.right_table))
        });
        results
    }
}

#[derive(Clone, Copy, Debug)]
struct ClauseState {
    in_cond: bool,
    in_set: bool,
}

fn is_arith_or_concat_op(text: &str) -> bool {
    matches!(text, "+" | "-" | "*" | "/" | "||" | "%")
}

fn is_oracle_outer_join_at(tokens: &[Tok], pos: usize) -> bool {
    pos + 2 < tokens.len()
        && tokens[pos].text == "("
        && tokens[pos + 1].text == "+"
        && tokens[pos + 2].text == ")"
}

fn skip_oracle_outer_join(tokens: &[Tok], pos: usize) -> usize {
    if is_oracle_outer_join_at(tokens, pos) {
        pos + 3
    } else {
        pos
    }
}

/// 解析两段 (`qual.col`) 或三段 (`schema.table.col`) 列引用，同时排除紧邻函数调用 `(`（非 `(+)`）
/// 及紧邻算术/拼接运算符的表达式片段。
fn parse_col_ref(
    tokens: &[Tok],
    start: usize,
    alias_map: &HashMap<String, Option<String>>,
    check_prev_op: bool,
) -> Option<(String, String, usize)> {
    if start >= tokens.len() || !is_ident(&tokens[start]) {
        return None;
    }
    if start > 0 {
        let prev = &tokens[start - 1].text;
        if prev == "." {
            return None;
        }
        if check_prev_op && is_arith_or_concat_op(prev) {
            return None;
        }
    }

    // 优先尝试三段限定：`schema.table.col`
    if start + 4 < tokens.len()
        && tokens[start + 1].text == "."
        && is_ident(&tokens[start + 2])
        && tokens[start + 3].text == "."
        && is_ident(&tokens[start + 4])
    {
        let after = start + 5;
        if tokens.get(after).is_some_and(|t| t.text == ".") {
            return None;
        }
        if tokens.get(after).is_some_and(|t| t.text == "(")
            && !is_oracle_outer_join_at(tokens, after)
        {
            return None;
        }
        let schema_table = format!(
            "{}.{}",
            tokens[start].value.to_lowercase(),
            tokens[start + 2].value.to_lowercase()
        );
        let bare_table = tokens[start + 2].value.to_lowercase();
        let col = tokens[start + 4].value.clone();
        let resolved = alias_map
            .get(&schema_table)
            .or_else(|| alias_map.get(&bare_table))
            .and_then(|opt| opt.clone());
        if let Some(table) = resolved {
            return Some((table, col, after));
        }
        return None;
    }

    // 两段限定：`qual.col`
    if start + 2 < tokens.len() && tokens[start + 1].text == "." && is_ident(&tokens[start + 2]) {
        let after = start + 3;
        if tokens.get(after).is_some_and(|t| t.text == ".") {
            return None;
        }
        if tokens.get(after).is_some_and(|t| t.text == "(")
            && !is_oracle_outer_join_at(tokens, after)
        {
            return None;
        }
        let qual = tokens[start].value.to_lowercase();
        let col = tokens[start + 2].value.clone();
        if let Some(Some(table)) = alias_map.get(&qual) {
            return Some((table.clone(), col, after));
        }
    }

    None
}

fn extract_pairs_from_statement(sql: &str) -> Vec<(String, String, String, String)> {
    let tokens = tokenize(sql);
    if tokens.is_empty() {
        return Vec::new();
    }

    let ctes = collect_ctes(&tokens);
    let alias_map = collect_table_aliases(&tokens, &ctes);
    if alias_map.len() < 2 {
        return Vec::new();
    }

    // 按括号深度维护 ON/WHERE 与 UPDATE ... SET 赋值区状态栈
    let mut pairs = Vec::new();
    let mut stack = vec![ClauseState {
        in_cond: false,
        in_set: false,
    }];
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if t.text == ";" {
            stack.clear();
            stack.push(ClauseState {
                in_cond: false,
                in_set: false,
            });
            i += 1;
            continue;
        }
        if t.text == "(" {
            let cur = *stack.last().unwrap();
            stack.push(ClauseState {
                in_cond: cur.in_cond && !cur.in_set,
                in_set: false,
            });
            i += 1;
            continue;
        }
        if t.text == ")" {
            if stack.len() > 1 {
                stack.pop();
            }
            i += 1;
            continue;
        }
        if t.word {
            let up = t.text.to_ascii_uppercase();
            let cur = stack.last_mut().unwrap();
            match up.as_str() {
                "SET" => {
                    cur.in_set = true;
                    cur.in_cond = false;
                    i += 1;
                    continue;
                }
                "ON" => {
                    if !cur.in_set {
                        cur.in_cond = true;
                    }
                    i += 1;
                    continue;
                }
                "WHERE" => {
                    cur.in_set = false;
                    cur.in_cond = true;
                    i += 1;
                    continue;
                }
                "SELECT" | "FROM" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "UNION"
                | "RETURNING" | "VALUES" | "INTO" => {
                    cur.in_cond = false;
                    cur.in_set = false;
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }

        let cur = *stack.last().unwrap();
        if cur.in_cond
            && !cur.in_set
            && let Some((t1, c1, lhs_after_col)) = parse_col_ref(&tokens, i, &alias_map, true)
        {
            let lhs_end = skip_oracle_outer_join(&tokens, lhs_after_col);
            if lhs_end < tokens.len()
                && tokens[lhs_end].text == "="
                && let Some((t2, c2, rhs_after_col)) =
                    parse_col_ref(&tokens, lhs_end + 1, &alias_map, false)
            {
                let rhs_end = skip_oracle_outer_join(&tokens, rhs_after_col);
                let rhs_followed_by_expr = tokens.get(rhs_end).is_some_and(|next| {
                    is_arith_or_concat_op(&next.text) || next.text == "(" || next.text == "."
                });
                if !rhs_followed_by_expr
                    && (!t1.eq_ignore_ascii_case(&t2) || !c1.eq_ignore_ascii_case(&c2))
                {
                    pairs.push((t1, c1, t2, c2));
                }
                i = rhs_end;
                continue;
            }
        }
        i += 1;
    }
    pairs
}

/// Maps lowercase alias/table qualifier -> `Some(real_table_name)` or `None` if ambiguous/subquery/CTE.
fn collect_table_aliases(
    tokens: &[Tok],
    ctes: &HashSet<String>,
) -> HashMap<String, Option<String>> {
    let mut map: HashMap<String, Option<String>> = HashMap::new();
    let mut insert_alias = |alias: String, table: Option<String>| {
        let k = alias.to_lowercase();
        match map.get(&k) {
            None => {
                map.insert(k, table);
            }
            Some(prev) if prev == &table => {}
            Some(_) => {
                // Ambiguous alias pointing to two different tables -> poison
                map.insert(k, None);
            }
        }
    };

    let mut i = 0;
    while i < tokens.len() {
        let is_table_intro = tokens[i].word
            && matches!(
                tokens[i].text.to_ascii_uppercase().as_str(),
                "FROM" | "JOIN" | "UPDATE"
            );
        if !is_table_intro {
            i += 1;
            continue;
        }
        let allows_comma_list = matches!(
            tokens[i].text.to_ascii_uppercase().as_str(),
            "FROM" | "UPDATE"
        );
        i += 1;

        loop {
            if i >= tokens.len() {
                break;
            }
            // Subquery `(SELECT ...) alias` -> poison its alias
            if tokens[i].text == "(" {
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
                if i < tokens.len() && tokens[i].word && tokens[i].text.eq_ignore_ascii_case("AS") {
                    i += 1;
                }
                if i < tokens.len() && is_alias_candidate(&tokens[i]) {
                    insert_alias(tokens[i].value.clone(), None);
                    i += 1;
                }
            } else if is_ident(&tokens[i]) && !is_clause_keyword(&tokens[i].text) {
                // Optional schema.table (or catalog.schema.table)
                let mut parts = vec![tokens[i].value.clone()];
                i += 1;
                while i + 1 < tokens.len() && tokens[i].text == "." && is_ident(&tokens[i + 1]) {
                    parts.push(tokens[i + 1].value.clone());
                    i += 2;
                }
                let table_name = parts.last().cloned().unwrap();
                let real = if ctes.contains(&table_name.to_lowercase()) {
                    None
                } else {
                    Some(table_name.clone())
                };
                // Register bare table name as its own qualifier
                insert_alias(table_name.clone(), real.clone());
                // Register `schema.table` qualifier for three-part column references (`schema.table.col`)
                if parts.len() >= 2 {
                    let schema_table =
                        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
                    insert_alias(schema_table, real.clone());
                }

                // Optional [AS] alias
                if i < tokens.len() && tokens[i].word && tokens[i].text.eq_ignore_ascii_case("AS") {
                    i += 1;
                }
                if i < tokens.len() && is_alias_candidate(&tokens[i]) {
                    insert_alias(tokens[i].value.clone(), real);
                    i += 1;
                }
            } else {
                break;
            }

            // Oracle comma-join: `FROM a t1, b t2` or MySQL multi-table `UPDATE a t1, b t2`
            if allows_comma_list && i < tokens.len() && tokens[i].text == "," {
                i += 1;
                continue;
            }
            break;
        }
    }
    map
}

fn collect_ctes(tokens: &[Tok]) -> HashSet<String> {
    let mut ctes = HashSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].word && tokens[i].text.eq_ignore_ascii_case("WITH") {
            i += 1;
            if i < tokens.len()
                && tokens[i].word
                && tokens[i].text.eq_ignore_ascii_case("RECURSIVE")
            {
                i += 1;
            }
            loop {
                if i >= tokens.len() || !is_ident(&tokens[i]) {
                    break;
                }
                let name = tokens[i].value.to_lowercase();
                i += 1;
                if i < tokens.len() && tokens[i].text == "(" {
                    skip_parens(tokens, &mut i);
                }
                if i < tokens.len() && tokens[i].word && tokens[i].text.eq_ignore_ascii_case("AS") {
                    ctes.insert(name);
                    i += 1;
                    if i < tokens.len() && tokens[i].text == "(" {
                        skip_parens(tokens, &mut i);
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
    ctes
}

fn skip_parens(tokens: &[Tok], i: &mut usize) {
    let mut depth = 0usize;
    while *i < tokens.len() {
        if tokens[*i].text == "(" {
            depth += 1;
        } else if tokens[*i].text == ")" {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                *i += 1;
                break;
            }
        }
        *i += 1;
    }
}

fn is_ident(tok: &Tok) -> bool {
    tok.word || tok.text.starts_with('"') || tok.text.starts_with('`') || tok.text.starts_with('[')
}

fn is_alias_candidate(tok: &Tok) -> bool {
    is_ident(tok) && !is_clause_keyword(&tok.text)
}

fn is_clause_keyword(w: &str) -> bool {
    matches!(
        w.to_ascii_uppercase().as_str(),
        "ON" | "WHERE"
            | "JOIN"
            | "LEFT"
            | "RIGHT"
            | "INNER"
            | "OUTER"
            | "FULL"
            | "CROSS"
            | "GROUP"
            | "ORDER"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "UNION"
            | "SET"
            | "USING"
            | "SELECT"
            | "FROM"
            | "AND"
            | "OR"
            | "AS"
            | "FETCH"
            | "FOR"
            | "UPDATE"
            | "INTO"
            | "VALUES"
            | "RETURNING"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
    )
}

fn tokenize(sql: &str) -> Vec<Tok> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();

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
            let (end, _) = lex::scan_block_comment(sql, i, true);
            i = end;
            continue;
        }
        if let Some((end, _)) = lex::scan_pg_escape_string(sql, i) {
            i = end;
            continue;
        }
        if let Some((end, _)) = lex::scan_oracle_q_string(sql, i) {
            i = end;
            continue;
        }
        if b == b'$'
            && let Some((end, _)) = lex::scan_dollar_quoted_string(sql, i)
        {
            i = end;
            continue;
        }
        if b == b'\'' {
            let (end, _) = lex::scan_single_quoted_string(sql, i, false);
            i = end;
            continue;
        }
        // 双字符运算符：`||`, `!=`, `<>`, `<=`, `>=`
        if i + 1 < len {
            let pair = &bytes[i..i + 2];
            if matches!(pair, b"||" | b"!=" | b"<>" | b"<=" | b">=") {
                let text = sql[i..i + 2].to_string();
                out.push(Tok {
                    word: false,
                    value: text.clone(),
                    text,
                });
                i += 2;
                continue;
            }
        }
        if matches!(b, b'"' | b'`' | b'[') {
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
            out.push(Tok {
                word: false,
                text: sql[start..i].to_string(),
                value: val,
            });
            continue;
        }
        let ch = sql[i..].chars().next().unwrap();
        if ch.is_alphanumeric() || ch == '_' {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                if c.is_alphanumeric() || c == '_' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let text = sql[start..i].to_string();
            out.push(Tok {
                word: true,
                value: text.clone(),
                text,
            });
            continue;
        }
        let start = i;
        i += ch.len_utf8();
        let text = sql[start..i].to_string();
        out.push(Tok {
            word: false,
            value: text.clone(),
            text,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mines_ansi_joins_and_oracle_comma_joins_resolving_aliases() {
        let stmts = vec![
            "SELECT * FROM orders o JOIN customers c ON o.customer_id = c.id".into(),
            "SELECT * FROM public.orders ord, public.customers cust WHERE ord.customer_id = cust.id".into(),
            // CTE must be skipped!
            "WITH tmp AS (SELECT * FROM orders) SELECT * FROM tmp t JOIN customers c ON t.customer_id = c.id".into(),
            // Subquery alias must be skipped!
            "SELECT * FROM (SELECT * FROM orders) sub JOIN customers c ON sub.customer_id = c.id".into(),
        ];
        let mined = SqlJoinMiner::mine(&stmts);
        assert_eq!(mined.len(), 1);
        assert_eq!(mined[0].left_table, "customers");
        assert_eq!(mined[0].left_column, "id");
        assert_eq!(mined[0].right_table, "orders");
        assert_eq!(mined[0].right_column, "customer_id");
        assert_eq!(mined[0].hits, 2);
    }

    #[test]
    fn supports_oracle_outer_join_and_three_part_schema_table_col() {
        let stmts = vec![
            "SELECT * FROM orders o, customers c WHERE o.customer_id = c.id(+)".into(),
            "SELECT * FROM orders o, customers c WHERE o.customer_id(+) = c.id".into(),
            "SELECT * FROM app.orders, app.customers WHERE app.orders.customer_id = app.customers.id".into(),
        ];
        let mined = SqlJoinMiner::mine(&stmts);
        assert_eq!(mined.len(), 1);
        assert_eq!(mined[0].left_table, "customers");
        assert_eq!(mined[0].left_column, "id");
        assert_eq!(mined[0].right_table, "orders");
        assert_eq!(mined[0].right_column, "customer_id");
        assert_eq!(mined[0].hits, 3);
    }

    #[test]
    fn excludes_arithmetic_concat_functions_and_update_set_assignments_across_parens() {
        let stmts = vec![
            // 算术/拼接运算与函数调用不应被误挖
            "SELECT * FROM orders o JOIN customers c ON o.id = c.id + 1".into(),
            "SELECT * FROM orders o JOIN customers c ON 1 + o.id = c.id".into(),
            "SELECT * FROM orders o JOIN customers c ON o.code = c.code || '_bak'".into(),
            "SELECT * FROM orders o JOIN customers c ON o.amt = c.amt * 2".into(),
            "SELECT * FROM orders o JOIN customers c ON o.amt = c.amt / 2".into(),
            "SELECT * FROM orders o JOIN customers c ON o.amt = c.amt - 1".into(),
            "SELECT * FROM orders o JOIN customers c ON o.amt = c.amt % 10".into(),
            "SELECT * FROM orders o JOIN customers c ON o.id = c.normalize_id(1)".into(),
            "SELECT * FROM orders o JOIN customers c ON o.id <= c.id".into(),
            // UPDATE ... SET 含带 WHERE 的子查询后，逗号后的赋值 `o.status = c.status` 必须保持屏蔽；
            // 仅真正的外层 WHERE `o.customer_id = c.id` 与子查询内 WHERE `i.order_id = o.id` 被提取
            "UPDATE orders o \
             SET o.total = (SELECT SUM(i.qty) FROM items i WHERE i.order_id = o.id), \
                 o.status = c.status \
             FROM customers c \
             WHERE o.customer_id = c.id"
                .into(),
        ];
        let mined = SqlJoinMiner::mine(&stmts);
        let pairs: Vec<(&str, &str, &str, &str)> = mined
            .iter()
            .map(|r| {
                (
                    r.left_table.as_str(),
                    r.left_column.as_str(),
                    r.right_table.as_str(),
                    r.right_column.as_str(),
                )
            })
            .collect();
        assert_eq!(pairs.len(), 2, "unexpected mined pairs: {pairs:?}");
        assert!(pairs.contains(&("customers", "id", "orders", "customer_id")));
        assert!(pairs.contains(&("items", "order_id", "orders", "id")));
        assert!(
            !pairs.iter().any(|p| p.1 == "status" || p.3 == "status"),
            "UPDATE SET assignment leaked: {pairs:?}"
        );
    }

    #[test]
    fn handles_escaped_brackets_nested_comments_pg_escape_and_oracle_q_strings() {
        let stmts = vec![
            // Nested block comments & PG E'...' / Oracle q'[...]' must not leak fake joins
            "SELECT * /* outer /* inner */ FROM fake_a fa JOIN fake_b fb ON fa.id = fb.id */ \
             FROM orders o JOIN customers c ON o.customer_id = c.id \
             WHERE o.note = E'a\\'b o.bad = c.bad' AND c.tag = q'[o.bad2 = c.bad2']'"
                .into(),
            // Escaped `]]` inside SQL Server bracket identifiers
            "SELECT * FROM [ord]]tbl] o JOIN [cust]]tbl] c ON o.[cust]]id] = c.[id]".into(),
        ];
        let mined = SqlJoinMiner::mine(&stmts);
        let pairs: Vec<(&str, &str, &str, &str)> = mined
            .iter()
            .map(|r| {
                (
                    r.left_table.as_str(),
                    r.left_column.as_str(),
                    r.right_table.as_str(),
                    r.right_column.as_str(),
                )
            })
            .collect();
        assert_eq!(pairs.len(), 2, "unexpected mined pairs: {pairs:?}");
        assert!(pairs.contains(&("customers", "id", "orders", "customer_id")));
        assert!(pairs.contains(&("cust]tbl", "id", "ord]tbl", "cust]id")));
    }
}
