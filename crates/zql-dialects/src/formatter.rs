use crate::lex;
use zql_core::{
    DbType, SqlCommaPosition, SqlFormatOptions, SqlFormatStyle, SqlKeywordCase,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClauseKind {
    With,
    Select,
    From,
    Join,
    On,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Set,
    InsertInto,
    Values,
    MergeInto,
    Using,
    SetOp,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct ClauseSpec {
    canonical: &'static str,
    kind: ClauseKind,
}

const MAJOR_CLAUSES: &[ClauseSpec] = &[
    ClauseSpec {
        canonical: "ON DUPLICATE KEY UPDATE",
        kind: ClauseKind::Set,
    },
    ClauseSpec {
        canonical: "WHEN NOT MATCHED THEN",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "WHEN MATCHED THEN",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "LEFT OUTER JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "RIGHT OUTER JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "FULL OUTER JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "NATURAL LEFT JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "NATURAL RIGHT JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "SELECT DISTINCT",
        kind: ClauseKind::Select,
    },
    ClauseSpec {
        canonical: "WITH RECURSIVE",
        kind: ClauseKind::With,
    },
    ClauseSpec {
        canonical: "GROUP BY",
        kind: ClauseKind::GroupBy,
    },
    ClauseSpec {
        canonical: "ORDER BY",
        kind: ClauseKind::OrderBy,
    },
    ClauseSpec {
        canonical: "UNION ALL",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "INTERSECT ALL",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "EXCEPT ALL",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "INSERT INTO",
        kind: ClauseKind::InsertInto,
    },
    ClauseSpec {
        canonical: "INSERT ALL",
        kind: ClauseKind::InsertInto,
    },
    ClauseSpec {
        canonical: "DELETE FROM",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "MERGE INTO",
        kind: ClauseKind::MergeInto,
    },
    ClauseSpec {
        canonical: "LEFT JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "RIGHT JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "INNER JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "FULL JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "CROSS JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "NATURAL JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "CROSS APPLY",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "OUTER APPLY",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "FETCH FIRST",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "FETCH NEXT",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "FOR UPDATE",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "START WITH",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "CONNECT BY",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "ON CONFLICT",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "SELECT",
        kind: ClauseKind::Select,
    },
    ClauseSpec {
        canonical: "FROM",
        kind: ClauseKind::From,
    },
    ClauseSpec {
        canonical: "WHERE",
        kind: ClauseKind::Where,
    },
    ClauseSpec {
        canonical: "HAVING",
        kind: ClauseKind::Having,
    },
    ClauseSpec {
        canonical: "QUALIFY",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "WINDOW",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "LIMIT",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "OFFSET",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "UNION",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "INTERSECT",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "EXCEPT",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "MINUS",
        kind: ClauseKind::SetOp,
    },
    ClauseSpec {
        canonical: "VALUES",
        kind: ClauseKind::Values,
    },
    ClauseSpec {
        canonical: "UPDATE",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "SET",
        kind: ClauseKind::Set,
    },
    ClauseSpec {
        canonical: "JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "STRAIGHT_JOIN",
        kind: ClauseKind::Join,
    },
    ClauseSpec {
        canonical: "ON",
        kind: ClauseKind::On,
    },
    ClauseSpec {
        canonical: "USING",
        kind: ClauseKind::Using,
    },
    ClauseSpec {
        canonical: "RETURNING",
        kind: ClauseKind::Other,
    },
    ClauseSpec {
        canonical: "WITH",
        kind: ClauseKind::With,
    },
];

/// SQL keywords normalized by `SqlKeywordCase`. Intentionally excludes common column names
/// (`id`, `name`, `status`, `type`, `date`, `value`, `data`, `comment`, `level`) so identifiers
/// are not accidentally rewritten.
const SQL_KEYWORDS: &[&str] = &[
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
    "NATURAL",
    "STRAIGHT_JOIN",
    "APPLY",
    "ON",
    "USING",
    "GROUP",
    "BY",
    "HAVING",
    "ORDER",
    "ASC",
    "DESC",
    "NULLS",
    "FIRST",
    "LAST",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "NEXT",
    "ROWS",
    "ROW",
    "ONLY",
    "TOP",
    "UNION",
    "ALL",
    "INTERSECT",
    "EXCEPT",
    "MINUS",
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
    "MERGE",
    "MATCHED",
    "RETURNING",
    "CONFLICT",
    "DO",
    "NOTHING",
    "DUPLICATE",
    "CREATE",
    "REPLACE",
    "ALTER",
    "DROP",
    "TRUNCATE",
    "TABLE",
    "TEMPORARY",
    "TEMP",
    "VIEW",
    "MATERIALIZED",
    "INDEX",
    "SCHEMA",
    "DATABASE",
    "SEQUENCE",
    "TRIGGER",
    "PROCEDURE",
    "FUNCTION",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DEFAULT",
    "CONSTRAINT",
    "UNIQUE",
    "CHECK",
    "CASCADE",
    "RESTRICT",
    "WITH",
    "RECURSIVE",
    "LATERAL",
    "BETWEEN",
    "LIKE",
    "ILIKE",
    "SIMILAR",
    "TO",
    "ESCAPE",
    "EXISTS",
    "ANY",
    "SOME",
    "OVER",
    "PARTITION",
    "RANGE",
    "UNBOUNDED",
    "PRECEDING",
    "FOLLOWING",
    "CURRENT",
    "FILTER",
    "WITHIN",
    "QUALIFY",
    "WINDOW",
    "START",
    "CONNECT",
    "PRIOR",
    "NOCYCLE",
    "SIBLINGS",
    "FOR",
    "IF",
    "TRUE",
    "FALSE",
    "UNKNOWN",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "TRANSACTION",
    "WORK",
    "EXPLAIN",
    "ANALYZE",
    "CAST",
    "COALESCE",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
];

/// Keywords that take a leading space before `(` (as opposed to function/type calls like `COUNT(` or `VARCHAR2(`).
const SPACE_BEFORE_PAREN_KEYWORDS: &[&str] = &[
    "SELECT",
    "DISTINCT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "IN",
    "EXISTS",
    "ANY",
    "SOME",
    "ALL",
    "AS",
    "ON",
    "USING",
    "VALUES",
    "SET",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "HAVING",
    "BY",
    "INTO",
    "JOIN",
    "OVER",
    "FILTER",
    "CHECK",
    "DEFAULT",
    "RETURN",
    "RETURNS",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "IS",
    "EXCEPT",
    "UNION",
    "INTERSECT",
    "MINUS",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "TOP",
    "WITH",
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE",
    "PRIMARY",
    "FOREIGN",
    "REFERENCES",
    "KEY",
    "CONSTRAINT",
    "CONFLICT",
    "PARTITION",
    "ORDER",
    "GROUP",
    "WINDOW",
    "QUALIFY",
    "BEGIN",
    "END",
    "IF",
    "FOR",
];

/// Classic PL/SQL Developer / river keyword alignment column width (`"SELECT".len() == 6`).
const RIVER_WIDTH: usize = 6;

#[derive(Clone, Debug)]
enum FmtTok {
    Word(String),
    Raw(String), // string literal, quoted ident, comment, parameter, ::
    Op(String),  // single or multi-char SQL operator (>=, <=, <>, !=, ||, ->>, ->, <=>, =, ...)
    Punct(char),
}

impl FmtTok {
    fn is_line_comment(&self) -> bool {
        matches!(self, Self::Raw(r) if r.starts_with("--") || r.starts_with('#'))
    }

    fn is_comment(&self) -> bool {
        matches!(self, Self::Raw(r) if r.starts_with("--") || r.starts_with('#') || r.starts_with("/*"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrevKind {
    Start,
    Operand,
    Operator,
    Keyword,
    OpenParen,
    Comma,
    Dot,
    Semicolon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveClause {
    None,
    With,
    Select,
    From,
    Join,
    On,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Set,
    InsertInto,
    Values,
    MergeInto,
    Using,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParenKind {
    Subquery {
        outer_block_indent: usize,
        outer_clause: ActiveClause,
        outer_in_between: bool,
        outer_list_multiline: bool,
        outer_river_content_col: usize,
        outer_expect_ddl_parens: bool,
    },
    DdlColumns {
        outer_block_indent: usize,
    },
    FunctionOrType,
    Group,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaseCtx {
    multiline: bool,
    base_indent: usize,
    river_col: Option<usize>,
    paren_depth: usize,
}

/// Clean dialect-aware SQL formatter preserving string literals, comments, quoted identifiers,
/// `:params`, and procedural blocks, with configurable beautifier styles.
pub struct SqlFormatter;

impl SqlFormatter {
    /// Format SQL using default options (`Standard` / DataGrip style, 4-space indent, uppercase keywords).
    pub fn format(sql: &str, db_type: DbType) -> String {
        Self::format_with_options(sql, db_type, &SqlFormatOptions::default())
    }

    /// Format SQL with explicit [`SqlFormatOptions`] (`Standard`, `River` / PL/SQL, or `Compact`).
    pub fn format_with_options(sql: &str, db_type: DbType, options: &SqlFormatOptions) -> String {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let tokens = lex(trimmed, db_type);
        // R-10: Return procedural blocks/routines verbatim so formatting never corrupts control flow.
        if is_procedural_script(&tokens) {
            return trimmed.to_string();
        }
        let mut engine = FormatterEngine::new(&tokens, *options);
        engine.run()
    }
}

struct FormatterEngine<'a> {
    tokens: &'a [FmtTok],
    opts: SqlFormatOptions,
    out: String,
    block_indent: usize,
    active_clause: ActiveClause,
    list_multiline: bool,
    /// Column offset (relative to `block_indent`) where list items align in `River` style.
    river_content_col: usize,
    in_between: bool,
    expect_ddl_parens: bool,
    expect_target_paren_space: bool,
    need_space: bool,
    after_line_comment: bool,
    pending_comma_break: Option<PendingCommaBreak>,
    prev_kind: PrevKind,
    prev_word_upper: String,
    paren_stack: Vec<ParenKind>,
    case_stack: Vec<CaseCtx>,
}

#[derive(Clone, Copy, Debug)]
enum PendingCommaBreak {
    Indent(usize),
    River { block_indent: usize, col: usize },
}

impl<'a> FormatterEngine<'a> {
    fn new(tokens: &'a [FmtTok], opts: SqlFormatOptions) -> Self {
        Self {
            tokens,
            opts,
            out: String::with_capacity(tokens.len().saturating_mul(8) + 32),
            block_indent: 0,
            active_clause: ActiveClause::None,
            list_multiline: false,
            river_content_col: RIVER_WIDTH + 1,
            in_between: false,
            expect_ddl_parens: false,
            expect_target_paren_space: false,
            need_space: false,
            after_line_comment: false,
            pending_comma_break: None,
            prev_kind: PrevKind::Start,
            prev_word_upper: String::new(),
            paren_stack: Vec::new(),
            case_stack: Vec::new(),
        }
    }

    fn in_clause_scope(&self) -> bool {
        matches!(
            self.paren_stack.last(),
            None | Some(ParenKind::Subquery { .. })
        )
    }

    fn in_ddl_columns(&self) -> bool {
        matches!(self.paren_stack.last(), Some(ParenKind::DdlColumns { .. }))
    }

    fn push_indent_levels(&mut self, levels: usize) {
        let unit = self.opts.indent.as_str();
        for _ in 0..levels {
            self.out.push_str(unit);
        }
    }

    fn push_spaces(&mut self, count: usize) {
        for _ in 0..count {
            self.out.push(' ');
        }
    }

    fn push_river_prefix(&mut self, block_indent: usize, extra_spaces: usize) {
        self.push_indent_levels(block_indent);
        self.push_spaces(extra_spaces);
    }

    fn ensure_newline(&mut self) {
        if self.out.is_empty() {
            return;
        }
        if !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.after_line_comment = false;
    }

    fn flush_line_comment_indent(&mut self) {
        if self.after_line_comment {
            if let Some(pending) = self.pending_comma_break.take() {
                match pending {
                    PendingCommaBreak::Indent(lvl) => self.push_indent_levels(lvl),
                    PendingCommaBreak::River { block_indent, col } => {
                        self.push_river_prefix(block_indent, col);
                    }
                }
            } else if self.opts.style == SqlFormatStyle::River {
                self.push_river_prefix(self.block_indent, self.river_content_col);
            } else {
                let extra = usize::from(self.list_multiline);
                self.push_indent_levels(self.block_indent + extra);
            }
            self.after_line_comment = false;
            self.need_space = false;
        }
    }

    fn format_keyword_words(&self, start: usize, count: usize) -> String {
        let mut s = String::new();
        for k in 0..count {
            if k > 0 {
                s.push(' ');
            }
            if let Some(FmtTok::Word(w)) = self.tokens.get(start + k) {
                match self.opts.keyword_case {
                    SqlKeywordCase::Upper => s.push_str(&w.to_ascii_uppercase()),
                    SqlKeywordCase::Lower => s.push_str(&w.to_ascii_lowercase()),
                    SqlKeywordCase::Preserve => s.push_str(w),
                }
            }
        }
        s
    }

    fn format_single_keyword(&self, raw: &str) -> String {
        match self.opts.keyword_case {
            SqlKeywordCase::Upper => raw.to_ascii_uppercase(),
            SqlKeywordCase::Lower => raw.to_ascii_lowercase(),
            SqlKeywordCase::Preserve => raw.to_string(),
        }
    }

    fn next_non_comment(&self, mut idx: usize) -> Option<&'a FmtTok> {
        while idx < self.tokens.len() {
            if !self.tokens[idx].is_comment() {
                return Some(&self.tokens[idx]);
            }
            idx += 1;
        }
        None
    }

    fn is_subquery_open(&self, open_idx: usize) -> bool {
        matches!(
            self.next_non_comment(open_idx + 1),
            Some(FmtTok::Word(w))
                if w.eq_ignore_ascii_case("SELECT") || w.eq_ignore_ascii_case("WITH")
        )
    }

    /// Look ahead from `start` (first token after a clause) at the current parenthesis depth
    /// until the next major clause, `;`, unmatched `)`, or EOF to see whether this clause
    /// contains a top-level comma (e.g. multi-column `SELECT a, b` vs single `SELECT *`).
    fn clause_has_top_level_comma(&self, start: usize) -> bool {
        let mut depth: usize = 0;
        let mut j = start;
        while j < self.tokens.len() {
            match &self.tokens[j] {
                FmtTok::Punct('(') => depth += 1,
                FmtTok::Punct(')') => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                FmtTok::Punct(';') if depth == 0 => break,
                FmtTok::Punct(',') if depth == 0 => return true,
                FmtTok::Word(_) if depth == 0 => {
                    if let Some((spec, _)) = match_major_clause(self.tokens, j)
                        && !matches!(
                            spec.kind,
                            ClauseKind::On | ClauseKind::Using | ClauseKind::With
                        )
                    {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        false
    }

    /// Inspect a `CASE ... END` starting at `case_idx` to decide whether it deserves multiline layout.
    fn should_break_case(&self, case_idx: usize) -> bool {
        if self.opts.style == SqlFormatStyle::Compact {
            return false;
        }
        let mut depth_case: usize = 0;
        let mut depth_paren: usize = 0;
        let mut when_count: usize = 0;
        let mut approx_len: usize = 4;
        let mut j = case_idx + 1;
        while j < self.tokens.len() {
            match &self.tokens[j] {
                FmtTok::Punct('(') => {
                    depth_paren += 1;
                    approx_len += 1;
                }
                FmtTok::Punct(')') => {
                    if depth_paren == 0 {
                        break;
                    }
                    depth_paren -= 1;
                    approx_len += 1;
                }
                FmtTok::Punct(';') if depth_paren == 0 => break,
                FmtTok::Word(w) => {
                    approx_len += w.len() + 1;
                    if depth_paren == 0 {
                        if w.eq_ignore_ascii_case("CASE") {
                            depth_case += 1;
                        } else if w.eq_ignore_ascii_case("END") {
                            if depth_case == 0 {
                                break;
                            }
                            depth_case -= 1;
                        } else if depth_case == 0 && w.eq_ignore_ascii_case("WHEN") {
                            when_count += 1;
                        }
                    }
                }
                FmtTok::Raw(r) => approx_len += r.len() + 1,
                FmtTok::Op(o) => approx_len += o.len() + 2,
                FmtTok::Punct(_) => approx_len += 1,
            }
            j += 1;
        }
        when_count >= 2 || approx_len >= 60
    }

    fn current_case_is_multiline(&self) -> Option<CaseCtx> {
        let ctx = *self.case_stack.last()?;
        (ctx.multiline && ctx.paren_depth == self.paren_stack.len()).then_some(ctx)
    }

    fn run(&mut self) -> String {
        let mut i = 0;
        while i < self.tokens.len() {
            // Handle major clauses only when we are at the active query block scope (not inside
            // function calls, `OVER (...)`, `IN (...)`, or `CREATE TABLE (...)`).
            if self.in_clause_scope()
                && let Some((spec, consumed)) = self.try_match_contextual_clause(i)
            {
                self.emit_major_clause(spec, i, consumed);
                i += consumed;
                continue;
            }

            match &self.tokens[i] {
                FmtTok::Word(w) => {
                    let upper = w.to_ascii_uppercase();
                    if self.handle_word(w, &upper, i) {
                        i += 1;
                        continue;
                    }
                }
                FmtTok::Raw(r) => {
                    self.handle_raw(r);
                }
                FmtTok::Op(op) => {
                    self.handle_op(op);
                }
                FmtTok::Punct(',') => {
                    self.handle_comma(i);
                }
                FmtTok::Punct('(') => {
                    self.handle_open_paren(i);
                }
                FmtTok::Punct(')') => {
                    self.handle_close_paren();
                }
                FmtTok::Punct('.') => {
                    self.flush_line_comment_indent();
                    self.out.push('.');
                    self.need_space = false;
                    self.prev_kind = PrevKind::Dot;
                    self.prev_word_upper.clear();
                }
                FmtTok::Punct(';') => {
                    self.pending_comma_break = None;
                    self.after_line_comment = false;
                    self.out.push(';');
                    if i + 1 < self.tokens.len() {
                        self.out.push_str("\n\n");
                    }
                    self.reset_statement_state();
                }
                FmtTok::Punct(ch) => {
                    self.flush_line_comment_indent();
                    self.out.push(*ch);
                    self.need_space = false;
                    self.prev_kind = PrevKind::Operator;
                    self.prev_word_upper.clear();
                }
            }
            i += 1;
        }

        // Preserve leading river padding on line 1 (e.g. `  WITH ...`) while trimming trailing spaces/newlines.
        self.out.trim_end().to_string()
    }

    fn reset_statement_state(&mut self) {
        self.block_indent = 0;
        self.active_clause = ActiveClause::None;
        self.list_multiline = false;
        self.river_content_col = RIVER_WIDTH + 1;
        self.in_between = false;
        self.expect_ddl_parens = false;
        self.expect_target_paren_space = false;
        self.need_space = false;
        self.after_line_comment = false;
        self.pending_comma_break = None;
        self.prev_kind = PrevKind::Semicolon;
        self.prev_word_upper.clear();
        self.paren_stack.clear();
        self.case_stack.clear();
    }

    fn try_match_contextual_clause(&self, idx: usize) -> Option<(ClauseSpec, usize)> {
        let (spec, consumed) = match_major_clause(self.tokens, idx)?;
        match spec.kind {
            // `ON` is only a clause inside JOIN / MERGE USING, never in `CREATE INDEX ... ON` or `ON DELETE`.
            ClauseKind::On => {
                if !matches!(self.active_clause, ActiveClause::Join | ActiveClause::Using) {
                    return None;
                }
            }
            // `USING` is a major clause only for `MERGE INTO ... USING`, not `JOIN ... USING (id)`.
            ClauseKind::Using => {
                if self.active_clause != ActiveClause::MergeInto {
                    return None;
                }
            }
            // `WITH` starts a CTE only at statement / subquery start, not in `TIMESTAMP WITH TIME ZONE`.
            ClauseKind::With => {
                if !matches!(
                    self.prev_kind,
                    PrevKind::Start | PrevKind::Semicolon | PrevKind::OpenParen
                ) {
                    return None;
                }
            }
            // `IS [NOT] DISTINCT FROM` must not split on `FROM`.
            ClauseKind::From => {
                if self.prev_word_upper == "DISTINCT" {
                    return None;
                }
            }
            // MySQL `col = VALUES(col)` inside `ON DUPLICATE KEY UPDATE` is a function, not `VALUES`.
            ClauseKind::Values => {
                if matches!(
                    self.prev_kind,
                    PrevKind::Operator | PrevKind::OpenParen | PrevKind::Comma
                ) {
                    return None;
                }
            }
            // `WHEN MATCHED THEN` only applies to `MERGE`, not inside `CASE`.
            ClauseKind::Other
                if spec.canonical.starts_with("WHEN ") && !self.case_stack.is_empty() =>
            {
                return None;
            }
            _ => {}
        }
        Some((spec, consumed))
    }

    fn emit_major_clause(&mut self, spec: ClauseSpec, start: usize, consumed: usize) {
        self.pending_comma_break = None;
        self.in_between = false;
        self.list_multiline = false;

        let clause_text = self.format_keyword_words(start, consumed);
        let at_doc_start = self.out.is_empty();

        // Compact style keeps `ON` inline on the JOIN line.
        if self.opts.style == SqlFormatStyle::Compact && spec.kind == ClauseKind::On {
            if self.need_space {
                self.out.push(' ');
            }
            self.out.push_str(&clause_text);
            self.need_space = true;
            self.active_clause = ActiveClause::On;
            self.prev_kind = PrevKind::Keyword;
            self.prev_word_upper = "ON".to_string();
            return;
        }

        if !at_doc_start {
            self.ensure_newline();
        } else {
            self.after_line_comment = false;
        }

        match self.opts.style {
            SqlFormatStyle::Standard | SqlFormatStyle::Compact => {
                let extra = match spec.kind {
                    ClauseKind::Join => usize::from(self.opts.indent_joins),
                    ClauseKind::On => {
                        if self.opts.indent_joins {
                            2
                        } else {
                            1
                        }
                    }
                    _ => 0,
                };
                self.push_indent_levels(self.block_indent + extra);
                self.out.push_str(&clause_text);
                self.river_content_col = RIVER_WIDTH + 1;
            }
            SqlFormatStyle::River => {
                let first_word_len = clause_text
                    .split_whitespace()
                    .next()
                    .map_or(clause_text.len(), str::len);
                let pad = RIVER_WIDTH.saturating_sub(first_word_len);
                self.push_river_prefix(self.block_indent, pad);
                self.out.push_str(&clause_text);
                self.river_content_col = match spec.kind {
                    ClauseKind::GroupBy | ClauseKind::OrderBy => pad + clause_text.len() + 1,
                    _ => RIVER_WIDTH + 1,
                };
            }
        }

        self.active_clause = match spec.kind {
            ClauseKind::With => ActiveClause::With,
            ClauseKind::Select => ActiveClause::Select,
            ClauseKind::From => ActiveClause::From,
            ClauseKind::Join => ActiveClause::Join,
            ClauseKind::On => ActiveClause::On,
            ClauseKind::Where => ActiveClause::Where,
            ClauseKind::GroupBy => ActiveClause::GroupBy,
            ClauseKind::Having => ActiveClause::Having,
            ClauseKind::OrderBy => ActiveClause::OrderBy,
            ClauseKind::Set => ActiveClause::Set,
            ClauseKind::InsertInto => ActiveClause::InsertInto,
            ClauseKind::Values => ActiveClause::Values,
            ClauseKind::MergeInto => ActiveClause::MergeInto,
            ClauseKind::Using => ActiveClause::Using,
            ClauseKind::SetOp | ClauseKind::Other => ActiveClause::Other,
        };

        // Decide whether this clause's comma-separated list should span multiple lines.
        let list_clause = matches!(
            spec.kind,
            ClauseKind::Select
                | ClauseKind::From
                | ClauseKind::GroupBy
                | ClauseKind::OrderBy
                | ClauseKind::Set
                | ClauseKind::Values
        );
        if list_clause && self.opts.style != SqlFormatStyle::Compact {
            let allow_break = match spec.kind {
                ClauseKind::Values => true,
                _ => self.opts.break_select_columns,
            };
            if allow_break && self.clause_has_top_level_comma(start + consumed) {
                self.list_multiline = true;
                // In `Standard` style, break right after the clause keyword so all items share
                // the same indented left margin (`SELECT\n    col1,\n    col2`).
                // In `River` style, item 1 starts directly on the clause line at the river column.
                if self.opts.style == SqlFormatStyle::Standard {
                    let next_is_line_comment = self
                        .tokens
                        .get(start + consumed)
                        .is_some_and(FmtTok::is_line_comment);
                    if next_is_line_comment {
                        self.pending_comma_break =
                            Some(PendingCommaBreak::Indent(self.block_indent + 1));
                        self.need_space = true;
                    } else {
                        self.out.push('\n');
                        self.push_indent_levels(self.block_indent + 1);
                        self.need_space = false;
                    }
                    self.prev_kind = PrevKind::Keyword;
                    self.prev_word_upper = spec
                        .canonical
                        .split_whitespace()
                        .last()
                        .unwrap_or("")
                        .to_string();
                    return;
                }
            }
        }

        self.need_space = true;
        self.prev_kind = PrevKind::Keyword;
        self.prev_word_upper = spec
            .canonical
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_string();
    }

    fn handle_word(&mut self, raw: &str, upper: &str, idx: usize) -> bool {
        // Track `CREATE [... ] TABLE <name> (` so DDL column lists break nicely.
        if upper == "TABLE"
            && matches!(
                self.prev_word_upper.as_str(),
                "CREATE" | "TEMP" | "TEMPORARY" | "UNLOGGED" | "GLOBAL" | "REPLACE" | "EXTERNAL"
            )
        {
            self.expect_ddl_parens = true;
        } else if self.expect_ddl_parens && matches!(upper, "AS" | "LIKE") {
            self.expect_ddl_parens = false;
        }

        // `REFERENCES tbl (col)` / `CREATE INDEX idx ON tbl (col)` keep a space before `(`.
        if upper == "REFERENCES"
            || (upper == "ON"
                && !matches!(self.active_clause, ActiveClause::Join | ActiveClause::Using)
                && !self.in_ddl_columns())
        {
            self.expect_target_paren_space = true;
        } else if self.expect_target_paren_space
            && SQL_KEYWORDS.contains(&upper)
            && !matches!(upper, "ONLY" | "USING")
        {
            self.expect_target_paren_space = false;
        }

        // `BETWEEN a AND b`: suppress line-break on the pairing `AND`.
        if upper == "BETWEEN" {
            self.in_between = true;
        }

        // Handle `CASE ... WHEN ... ELSE ... END` multiline formatting.
        if upper == "CASE" {
            self.flush_line_comment_indent();
            if self.need_space {
                self.out.push(' ');
            }
            let kw = self.format_single_keyword(raw);
            self.out.push_str(&kw);
            let multiline = self.should_break_case(idx);
            let (base_indent, river_col) = if self.opts.style == SqlFormatStyle::River {
                (self.block_indent, Some(self.river_content_col))
            } else {
                (self.block_indent + usize::from(self.list_multiline), None)
            };
            self.case_stack.push(CaseCtx {
                multiline,
                base_indent,
                river_col,
                paren_depth: self.paren_stack.len(),
            });
            self.need_space = true;
            self.prev_kind = PrevKind::Keyword;
            self.prev_word_upper = upper.to_string();
            return true;
        }

        if matches!(upper, "WHEN" | "ELSE")
            && let Some(case_ctx) = self.current_case_is_multiline()
        {
            self.ensure_newline();
            if let Some(rcol) = case_ctx.river_col {
                self.push_river_prefix(case_ctx.base_indent, rcol + self.opts.indent.width());
            } else {
                self.push_indent_levels(case_ctx.base_indent + 1);
            }
            let kw = self.format_single_keyword(raw);
            self.out.push_str(&kw);
            self.need_space = true;
            self.prev_kind = PrevKind::Keyword;
            self.prev_word_upper = upper.to_string();
            return true;
        }

        if upper == "END" && !self.case_stack.is_empty() {
            let popped = self.case_stack.pop().unwrap();
            if popped.multiline && popped.paren_depth == self.paren_stack.len() {
                self.ensure_newline();
                if let Some(rcol) = popped.river_col {
                    self.push_river_prefix(popped.base_indent, rcol);
                } else {
                    self.push_indent_levels(popped.base_indent);
                }
            } else {
                self.flush_line_comment_indent();
                if self.need_space {
                    self.out.push(' ');
                }
            }
            let kw = self.format_single_keyword(raw);
            self.out.push_str(&kw);
            self.need_space = true;
            self.prev_kind = PrevKind::Operand;
            self.prev_word_upper = upper.to_string();
            return true;
        }

        // Boolean connectors `AND` / `OR` inside `WHERE`, `HAVING`, `ON` at active block scope.
        if matches!(upper, "AND" | "OR") {
            if upper == "AND" && self.in_between {
                self.in_between = false;
            } else if self.in_clause_scope()
                && self.opts.style != SqlFormatStyle::Compact
                && self.current_case_is_multiline().is_none()
                && matches!(
                    self.active_clause,
                    ActiveClause::Where | ActiveClause::Having | ActiveClause::On
                )
            {
                let kw = self.format_single_keyword(raw);
                self.ensure_newline();
                match self.opts.style {
                    SqlFormatStyle::Standard => {
                        let extra = match self.active_clause {
                            ActiveClause::On if self.opts.indent_joins => 2,
                            _ => 1,
                        };
                        self.push_indent_levels(self.block_indent + extra);
                        self.out.push_str(&kw);
                    }
                    SqlFormatStyle::River => {
                        let pad = RIVER_WIDTH.saturating_sub(kw.len());
                        self.push_river_prefix(self.block_indent, pad);
                        self.out.push_str(&kw);
                    }
                    SqlFormatStyle::Compact => unreachable!(),
                }
                self.need_space = true;
                self.prev_kind = PrevKind::Keyword;
                self.prev_word_upper = upper.to_string();
                return true;
            }
        }

        // Standard word emission (keyword vs identifier/number).
        self.flush_line_comment_indent();
        if self.need_space {
            self.out.push(' ');
        }
        let is_kw = SQL_KEYWORDS.contains(&upper);
        if is_kw {
            let kw = self.format_single_keyword(raw);
            self.out.push_str(&kw);
            self.prev_kind = if matches!(upper, "NULL" | "TRUE" | "FALSE") {
                PrevKind::Operand
            } else {
                PrevKind::Keyword
            };
        } else {
            self.out.push_str(raw);
            self.prev_kind = PrevKind::Operand;
        }
        self.need_space = true;
        self.prev_word_upper = upper.to_string();
        true
    }

    fn handle_raw(&mut self, r: &str) {
        let is_cast = r == "::";
        let is_line_comment = r.starts_with("--") || r.starts_with('#');
        let is_block_comment = r.starts_with("/*");

        if !is_line_comment {
            self.flush_line_comment_indent();
        }
        if self.need_space && !is_cast {
            self.out.push(' ');
        }
        self.out.push_str(r);
        if is_line_comment {
            self.out.push('\n');
            self.after_line_comment = true;
            self.need_space = false;
        } else if is_block_comment {
            self.need_space = true;
        } else {
            self.need_space = !is_cast;
            self.prev_kind = if is_cast {
                PrevKind::Operator
            } else {
                PrevKind::Operand
            };
            self.prev_word_upper.clear();
        }
    }

    fn handle_op(&mut self, op: &str) {
        self.flush_line_comment_indent();
        // Unary `+` / `-` attaches directly to its operand (`-1`, `WHERE x = -5`, `(-10)`).
        let is_unary = matches!(op, "-" | "+") && !matches!(self.prev_kind, PrevKind::Operand);
        if self.need_space {
            self.out.push(' ');
        }
        self.out.push_str(op);
        self.need_space = !is_unary;
        self.prev_kind = if op == "*" && matches!(self.prev_kind, PrevKind::Dot | PrevKind::OpenParen)
        {
            PrevKind::Operand
        } else {
            PrevKind::Operator
        };
        self.prev_word_upper.clear();
    }

    fn handle_comma(&mut self, idx: usize) {
        let next_is_line_comment = self
            .tokens
            .get(idx + 1)
            .is_some_and(FmtTok::is_line_comment);

        // 1. Inside `CREATE TABLE (...)` DDL column list
        if self.in_ddl_columns() {
            match self.opts.comma_position {
                SqlCommaPosition::Trailing => {
                    self.out.push(',');
                    if next_is_line_comment {
                        self.pending_comma_break = Some(PendingCommaBreak::Indent(self.block_indent));
                        self.need_space = true;
                    } else {
                        self.out.push('\n');
                        self.push_indent_levels(self.block_indent);
                        self.need_space = false;
                    }
                }
                SqlCommaPosition::Leading => {
                    self.ensure_newline();
                    self.push_indent_levels(self.block_indent);
                    self.out.push_str(", ");
                    self.need_space = false;
                }
            }
            self.prev_kind = PrevKind::Comma;
            self.prev_word_upper.clear();
            return;
        }

        // 2. Between CTE definitions in `WITH cte1 AS (...), cte2 AS (...)`
        if self.in_clause_scope() && self.active_clause == ActiveClause::With {
            match self.opts.comma_position {
                SqlCommaPosition::Trailing => {
                    self.out.push(',');
                    if next_is_line_comment {
                        self.pending_comma_break = Some(PendingCommaBreak::Indent(self.block_indent));
                        self.need_space = true;
                    } else {
                        self.out.push('\n');
                        if self.opts.style == SqlFormatStyle::River {
                            self.push_river_prefix(self.block_indent, RIVER_WIDTH + 1);
                        } else {
                            self.push_indent_levels(self.block_indent);
                        }
                        self.need_space = false;
                    }
                }
                SqlCommaPosition::Leading => {
                    self.ensure_newline();
                    if self.opts.style == SqlFormatStyle::River {
                        self.push_river_prefix(
                            self.block_indent,
                            (RIVER_WIDTH + 1).saturating_sub(2),
                        );
                    } else {
                        self.push_indent_levels(self.block_indent);
                    }
                    self.out.push_str(", ");
                    self.need_space = false;
                }
            }
            self.prev_kind = PrevKind::Comma;
            self.prev_word_upper.clear();
            return;
        }

        // 3. Multi-item clause list (`SELECT`, `FROM`, `GROUP BY`, `ORDER BY`, `SET`, `VALUES`)
        if self.in_clause_scope() && self.list_multiline {
            match (self.opts.style, self.opts.comma_position) {
                (SqlFormatStyle::Standard, SqlCommaPosition::Trailing) => {
                    self.out.push(',');
                    if next_is_line_comment {
                        self.pending_comma_break =
                            Some(PendingCommaBreak::Indent(self.block_indent + 1));
                        self.need_space = true;
                    } else {
                        self.out.push('\n');
                        self.push_indent_levels(self.block_indent + 1);
                        self.need_space = false;
                    }
                }
                (SqlFormatStyle::Standard, SqlCommaPosition::Leading) => {
                    self.ensure_newline();
                    self.push_indent_levels(self.block_indent + 1);
                    self.out.push_str(", ");
                    self.need_space = false;
                }
                (SqlFormatStyle::River, SqlCommaPosition::Trailing) => {
                    self.out.push(',');
                    if next_is_line_comment {
                        self.pending_comma_break = Some(PendingCommaBreak::River {
                            block_indent: self.block_indent,
                            col: self.river_content_col,
                        });
                        self.need_space = true;
                    } else {
                        self.out.push('\n');
                        self.push_river_prefix(self.block_indent, self.river_content_col);
                        self.need_space = false;
                    }
                }
                (SqlFormatStyle::River, SqlCommaPosition::Leading) => {
                    self.ensure_newline();
                    self.push_river_prefix(
                        self.block_indent,
                        self.river_content_col.saturating_sub(2),
                    );
                    self.out.push_str(", ");
                    self.need_space = false;
                }
                (SqlFormatStyle::Compact, _) => {
                    self.out.push(',');
                    self.need_space = true;
                }
            }
            self.prev_kind = PrevKind::Comma;
            self.prev_word_upper.clear();
            return;
        }

        // 4. Default inline comma (function args, `IN (1, 2, 3)`, compact mode)
        self.flush_line_comment_indent();
        self.out.push(',');
        self.need_space = true;
        self.prev_kind = PrevKind::Comma;
        self.prev_word_upper.clear();
    }

    fn handle_open_paren(&mut self, idx: usize) {
        self.flush_line_comment_indent();

        // 1. Subquery `(SELECT ...)` / `(WITH ...)`
        if self.is_subquery_open(idx) {
            if self.need_space && !self.out.ends_with('(') {
                self.out.push(' ');
            }
            self.out.push('(');
            self.paren_stack.push(ParenKind::Subquery {
                outer_block_indent: self.block_indent,
                outer_clause: self.active_clause,
                outer_in_between: self.in_between,
                outer_list_multiline: self.list_multiline,
                outer_river_content_col: self.river_content_col,
                outer_expect_ddl_parens: self.expect_ddl_parens,
            });
            self.block_indent += 1;
            self.active_clause = ActiveClause::None;
            self.in_between = false;
            self.list_multiline = false;
            self.river_content_col = RIVER_WIDTH + 1;
            self.expect_ddl_parens = false;
            self.need_space = false;
            self.prev_kind = PrevKind::OpenParen;
            self.prev_word_upper.clear();
            return;
        }

        // 2. `CREATE TABLE <name> (...)`
        if self.expect_ddl_parens && self.paren_stack.is_empty() {
            if self.need_space && !self.out.ends_with('(') {
                self.out.push(' ');
            }
            self.out.push_str("(\n");
            let outer = self.block_indent;
            self.block_indent += 1;
            self.push_indent_levels(self.block_indent);
            self.paren_stack.push(ParenKind::DdlColumns {
                outer_block_indent: outer,
            });
            self.expect_ddl_parens = false;
            self.need_space = false;
            self.prev_kind = PrevKind::OpenParen;
            self.prev_word_upper.clear();
            return;
        }

        // 3. Function call / parameterized data type (`COUNT(*)`, `NVL(a, 0)`, `VARCHAR2(64)`):
        //    no space before `(`, suppresses major-clause splitting inside parens.
        let is_insert_col_list =
            self.active_clause == ActiveClause::InsertInto && self.paren_stack.is_empty();
        let force_space = is_insert_col_list || self.expect_target_paren_space;
        self.expect_target_paren_space = false;
        let is_func_or_type = !force_space
            && !self.prev_word_upper.is_empty()
            && !SPACE_BEFORE_PAREN_KEYWORDS.contains(&self.prev_word_upper.as_str());

        if is_func_or_type {
            self.out.push('(');
            self.paren_stack.push(ParenKind::FunctionOrType);
        } else {
            if self.need_space && !self.out.ends_with('(') {
                self.out.push(' ');
            }
            self.out.push('(');
            self.paren_stack.push(ParenKind::Group);
        }

        self.need_space = false;
        self.prev_kind = PrevKind::OpenParen;
        self.prev_word_upper.clear();
    }

    fn handle_close_paren(&mut self) {
        self.pending_comma_break = None;
        match self.paren_stack.pop() {
            Some(ParenKind::Subquery {
                outer_block_indent,
                outer_clause,
                outer_in_between,
                outer_list_multiline,
                outer_river_content_col,
                outer_expect_ddl_parens,
            }) => {
                self.block_indent = outer_block_indent;
                self.active_clause = outer_clause;
                self.in_between = outer_in_between;
                self.list_multiline = outer_list_multiline;
                self.river_content_col = outer_river_content_col;
                self.expect_ddl_parens = outer_expect_ddl_parens;
                self.ensure_newline();
                if self.opts.style == SqlFormatStyle::River && self.block_indent > 0 {
                    self.push_indent_levels(self.block_indent);
                } else {
                    let extra = usize::from(
                        self.opts.style == SqlFormatStyle::Standard
                            && self.list_multiline
                            && self.active_clause != ActiveClause::With,
                    );
                    self.push_indent_levels(self.block_indent + extra);
                }
                self.out.push(')');
            }
            Some(ParenKind::DdlColumns { outer_block_indent }) => {
                self.block_indent = outer_block_indent;
                self.ensure_newline();
                self.push_indent_levels(self.block_indent);
                self.out.push(')');
            }
            Some(ParenKind::FunctionOrType | ParenKind::Group) | None => {
                self.flush_line_comment_indent();
                self.out.push(')');
            }
        }
        self.need_space = true;
        self.prev_kind = PrevKind::Operand;
        self.prev_word_upper.clear();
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

fn match_major_clause(tokens: &[FmtTok], start: usize) -> Option<(ClauseSpec, usize)> {
    // Try longest match first (up to 4 words: `ON DUPLICATE KEY UPDATE`, `WHEN NOT MATCHED THEN`, ...).
    let mut words = Vec::with_capacity(4);
    for k in 0..4 {
        match tokens.get(start + k) {
            Some(FmtTok::Word(w)) => words.push(w.to_ascii_uppercase()),
            _ => break,
        }
    }
    for n in (1..=words.len()).rev() {
        let joined = words[..n].join(" ");
        if let Some(&spec) = MAJOR_CLAUSES.iter().find(|c| c.canonical == joined) {
            return Some((spec, n));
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
    use zql_core::SqlIndentStyle;

    #[test]
    fn formats_select_preserving_strings_and_params_in_standard_datagrip_style() {
        let formatted = SqlFormatter::format(
            "select u.id, u.name from users u left join orders o on o.user_id = u.id where u.status = 'from where' and u.id = :user_id order by u.id desc",
            DbType::PostgreSql,
        );
        assert_eq!(
            formatted,
            "\
SELECT
    u.id,
    u.name
FROM users u
    LEFT JOIN orders o
        ON o.user_id = u.id
WHERE u.status = 'from where'
    AND u.id = :user_id
ORDER BY u.id DESC"
        );
    }

    #[test]
    fn formats_datagrip_vs_plsql_river_vs_compact_styles() {
        let raw = "select * from bill_type a inner join BILL_TYPE_PLUGIN b on a.PK_BILL = b.PK_BILL where a.dr = 0 and b.enable_state = 2";

        let datagrip = SqlFormatter::format_with_options(
            raw,
            DbType::OceanBaseOracle,
            &SqlFormatOptions::datagrip(),
        );
        assert_eq!(
            datagrip,
            "\
SELECT *
FROM bill_type a
    INNER JOIN BILL_TYPE_PLUGIN b
        ON a.PK_BILL = b.PK_BILL
WHERE a.dr = 0
    AND b.enable_state = 2"
        );

        let river = SqlFormatter::format_with_options(
            raw,
            DbType::OceanBaseOracle,
            &SqlFormatOptions::plsql_river(),
        );
        assert_eq!(
            river,
            "\
SELECT *
  FROM bill_type a
 INNER JOIN BILL_TYPE_PLUGIN b
    ON a.PK_BILL = b.PK_BILL
 WHERE a.dr = 0
   AND b.enable_state = 2"
        );

        let compact = SqlFormatter::format_with_options(
            raw,
            DbType::OceanBaseOracle,
            &SqlFormatOptions::compact(),
        );
        assert_eq!(
            compact,
            "\
SELECT *
FROM bill_type a
  INNER JOIN BILL_TYPE_PLUGIN b ON a.PK_BILL = b.PK_BILL
WHERE a.dr = 0 AND b.enable_state = 2"
        );
    }

    #[test]
    fn formats_river_multi_column_leading_and_trailing_commas() {
        let raw = "select a.pk_bill, a.bill_code, count(b.id) as cnt from bill_type a inner join bill_type_plugin b on a.pk_bill = b.pk_bill and b.dr = 0 group by a.pk_bill, a.bill_code order by a.bill_code desc";

        let trailing = SqlFormatter::format_with_options(
            raw,
            DbType::Oracle,
            &SqlFormatOptions::plsql_river(),
        );
        assert_eq!(
            trailing,
            "\
SELECT a.pk_bill,
       a.bill_code,
       COUNT(b.id) AS cnt
  FROM bill_type a
 INNER JOIN bill_type_plugin b
    ON a.pk_bill = b.pk_bill
   AND b.dr = 0
 GROUP BY a.pk_bill,
          a.bill_code
 ORDER BY a.bill_code DESC"
        );

        let leading_opts = SqlFormatOptions {
            comma_position: SqlCommaPosition::Leading,
            ..SqlFormatOptions::plsql_river()
        };
        let leading = SqlFormatter::format_with_options(raw, DbType::Oracle, &leading_opts);
        assert_eq!(
            leading,
            "\
SELECT a.pk_bill
     , a.bill_code
     , COUNT(b.id) AS cnt
  FROM bill_type a
 INNER JOIN bill_type_plugin b
    ON a.pk_bill = b.pk_bill
   AND b.dr = 0
 GROUP BY a.pk_bill
        , a.bill_code
 ORDER BY a.bill_code DESC"
        );
    }

    #[test]
    fn formats_keyword_case_indent_options_and_join_toggle() {
        let raw = "Select a.id, a.name From users a Inner Join orders b On a.id = b.user_id Where a.score = -1";

        let lower_2sp = SqlFormatOptions {
            style: SqlFormatStyle::Standard,
            indent: SqlIndentStyle::Spaces2,
            keyword_case: SqlKeywordCase::Lower,
            comma_position: SqlCommaPosition::Leading,
            indent_joins: false,
            break_select_columns: true,
        };
        assert_eq!(
            SqlFormatter::format_with_options(raw, DbType::PostgreSql, &lower_2sp),
            "\
select
  a.id
  , a.name
from users a
inner join orders b
  on a.id = b.user_id
where a.score = -1"
        );

        let preserve = SqlFormatOptions {
            keyword_case: SqlKeywordCase::Preserve,
            indent: SqlIndentStyle::Tab,
            break_select_columns: false,
            ..SqlFormatOptions::default()
        };
        assert_eq!(
            SqlFormatter::format_with_options(raw, DbType::PostgreSql, &preserve),
            "Select a.id, a.name\nFrom users a\n\tInner Join orders b\n\t\tOn a.id = b.user_id\nWhere a.score = -1"
        );
    }

    #[test]
    fn formats_functions_subqueries_ctes_between_window_case_and_ddl_cleanly() {
        // Functions, types, EXTRACT, OVER, BETWEEN stay clean without bogus spaces or bad splits
        let fn_sql = "select count(*), nvl(a.amt, 0), extract(year from a.created_at), row_number() over (partition by a.org_id order by a.id desc) as rn from bills a where a.created_at between '2026-01-01' and '2026-12-31' and a.code in ('A', 'B') and a.delta = -5";
        let fn_fmt = SqlFormatter::format(fn_sql, DbType::Oracle);
        assert!(fn_fmt.contains("COUNT(*)"), "got:\n{fn_fmt}");
        assert!(fn_fmt.contains("nvl(a.amt, 0)"), "got:\n{fn_fmt}");
        assert!(
            fn_fmt.contains("extract(year FROM a.created_at)"),
            "got:\n{fn_fmt}"
        );
        assert!(
            fn_fmt.contains("row_number() OVER (PARTITION BY a.org_id ORDER BY a.id DESC) AS rn"),
            "got:\n{fn_fmt}"
        );
        assert!(
            fn_fmt.contains("WHERE a.created_at BETWEEN '2026-01-01' AND '2026-12-31'\n    AND a.code IN ('A', 'B')\n    AND a.delta = -5"),
            "got:\n{fn_fmt}"
        );

        // CTE + Subquery indentation
        let cte_sql = "with active_users as (select id, name from users where active = 1 and deleted = 0) select u.id, u.name from active_users u where u.id in (select user_id from orders where total > 100)";
        let cte_fmt = SqlFormatter::format(cte_sql, DbType::PostgreSql);
        assert_eq!(
            cte_fmt,
            "\
WITH active_users AS (
    SELECT
        id,
        name
    FROM users
    WHERE active = 1
        AND deleted = 0
)
SELECT
    u.id,
    u.name
FROM active_users u
WHERE u.id IN (
    SELECT user_id
    FROM orders
    WHERE total > 100
)"
        );

        // Multi-branch CASE formatting
        let case_sql = "select case when status = 1 then 'Active' when status = 2 then 'Pending' else 'Other' end as state from t";
        let case_fmt = SqlFormatter::format(case_sql, DbType::PostgreSql);
        assert_eq!(
            case_fmt,
            "\
SELECT CASE
    WHEN status = 1 THEN 'Active'
    WHEN status = 2 THEN 'Pending'
    ELSE 'Other'
END AS state
FROM t"
        );

        // CREATE TABLE DDL column formatting & ON DELETE CASCADE preserved inline
        let ddl_sql = "create table orders (id bigint primary key, user_id bigint references users (id) on delete cascade, code varchar2(64) not null)";
        let ddl_fmt = SqlFormatter::format(ddl_sql, DbType::Oracle);
        assert_eq!(
            ddl_fmt,
            "\
CREATE TABLE orders (
    id bigint PRIMARY KEY,
    user_id bigint REFERENCES users (id) ON DELETE CASCADE,
    code varchar2(64) NOT NULL
)"
        );

        // River style CTE + CASE + multi-row INSERT VALUES
        let river_case = SqlFormatter::format_with_options(
            "select a.id, case when a.dr = 0 then 'Active' when a.dr = 1 then 'Deleted' else 'Other' end as st from bills a where a.dr = 0",
            DbType::Oracle,
            &SqlFormatOptions::plsql_river(),
        );
        assert_eq!(
            river_case,
            "\
SELECT a.id,
       CASE
           WHEN a.dr = 0 THEN 'Active'
           WHEN a.dr = 1 THEN 'Deleted'
           ELSE 'Other'
       END AS st
  FROM bills a
 WHERE a.dr = 0"
        );

        let multi_insert = SqlFormatter::format(
            "insert into users (id, name) values (1, 'Alice'), (2, 'Bob')",
            DbType::PostgreSql,
        );
        assert_eq!(
            multi_insert,
            "\
INSERT INTO users (id, name)
VALUES
    (1, 'Alice'),
    (2, 'Bob')"
        );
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
