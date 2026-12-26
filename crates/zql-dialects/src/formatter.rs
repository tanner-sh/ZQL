use crate::lex;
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
    "SELECT",
    "DISTINCT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "AS",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "FULL",
    "CROSS",
    "ON",
    "GROUP",
    "BY",
    "HAVING",
    "ORDER",
    "ASC",
    "DESC",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "NEXT",
    "ROWS",
    "ONLY",
    "UNION",
    "ALL",
    "INTERSECT",
    "EXCEPT",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "ALTER",
    "DROP",
    "TABLE",
    "VIEW",
    "INDEX",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DEFAULT",
    "CONSTRAINT",
    "UNIQUE",
    "WITH",
    "RECURSIVE",
    "BETWEEN",
    "LIKE",
    "ILIKE",
    "EXISTS",
    "CAST",
    "COALESCE",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
];

#[derive(Clone, Debug)]
enum FmtTok {
    Word(String),
    Raw(String), // string literal, quoted ident, comment, parameter, ::
    Op(String),  // single or multi-char SQL operator (>=, <=, <>, !=, ||, ->>, ->, <=>, =, ...)
    Punct(char),
}

/// Clean dialect-aware SQL formatter preserving string literals, comments, quoted identifiers, and `:params`.
pub struct SqlFormatter;

impl SqlFormatter {
    pub fn format(sql: &str, db_type: DbType) -> String {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let tokens = lex(trimmed, db_type);
        // R-10: Return procedural blocks/routines verbatim so formatting never corrupts control flow.
        if is_procedural_script(&tokens) {
            return trimmed.to_string();
        }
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
                let extra_indent = matches!(
                    clause,
                    "ON" | "JOIN"
                        | "LEFT JOIN"
                        | "RIGHT JOIN"
                        | "INNER JOIN"
                        | "FULL JOIN"
                        | "CROSS JOIN"
                        | "LEFT OUTER JOIN"
                        | "RIGHT OUTER JOIN"
                        | "FULL OUTER JOIN"
                );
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
                    let is_cast = r == "::";
                    let is_line_comment = r.starts_with("--") || r.starts_with('#');
                    if need_space && !is_cast {
                        out.push(' ');
                    }
                    out.push_str(r);
                    if is_line_comment {
                        out.push('\n');
                        push_indent(&mut out, indent);
                        need_space = false;
                    } else {
                        need_space = !is_cast;
                    }
                }
                FmtTok::Op(op) => {
                    if need_space {
                        out.push(' ');
                    }
                    out.push_str(op);
                    need_space = true;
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
                    out.push(*ch);
                    need_space = false;
                }
            }
            i += 1;
        }

        out.trim().to_string()
    }
}

fn is_procedural_script(tokens: &[FmtTok]) -> bool {
    // Single-pass O(N) check across `;`-delimited segments so multi-statement scripts
    // never suffer exponential recursion and `BEGIN; SELECT CASE ... END; COMMIT;`
    // is never misclassified as a compound procedural block.
    for seg in tokens.split(|t| matches!(t, FmtTok::Punct(';'))) {
        if is_procedural_segment(seg) {
            return true;
        }
    }
    false
}

