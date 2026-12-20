use zql_core::DbType;

const MAJOR_CLAUSES: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP BY",
    "HAVING",
    "ORDER BY",
    "LIMIT",
    "OFFSET",
    "UNION",
    "UNION ALL",
    "INTERSECT",
    "EXCEPT",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "LEFT JOIN",
    "RIGHT JOIN",
    "INNER JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "LEFT OUTER JOIN",
    "RIGHT OUTER JOIN",
    "FULL OUTER JOIN",
    "JOIN",
    "ON",
    "RETURNING",
];

const UPPERCASE_KEYWORDS: &[&str] = &[
    "SELECT", "DISTINCT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "IS", "NULL", "AS",
    "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "FULL", "CROSS", "ON", "GROUP", "BY", "HAVING",
    "ORDER", "ASC", "DESC", "LIMIT", "OFFSET", "FETCH", "NEXT", "ROWS", "ONLY", "UNION", "ALL",
    "INTERSECT", "EXCEPT", "CASE", "WHEN", "THEN", "ELSE", "END", "INSERT", "INTO", "VALUES",
    "UPDATE", "SET", "DELETE", "CREATE", "ALTER", "DROP", "TABLE", "VIEW", "INDEX", "PRIMARY",
    "KEY", "FOREIGN", "REFERENCES", "DEFAULT", "CONSTRAINT", "UNIQUE", "WITH", "RECURSIVE",
    "BETWEEN", "LIKE", "ILIKE", "EXISTS", "CAST", "COALESCE", "COUNT", "SUM", "AVG", "MIN", "MAX",
];

#[derive(Clone, Debug)]
enum FmtTok {
    Word(String),
    Raw(String), // string literal, quoted ident, comment, parameter
    Punct(char),
}

/// Clean dialect-aware SQL formatter preserving string literals, comments, quoted identifiers, and `:params`.
pub struct SqlFormatter;

impl SqlFormatter {
    pub fn format(sql: &str, _db_type: DbType) -> String {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let tokens = lex(trimmed);
        let mut out = String::with_capacity(trimmed.len() + 32);
        let mut indent: usize = 0;
        let mut i = 0;
        let mut need_space = false;

        while i < tokens.len() {
            // Check multi-word clauses at current position
            if let Some((clause, consumed)) = match_major_clause(&tokens, i) {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                    push_indent(&mut out, indent);
                }
                let extra_indent = matches!(clause, "ON" | "JOIN" | "LEFT JOIN" | "RIGHT JOIN" | "INNER JOIN" | "FULL JOIN" | "CROSS JOIN" | "LEFT OUTER JOIN" | "RIGHT OUTER JOIN" | "FULL OUTER JOIN");
                if extra_indent && out.ends_with('\n') {
                    push_indent(&mut out, indent);
                }
                out.push_str(clause);
                need_space = true;
                i += consumed;
                continue;
            }

            match &tokens[i] {
                FmtTok::Word(w) => {
                    let upper = w.to_ascii_uppercase();
                    if matches!(upper.as_str(), "AND" | "OR") && indent == 0 {
                        out.push('\n');
                        push_indent(&mut out, indent + 1);
                        out.push_str(&upper);
                        need_space = true;
                    } else {
                        if need_space {
                            out.push(' ');
                        }
                        if UPPERCASE_KEYWORDS.contains(&upper.as_str()) {
                            out.push_str(&upper);
                        } else {
                            out.push_str(w);
                        }
                        need_space = true;
                    }
                }
                FmtTok::Raw(r) => {
                    if need_space && !r.starts_with("::") {
                        out.push(' ');
                    }
                    out.push_str(r);
                    need_space = !r.starts_with("--");
                    if r.starts_with("--") {
                        out.push('\n');
                        push_indent(&mut out, indent);
                        need_space = false;
                    }
                }
                FmtTok::Punct(',') => {
                    out.push(',');
                    if indent == 0 {
                        out.push('\n');
                        push_indent(&mut out, indent + 1);
                        need_space = false;
                    } else {
                        need_space = true;
                    }
                }
                FmtTok::Punct('(') => {
                    if need_space && !out.ends_with('(') {
                        out.push(' ');
                    }
                    out.push('(');
                    indent += 1;
                    need_space = false;
                }
                FmtTok::Punct(')') => {
                    indent = indent.saturating_sub(1);
                    out.push(')');
                    need_space = true;
                }
                FmtTok::Punct('.') => {
                    out.push('.');
                    need_space = false;
                }
                FmtTok::Punct(';') => {
                    out.push(';');
                    if i + 1 < tokens.len() {
                        out.push_str("\n\n");
                    }
                    need_space = false;
                }
                FmtTok::Punct(ch) => {
                    if matches!(ch, '=' | '<' | '>' | '+' | '-' | '*' | '/') {
                        if need_space {
                            out.push(' ');
                        }
                        out.push(*ch);
                        need_space = true;
                    } else {
                        out.push(*ch);
                        need_space = false;
                    }
                }
            }
            i += 1;
        }

        out.trim().to_string()
    }
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn match_major_clause(tokens: &[FmtTok], start: usize) -> Option<(&'static str, usize)> {
    // Try longest match first (3 words, 2 words, 1 word)
    let mut words = Vec::new();
    for k in 0..3 {
        match tokens.get(start + k) {
            Some(FmtTok::Word(w)) => words.push(w.to_ascii_uppercase()),
            _ => break,
        }
    }
    for n in (1..=words.len()).rev() {
        let joined = words[..n].join(" ");
        if let Some(&clause) = MAJOR_CLAUSES.iter().find(|&&c| c == joined) {
            return Some((clause, n));
        }
    }
    None
}

fn lex(sql: &str) -> Vec<FmtTok> {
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
        // -- comment
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // /* comment */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // Strings & quoted idents
        if matches!(b, b'\'' | b'"' | b'`') {
            let q = b;
            let start = i;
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
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // :: cast or :param
        if b == b':' {
            if i + 1 < len && bytes[i + 1] == b':' {
                out.push(FmtTok::Raw("::".into()));
                i += 2;
                continue;
            }
            if i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                let start = i;
                i += 1;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(FmtTok::Raw(sql[start..i].to_string()));
                continue;
            }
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
            out.push(FmtTok::Word(sql[start..i].to_string()));
            continue;
        }
        out.push(FmtTok::Punct(ch));
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_select_preserving_strings_and_params() {
        let formatted = SqlFormatter::format(
            "select u.id, u.name from users u left join orders o on o.user_id = u.id where u.status = 'from where' and u.id = :user_id order by u.id desc",
            DbType::PostgreSql,
        );
        assert!(formatted.starts_with("SELECT u.id,\n  u.name\nFROM users u\nLEFT JOIN orders o\nON o.user_id = u.id\nWHERE u.status = 'from where'\n  AND u.id = :user_id\nORDER BY u.id DESC"));
    }
}
