use mdd_core::join_inference::canonical_relation_key;
use mdd_core::MinedTableRelation;
use std::collections::{HashMap, HashSet};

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

    // Scan equality comparisons `qual1.col1 = qual2.col2` inside ON / WHERE clauses
    let mut pairs = Vec::new();
    let mut in_cond = false;
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if t.word {
            let up = t.text.to_ascii_uppercase();
            if matches!(up.as_str(), "ON" | "WHERE") {
                in_cond = true;
                i += 1;
                continue;
            }
            if matches!(
                up.as_str(),
                "SELECT" | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "UNION" | "SET"
            ) {
                in_cond = false;
                i += 1;
                continue;
            }
        }
        if in_cond
            && i + 6 < tokens.len()
            && is_ident(&tokens[i])
            && tokens[i + 1].text == "."
            && is_ident(&tokens[i + 2])
            && tokens[i + 3].text == "="
            && is_ident(&tokens[i + 4])
            && tokens[i + 5].text == "."
            && is_ident(&tokens[i + 6])
        {
            let q1 = tokens[i].value.to_lowercase();
            let c1 = tokens[i + 2].value.clone();
            let q2 = tokens[i + 4].value.to_lowercase();
            let c2 = tokens[i + 6].value.clone();
            if let (Some(Some(t1)), Some(Some(t2))) = (alias_map.get(&q1), alias_map.get(&q2))
                && (!t1.eq_ignore_ascii_case(t2) || !c1.eq_ignore_ascii_case(&c2)) {
                    pairs.push((t1.clone(), c1, t2.clone(), c2));
                }
            i += 7;
            continue;
        }
        i += 1;
    }
    pairs
}

/// Maps lowercase alias/table qualifier -> `Some(real_table_name)` or `None` if ambiguous/subquery/CTE.
fn collect_table_aliases(tokens: &[Tok], ctes: &HashSet<String>) -> HashMap<String, Option<String>> {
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
        let is_from_or_join = tokens[i].word
            && matches!(tokens[i].text.to_ascii_uppercase().as_str(), "FROM" | "JOIN");
        if !is_from_or_join {
            i += 1;
            continue;
        }
        let is_from = tokens[i].text.eq_ignore_ascii_case("FROM");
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
                // Optional schema.table
                let mut table_name = tokens[i].value.clone();
                i += 1;
                while i + 1 < tokens.len() && tokens[i].text == "." && is_ident(&tokens[i + 1]) {
                    table_name = tokens[i + 1].value.clone();
                    i += 2;
                }
                let real = if ctes.contains(&table_name.to_lowercase()) {
                    None
                } else {
                    Some(table_name.clone())
                };
                // Register bare table name as its own qualifier
                insert_alias(table_name.clone(), real.clone());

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

            // Oracle comma-join: `FROM a t1, b t2`
            if is_from && i < tokens.len() && tokens[i].text == "," {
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
            if i < tokens.len() && tokens[i].word && tokens[i].text.eq_ignore_ascii_case("RECURSIVE") {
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
        "ON" | "WHERE" | "JOIN" | "LEFT" | "RIGHT" | "INNER" | "OUTER" | "FULL" | "CROSS"
            | "GROUP" | "ORDER" | "HAVING" | "LIMIT" | "OFFSET" | "UNION" | "SET" | "USING"
            | "SELECT" | "FROM" | "AND" | "OR" | "AS" | "FETCH" | "FOR"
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
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if b == b'\'' {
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
            continue;
        }
        if matches!(b, b'"' | b'`' | b'[') {
            let close = if b == b'[' { b']' } else { b };
            let start = i;
            i += 1;
            let mut val = String::new();
            while i < len {
                if bytes[i] == close {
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
}