fn is_procedural_segment(seg: &[FmtTok]) -> bool {
    let mut words = seg.iter().filter_map(|t| match t {
        FmtTok::Word(w) => Some(w.as_str()),
        _ => None,
    });
    let Some(first) = words.next() else {
        return false;
    };
    if first.eq_ignore_ascii_case("DECLARE")
        || first.eq_ignore_ascii_case("DO")
        || first.eq_ignore_ascii_case("DELIMITER")
    {
        return true;
    }
    if first.eq_ignore_ascii_case("BEGIN") {
        // Pure short transaction statements (`BEGIN`, `BEGIN WORK`, `BEGIN TRANSACTION`,
        // SQLite `BEGIN DEFERRED|IMMEDIATE|EXCLUSIVE [TRANSACTION]`) may be formatted normally;
        // compound `BEGIN ...` blocks (`BEGIN NOT ATOMIC`, `BEGIN <stmt>`) stay verbatim.
        let rest: Vec<&str> = words.take(3).collect();
        if rest.is_empty() {
            return false;
        }
        if rest.len() == 1
            && (rest[0].eq_ignore_ascii_case("WORK")
                || rest[0].eq_ignore_ascii_case("TRANSACTION")
                || rest[0].eq_ignore_ascii_case("DEFERRED")
                || rest[0].eq_ignore_ascii_case("IMMEDIATE")
                || rest[0].eq_ignore_ascii_case("EXCLUSIVE"))
        {
            return false;
        }
        if rest.len() == 2
            && (rest[0].eq_ignore_ascii_case("DEFERRED")
                || rest[0].eq_ignore_ascii_case("IMMEDIATE")
                || rest[0].eq_ignore_ascii_case("EXCLUSIVE"))
            && rest[1].eq_ignore_ascii_case("TRANSACTION")
        {
            return false;
        }
        return true;
    }
    if first.eq_ignore_ascii_case("CREATE") {
        for w in words.take(10) {
            if w.eq_ignore_ascii_case("PROCEDURE")
                || w.eq_ignore_ascii_case("FUNCTION")
                || w.eq_ignore_ascii_case("TRIGGER")
                || w.eq_ignore_ascii_case("PACKAGE")
                || w.eq_ignore_ascii_case("EVENT")
                || w.eq_ignore_ascii_case("TYPE")
            {
                return true;
            }
            if w.eq_ignore_ascii_case("TABLE")
                || w.eq_ignore_ascii_case("VIEW")
                || w.eq_ignore_ascii_case("INDEX")
                || w.eq_ignore_ascii_case("SCHEMA")
                || w.eq_ignore_ascii_case("DATABASE")
                || w.eq_ignore_ascii_case("SEQUENCE")
            {
                return false;
            }
        }
    }
    false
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

fn match_multi_char_op(rest: &str) -> Option<&'static str> {
    const OPS: &[&str] = &[
        "<=>", "->>", "#>>", "!~*", ">=", "<=", "<>", "!=", "||", "->", "#>", "@>", "<@", ":=",
        "=>", "<<", ">>", "&&", "~*", "!~",
    ];
    OPS.iter().copied().find(|&op| rest.starts_with(op))
}

fn lex(sql: &str, db_type: DbType) -> Vec<FmtTok> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_mysql_compatible();
    let is_pg = db_type == DbType::PostgreSql;
    let is_oracle_family = db_type.is_oracle_family();
    let nested_comments = lex::supports_nested_block_comments(db_type);
    let backslash_escapes_quote = is_mysql_family || db_type == DbType::ClickHouse;
    let supports_dollar_quote = matches!(db_type, DbType::PostgreSql | DbType::H2);
    let is_sqlserver = db_type == DbType::SqlServer;

    let mut i = 0;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // -- comment (enforces MySQL trailing whitespace/control/EOF rule)
        if lex::is_dash_line_comment(bytes, i, db_type) {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // MySQL # line comment
        if is_mysql_family && b == b'#' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // /* comment */ (nested for PG/MSSQL)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            let (end, _) = lex::scan_block_comment(sql, i, nested_comments);
            out.push(FmtTok::Raw(sql[start..end].to_string()));
            i = end;
            continue;
        }
        // PostgreSQL C-style escape string `E'...'` / `e'...'`
        if is_pg && let Some((end, _)) = lex::scan_pg_escape_string(sql, i) {
            out.push(FmtTok::Raw(sql[i..end].to_string()));
            i = end;
            continue;
        }
        // Oracle / OB-Oracle / Dameng alternative quoting `q'[...]'` / `Q'{...}'` / `nq'...'`
        if is_oracle_family && let Some((end, _)) = lex::scan_oracle_q_string(sql, i) {
            out.push(FmtTok::Raw(sql[i..end].to_string()));
            i = end;
            continue;
        }
        // Single-quoted string literal (handles '' and MySQL/ClickHouse \')
        if b == b'\'' {
            let start = i;
            let (end, _) = lex::scan_single_quoted_string(sql, i, backslash_escapes_quote);
            out.push(FmtTok::Raw(sql[start..end].to_string()));
            i = end;
            continue;
        }
        // Double-quoted string/identifier (supports `\"` escape in MySQL family)
        if b == b'"' {
            let start = i;
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'"', is_mysql_family);
            out.push(FmtTok::Raw(sql[start..end].to_string()));
            i = end;
            continue;
        }
        // Backtick identifier
        if b == b'`' {
            let start = i;
            let (end, _) = lex::scan_quoted_ident_or_str(sql, i, b'`', false);
            out.push(FmtTok::Raw(sql[start..end].to_string()));
            i = end;
            continue;
        }
        // SQL Server bracket identifier `[...]`
        if is_sqlserver && b == b'[' {
            let start = i;
            let (end, _) = lex::scan_bracket_ident(sql, i);
            out.push(FmtTok::Raw(sql[start..end].to_string()));
            i = end;
            continue;
        }
        // PostgreSQL / H2 dollar-quoted string `$tag$...$tag$`
        if supports_dollar_quote
            && b == b'$'
            && let Some((end, _)) = lex::scan_dollar_quoted_string(sql, i)
        {
            out.push(FmtTok::Raw(sql[i..end].to_string()));
            i = end;
            continue;
        }
        // Positional placeholder `$1`, `$2`, ...
        if b == b'$' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // Named `@param` placeholder
        if b == b'@' && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
        {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(FmtTok::Raw(sql[start..i].to_string()));
            continue;
        }
        // Positional `?` placeholder
        if b == b'?' {
            out.push(FmtTok::Raw("?".into()));
            i += 1;
            continue;
        }
        // :: cast, := assignment, or :param
        if b == b':' {
            if i + 1 < len && bytes[i + 1] == b':' {
                out.push(FmtTok::Raw("::".into()));
                i += 2;
                continue;
            }
            if i + 1 < len && bytes[i + 1] == b'=' {
                out.push(FmtTok::Op(":=".into()));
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
        // Multi-character operators (>=, <=, <>, !=, ||, ->, ->>, <=>, ...)
        if let Some(op) = match_multi_char_op(&sql[i..]) {
            out.push(FmtTok::Op(op.to_string()));
            i += op.len();
            continue;
        }
        let ch = sql[i..].chars().next().unwrap();
        if matches!(ch, '=' | '<' | '>' | '+' | '-' | '*' | '/' | '%') {
            out.push(FmtTok::Op(ch.to_string()));
            i += 1;
            continue;
        }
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

    #[test]
    fn bug19_preserves_multi_char_operators_and_dialect_literals() {
        let formatted = SqlFormatter::format(
            "select id::text, payload->>'name', payload->'meta', a||b from orders where total>=100 and qty<=5 and status<>'X' and flag!=0",
            DbType::PostgreSql,
        );
        assert!(formatted.contains("id::text"), "got:\n{formatted}");
        assert!(
            formatted.contains("payload ->> 'name'"),
            "got:\n{formatted}"
        );
        assert!(formatted.contains("payload -> 'meta'"), "got:\n{formatted}");
        assert!(formatted.contains("a || b"), "got:\n{formatted}");
        assert!(formatted.contains("total >= 100"), "got:\n{formatted}");
        assert!(formatted.contains("qty <= 5"), "got:\n{formatted}");
        assert!(formatted.contains("status <> 'X'"), "got:\n{formatted}");
        assert!(formatted.contains("flag != 0"), "got:\n{formatted}");
        assert!(
            !formatted.contains("> =") && !formatted.contains("< =") && !formatted.contains("< >")
        );

        // MySQL backslash escape inside string literal
        let mysql_fmt = SqlFormatter::format(
            r"select * from users where name = 'it\'s >= 1' and id <=> 1",
            DbType::MySql,
        );
        assert!(mysql_fmt.contains(r"'it\'s >= 1'"), "got:\n{mysql_fmt}");
        assert!(mysql_fmt.contains("id <=> 1"), "got:\n{mysql_fmt}");

        // PostgreSQL dollar-quoted body preserved verbatim
        let pg_fmt = SqlFormatter::format(
            "select $$a>=b; select from where$$ as body where id = $1",
            DbType::PostgreSql,
        );
        assert!(
            pg_fmt.contains("$$a>=b; select from where$$"),
            "got:\n{pg_fmt}"
        );
        assert!(pg_fmt.contains("id = $1"), "got:\n{pg_fmt}");

        // SQL Server bracketed identifiers preserved verbatim
        let mssql_fmt = SqlFormatter::format(
            "select [select from], [a>=b] from [dbo].[order items] where [qty] >= 10",
            DbType::SqlServer,
        );
        assert!(mssql_fmt.contains("[select from]"), "got:\n{mssql_fmt}");
        assert!(mssql_fmt.contains("[a>=b]"), "got:\n{mssql_fmt}");
        assert!(
            mssql_fmt.contains("[dbo].[order items]"),
            "got:\n{mssql_fmt}"
        );
        assert!(mssql_fmt.contains("[qty] >= 10"), "got:\n{mssql_fmt}");
    }

    #[test]
    fn r07_r10_preserves_procedural_blocks_oracle_q_pg_escape_and_mysql_double_quotes() {
        // R-10: Procedural blocks returned verbatim
        for (db, proc_sql) in [
            (
                DbType::Oracle,
                "DECLARE\n  v_cnt NUMBER := 0;\nBEGIN\n  IF v_cnt = 0 THEN\n    NULL;\n  END IF;\nEND;",
            ),
            (DbType::Oracle, "BEGIN\n  DBMS_OUTPUT.PUT_LINE('hi');\nEND;"),
            (
                DbType::MySql,
                "CREATE PROCEDURE p_test(IN x INT)\nBEGIN\n  IF x > 0 THEN\n    SELECT x;\n  END IF;\nEND;",
            ),
            (
                DbType::Oracle,
                "CREATE OR REPLACE PACKAGE BODY pkg AS\n  PROCEDURE p IS BEGIN NULL; END;\nEND pkg;",
            ),
            (
                DbType::PostgreSql,
                "CREATE OR REPLACE FUNCTION f(x INT) RETURNS INT AS $$\nBEGIN\n  RETURN x + 1;\nEND;\n$$ LANGUAGE plpgsql;",
            ),
            (
                DbType::Sqlite,
                "CREATE TRIGGER trg_a AFTER INSERT ON t\nBEGIN\n  UPDATE t SET x = 1 WHERE id = NEW.id;\nEND;",
            ),
            (DbType::PostgreSql, "DO $$\nBEGIN\n  PERFORM 1;\nEND\n$$;"),
        ] {
            assert_eq!(
                SqlFormatter::format(proc_sql, db),
                proc_sql,
                "{db:?} procedural block must remain verbatim"
            );
        }

        // Oracle q'[...]' preserved verbatim during formatting
        let ora_fmt = SqlFormatter::format(
            "select q'[select from where '' >= 1]' from dual where id = 1",
            DbType::Oracle,
        );
        assert!(
            ora_fmt.contains("q'[select from where '' >= 1]'"),
            "got:\n{ora_fmt}"
        );

        // PostgreSQL E'...' and nested block comments preserved verbatim
        let pg_fmt = SqlFormatter::format(
            r"select E'it\'s from where', /* outer /* inner */ */ id from users",
            DbType::PostgreSql,
        );
        assert!(pg_fmt.contains(r"E'it\'s from where'"), "got:\n{pg_fmt}");
        assert!(pg_fmt.contains("/* outer /* inner */ */"), "got:\n{pg_fmt}");

        // MySQL double-quoted `\"` preserved verbatim
        let my_fmt =
            SqlFormatter::format(r#"select "hello \"from where\"" from users"#, DbType::MySql);
        assert!(
            my_fmt.contains(r#""hello \"from where\"""#),
            "got:\n{my_fmt}"
        );

        // Short transaction `BEGIN;` + `SELECT CASE ... END;` + `COMMIT;` must be formatted normally
        let tx_input = "begin; select case when 1=1 then 1 end from dual; commit;";
        let tx_case = SqlFormatter::format(tx_input, DbType::PostgreSql);
        assert_ne!(tx_case, tx_input);
        assert!(
            tx_case.contains("SELECT CASE WHEN 1 = 1 THEN 1 END\nFROM dual;"),
            "got:\n{tx_case}"
        );

        // MySQL `--1` is arithmetic `-(-1)`, NOT a line comment that swallows `from t`
        let mysql_arith = SqlFormatter::format("select 1--1 from t", DbType::MySql);
        assert!(mysql_arith.contains("\nFROM t"), "got:\n{mysql_arith}");

        // Large 60-statement batch must format in linear O(N) time without exponential blowup
        let batch: String = (1..=60)
            .map(|n| format!("select {n} from t where id = {n};"))
            .collect::<Vec<_>>()
            .join(" ");
        let batch_fmt = SqlFormatter::format(&batch, DbType::MySql);
        assert!(batch_fmt.contains("SELECT 1"));
        assert!(batch_fmt.contains("SELECT 60"));
    }
}
