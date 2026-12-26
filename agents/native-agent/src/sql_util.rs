//! Shared pure-Rust SQL identifier validation, lexical placeholder rewriting,
//! bounded C-string extraction, and host:port formatting utilities.

use crate::i18n::{self, Locale};
use crate::protocol::{CellValue, RpcError, RpcResult};

/// Placeholder syntax style for `?` rewriting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceholderStyle {
    /// Oracle OCI positional bind syntax (`:1`, `:2`, ...).
    OciColon,
    /// PostgreSQL / H2 PG-wire positional bind syntax (`$1`, `$2`, ...).
    PgDollar,
}

/// Format and validate a qualified stored routine name (`[schema.][package.]routine`).
///
/// Splits dot-separated segments in a quote-aware manner, rejects control characters,
/// unbalanced quotes, SQL comment/statement delimiters, and wraps every segment in
/// strictly escaped double quotes.
pub fn format_qualified_routine_name(
    schema_name: Option<&str>,
    routine_name: &str,
    locale: Locale,
) -> RpcResult<String> {
    if routine_name.trim().is_empty() {
        return Err(RpcError::bad_request(i18n::empty_routine_name(locale)));
    }
    let routine_segments = parse_identifier_segments(routine_name, 3, locale)?;
    let mut all_segments = Vec::with_capacity(3);
    if let Some(schema) = schema_name.map(str::trim).filter(|s| !s.is_empty()) {
        let schema_segments = parse_identifier_segments(schema, 1, locale)?;
        let schema_seg = &schema_segments[0];
        if routine_segments.len() >= 2 && routine_segments[0].eq_ignore_ascii_case(schema_seg) {
            all_segments.extend(routine_segments);
        } else {
            all_segments.push(schema_seg.clone());
            all_segments.extend(routine_segments);
        }
    } else {
        all_segments.extend(routine_segments);
    }

    if all_segments.is_empty() || all_segments.len() > 3 {
        return Err(RpcError::bad_request(i18n::invalid_routine_name(
            locale,
            "expected 1..3 identifier segments",
        )));
    }

    Ok(all_segments
        .into_iter()
        .map(|seg| quote_double_ident(&seg))
        .collect::<Vec<_>>()
        .join("."))
}

/// Escape and wrap a single SQL identifier in double quotes (`"` -> `""`).
pub fn quote_double_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

/// Escape and wrap a string as a standard SQL single-quoted literal (`'` -> `''`),
/// rejecting embedded NUL bytes.
pub fn quote_sql_literal(value: &str) -> RpcResult<String> {
    if value.contains('\0') {
        return Err(RpcError::bad_request(
            "SQL string literal must not contain NUL bytes",
        ));
    }
    Ok(format!("'{}'", value.replace('\'', "''")))
}

/// Format a typed [`CellValue`] as a safe SQL literal for fallback text-protocol execution
/// (used only when H2 PG Server rejects binary output format on prepared queries).
///
/// Negative numbers are parenthesized (e.g. `(-1)`, `(-1.5)`) so unary minus expressions like
/// `-$1` expand to `-(-1)` rather than `--1` (which SQL lexers interpret as a line comment).
pub fn format_cell_as_sql_literal(cell: &CellValue) -> RpcResult<String> {
    match cell {
        CellValue::Null => Ok("NULL".to_string()),
        CellValue::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.to_string()),
        CellValue::Int(n) => {
            if *n < 0 {
                Ok(format!("({n})"))
            } else {
                Ok(n.to_string())
            }
        }
        CellValue::Float(f) => {
            if f.is_finite() {
                if f.is_sign_negative() {
                    Ok(format!("({f:?})"))
                } else {
                    Ok(format!("{f:?}"))
                }
            } else {
                quote_sql_literal(&f.to_string())
            }
        }
        CellValue::String(s) => quote_sql_literal(s),
    }
}

/// Lexically-aware `$1`, `$2`, ... parameter inliner for PostgreSQL/H2 Simple Query fallback.
///
/// Skips PostgreSQL `E'...'`/`e'...'` escaped literals, standard single-quoted literals,
/// double-quoted identifiers, line/block comments, and dollar-quoted strings (`$$...$$`,
/// `$tag$...$tag$`), and rejects out-of-range indices or string parameters containing NUL bytes.
pub fn inline_pg_dollar_params(sql: &str, params: &[CellValue]) -> RpcResult<String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + params.len() * 8);
    let mut i = 0usize;

    while i < len {
        // Line comment: -- ... \n
        if bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Block comment: /* ... */
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // PostgreSQL / H2 C-style escaped string literal: E'...' / e'...' (handles \' \\ '')
        if matches!(bytes[i], b'e' | b'E')
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && !is_ident_char_before(bytes, i)
        {
            let start = i;
            i = scan_pg_escaped_string(bytes, i);
            out.push_str(&sql[start..i]);
            continue;
        }

        // Single-quoted string literal
        if bytes[i] == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Double-quoted identifier
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    i += 1;
                    if i < len && bytes[i] == b'"' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Dollar-quoted string: $$...$$ or $tag$...$tag$
        if bytes[i] == b'$'
            && let Some(tag_end) = find_dollar_quote_tag_end(bytes, i)
        {
            let start = i;
            let tag = &sql[i..=tag_end];
            i = tag_end + 1;
            if let Some(rel_close) = sql[i..].find(tag) {
                i += rel_close + tag.len();
            } else {
                i = len;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Positional parameter `$1`, `$2`, ...
        if bytes[i] == b'$'
            && !is_ident_char_before(bytes, i)
            && i + 1 < len
            && bytes[i + 1].is_ascii_digit()
        {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let next_is_ident = j < len
                && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_' || bytes[j] == b'$');
            if !next_is_ident {
                let idx = sql[i + 1..j].parse::<usize>().map_err(|_| {
                    RpcError::bad_request(format!("invalid parameter placeholder {}", &sql[i..j]))
                })?;
                if idx == 0 || idx > params.len() {
                    return Err(RpcError::bad_request(format!(
                        "parameter placeholder ${idx} out of range (provided {} parameters)",
                        params.len()
                    )));
                }
                out.push_str(&format_cell_as_sql_literal(&params[idx - 1])?);
                i = j;
                continue;
            }
        }

        let ch = sql[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    Ok(out)
}

/// Parse an input namespace name (possibly wrapped in double quotes) into ordered SQL candidates.
///
/// For uppercase-folding dialects (Oracle, DM8, H2), unquoted mixed/lowercase names produce
/// `[UPPER, exact]` so standard uppercase schemas match first while explicitly created lowercase
/// schemas still work on fallback; explicitly double-quoted names preserve exact casing only.
pub fn namespace_candidates(namespace: &str, uppercase_fold: bool) -> Vec<String> {
    let trimmed = namespace.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let explicitly_quoted =
        trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"');
    let target = if explicitly_quoted {
        trimmed[1..trimmed.len() - 1].replace("\"\"", "\"")
    } else {
        trimmed.to_string()
    };
    if target.is_empty() {
        return Vec::new();
    }
    if explicitly_quoted || !uppercase_fold {
        return vec![target];
    }
    let upper = target.to_ascii_uppercase();
    if upper == target {
        vec![upper]
    } else {
        vec![upper, target]
    }
}

fn parse_identifier_segments(
    raw: &str,
    max_segments: usize,
    locale: Locale,
) -> RpcResult<Vec<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RpcError::bad_request(i18n::invalid_routine_name(
            locale,
            "empty identifier",
        )));
    }
    if trimmed.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err(RpcError::bad_request(i18n::invalid_routine_name(
            locale,
            "control characters are forbidden",
        )));
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let n = chars.len();
    let mut idx = 0usize;
    let mut segments = Vec::new();

    while idx < n {
        while idx < n && chars[idx].is_whitespace() {
            idx += 1;
        }
        if idx >= n {
            return Err(RpcError::bad_request(i18n::invalid_routine_name(
                locale,
                "trailing separator",
            )));
        }

        let (seg, quoted) = if chars[idx] == '"' {
            idx += 1;
            let mut buf = String::new();
            let mut closed = false;
            while idx < n {
                let c = chars[idx];
                idx += 1;
                if c == '"' {
                    if idx < n && chars[idx] == '"' {
                        buf.push('"');
                        idx += 1;
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    buf.push(c);
                }
            }
            if !closed {
                return Err(RpcError::bad_request(i18n::invalid_routine_name(
                    locale,
                    "unclosed double quote",
                )));
            }
            while idx < n && chars[idx].is_whitespace() {
                idx += 1;
            }
            if idx < n {
                if chars[idx] != '.' {
                    return Err(RpcError::bad_request(i18n::invalid_routine_name(
                        locale,
                        "unexpected trailing token",
                    )));
                }
                idx += 1;
                if idx >= n {
                    return Err(RpcError::bad_request(i18n::invalid_routine_name(
                        locale,
                        "trailing dot",
                    )));
                }
            }
            (buf, true)
        } else {
            let start = idx;
            while idx < n && chars[idx] != '.' {
                if chars[idx] == '"' {
                    return Err(RpcError::bad_request(i18n::invalid_routine_name(
                        locale,
                        "unpaired double quote",
                    )));
                }
                idx += 1;
            }
            let part: String = chars[start..idx].iter().collect();
            let seg = part.trim().to_string();
            if idx < n {
                idx += 1;
                if idx >= n {
                    return Err(RpcError::bad_request(i18n::invalid_routine_name(
                        locale,
                        "trailing dot",
                    )));
                }
            }
            (seg, false)
        };

        if seg.is_empty() {
            return Err(RpcError::bad_request(i18n::invalid_routine_name(
                locale,
                "empty identifier segment",
            )));
        }
        validate_identifier_segment(&seg, quoted, locale)?;
        segments.push(seg);
        if segments.len() > max_segments {
            return Err(RpcError::bad_request(i18n::invalid_routine_name(
                locale,
                "too many identifier segments",
            )));
        }
    }

    Ok(segments)
}

fn validate_identifier_segment(seg: &str, quoted: bool, locale: Locale) -> RpcResult<()> {
    if seg.contains(';')
        || seg.contains("--")
        || seg.contains("/*")
        || seg.contains("*/")
        || seg.contains('{')
        || seg.contains('}')
    {
        return Err(RpcError::bad_request(i18n::invalid_routine_name(
            locale,
            "forbidden SQL delimiter",
        )));
    }
    if !quoted {
        for ch in seg.chars() {
            if ch.is_whitespace() || matches!(ch, '\'' | '(' | ')' | '?' | '=' | ',') {
                return Err(RpcError::bad_request(i18n::invalid_routine_name(
                    locale,
                    &format!("illegal unquoted character '{ch}'"),
                )));
            }
        }
    }
    Ok(())
}

/// Lexically-aware `?` placeholder rewriter.
///
/// Rewrites unquoted `?` placeholders to `:1, :2, ...` (`OciColon`) or `$1, $2, ...` (`PgDollar`)
/// while skipping:
/// - single-quoted literals (`'...'` with `''` escape)
/// - double-quoted identifiers (`"..."` with `""` escape)
/// - line comments (`-- ...\n`)
/// - block comments (`/* ... */`)
/// - PostgreSQL dollar-quoted strings (`$$...$$` / `$tag$...$tag$`) when `style == PgDollar`
/// - Oracle alternative quote literals (`q'[...]'`, `Q'(...)'`, etc.) when `oracle_q_quotes == true`
pub fn rewrite_qmark_placeholders(
    sql: &str,
    style: PlaceholderStyle,
    oracle_q_quotes: bool,
) -> String {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 16);
    let mut i = 0usize;
    let mut bind_idx = 1usize;

    while i < len {
        // Line comment: -- ... \n
        if bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Block comment: /* ... */
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Oracle alternative quoting: q'<delim>...<matching_delim>'
        if oracle_q_quotes
            && matches!(bytes[i], b'q' | b'Q')
            && i + 2 < len
            && bytes[i + 1] == b'\''
            && !is_ident_char_before(bytes, i)
        {
            let start = i;
            let open_delim = bytes[i + 2];
            let close_delim = matching_oracle_q_delim(open_delim);
            i += 3;
            while i < len {
                if bytes[i] == close_delim && i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // PostgreSQL / H2 C-style escaped string literal: E'...' / e'...' (handles \' \\ '')
        if style == PlaceholderStyle::PgDollar
            && matches!(bytes[i], b'e' | b'E')
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && !is_ident_char_before(bytes, i)
        {
            let start = i;
            i = scan_pg_escaped_string(bytes, i);
            out.push_str(&sql[start..i]);
            continue;
        }

        // Single-quoted string literal: '...' (with '' escape)
        if bytes[i] == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Double-quoted identifier: "..." (with "" escape)
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    i += 1;
                    if i < len && bytes[i] == b'"' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // PostgreSQL dollar-quoted string: $$...$$ or $tag$...$tag$
        if style == PlaceholderStyle::PgDollar
            && bytes[i] == b'$'
            && let Some(tag_end) = find_dollar_quote_tag_end(bytes, i)
        {
            let start = i;
            let tag = &sql[i..=tag_end];
            i = tag_end + 1;
            if let Some(rel_close) = sql[i..].find(tag) {
                i += rel_close + tag.len();
            } else {
                i = len;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Unquoted `?` placeholder
        if bytes[i] == b'?' {
            match style {
                PlaceholderStyle::OciColon => {
                    out.push(':');
                    out.push_str(&bind_idx.to_string());
                }
                PlaceholderStyle::PgDollar => {
                    out.push('$');
                    out.push_str(&bind_idx.to_string());
                }
            }
            bind_idx += 1;
            i += 1;
            continue;
        }

        // Advance one UTF-8 character safely
        let ch = sql[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn scan_pg_escaped_string(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut i = start + 2; // skip E' or e'
    while i < len {
        if bytes[i] == b'\\' {
            i = (i + 2).min(len);
            continue;
        }
        if bytes[i] == b'\'' {
            i += 1;
            if i < len && bytes[i] == b'\'' {
                i += 1;
                continue;
            }
            break;
        }
        i += 1;
    }
    i
}

fn is_ident_char_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev = bytes[idx - 1];
    prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'$' || prev == b'#'
}

fn matching_oracle_q_delim(open: u8) -> u8 {
    match open {
        b'[' => b']',
        b'(' => b')',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    }
}

fn find_dollar_quote_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut j = start + 1;
    if j < bytes.len() && bytes[j] == b'$' {
        return Some(j);
    }
    if j >= bytes.len() || !(bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        j += 1;
    }
    None
}

/// Safely extract a UTF-8 string from a fixed C buffer without calling `CStr::from_ptr`.
///
/// Always clamps `reported_len` to `buf.len()` and stops at the first NUL byte (`0`),
/// preventing any out-of-bounds read even if a vendor C library omits NUL termination.
pub fn extract_bounded_c_string(buf: &[u8], reported_len: Option<usize>) -> String {
    let limit = reported_len.map_or(buf.len(), |n| n.min(buf.len()));
    let slice = &buf[..limit];
    let nul_pos = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..nul_pos]).to_string()
}

/// Format `host:port`, bracketing bare IPv6 literals (`[::1]:1521`).
pub fn format_host_port(host: &str, port: u16) -> String {
    let h = host.trim().trim_matches(['[', ']']);
    if h.contains(':') {
        format!("[{h}]:{port}")
    } else {
        format!("{h}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_name_validation_quotes_segments_and_blocks_injection() {
        assert_eq!(
            format_qualified_routine_name(Some("HR"), "CALC_REPORT", Locale::En).unwrap(),
            "\"HR\".\"CALC_REPORT\""
        );
        assert_eq!(
            format_qualified_routine_name(Some("HR"), "PKG.PROC", Locale::En).unwrap(),
            "\"HR\".\"PKG\".\"PROC\""
        );
        assert_eq!(
            format_qualified_routine_name(Some("HR"), "HR.CALC_REPORT", Locale::En).unwrap(),
            "\"HR\".\"CALC_REPORT\""
        );
        assert_eq!(
            format_qualified_routine_name(None, "\"my \"\"proc\"\"\"", Locale::En).unwrap(),
            "\"my \"\"proc\"\"\""
        );

        for bad in [
            "",
            "   ",
            "PROC); DELETE FROM USERS; --",
            "PROC; DROP TABLE X",
            "PROC\nSELECT 1",
            "PROC/*x*/",
            "PROC--x",
            "PROC\"bad",
            "\"unclosed",
            "A..B",
            ".FOO",
            "FOO.",
            "A.B.C.D",
            "PROC}; CALL EVIL()",
        ] {
            let err = format_qualified_routine_name(Some("HR"), bad, Locale::En).unwrap_err();
            assert_eq!(err.code, -32602, "expected rejection for {bad:?}");
            assert_eq!(err.http_status, 400);
        }
    }

    #[test]
    fn placeholder_rewriter_skips_literals_identifiers_comments_and_oracle_q_quotes() {
        let sql = "SELECT 'what?' AS \"col?\", q'[don't?]' -- comment?\n FROM t /* block? */ WHERE a = ? AND b = ?";
        assert_eq!(
            rewrite_qmark_placeholders(sql, PlaceholderStyle::OciColon, true),
            "SELECT 'what?' AS \"col?\", q'[don't?]' -- comment?\n FROM t /* block? */ WHERE a = :1 AND b = :2"
        );

        let pg_sql = "SELECT $$has ? inside$$, $tag$also ? here$tag$, 'it''s ?' -- ?\n, /* ? */ \"id?\" WHERE x = ? AND y = ?";
        assert_eq!(
            rewrite_qmark_placeholders(pg_sql, PlaceholderStyle::PgDollar, false),
            "SELECT $$has ? inside$$, $tag$also ? here$tag$, 'it''s ?' -- ?\n, /* ? */ \"id?\" WHERE x = $1 AND y = $2"
        );

        // Identifier ending with 'q' before a string literal must NOT trigger q-quote parsing
        let eq_sql = "SELECT col FROM t WHERE seq='a?' AND x = ?";
        assert_eq!(
            rewrite_qmark_placeholders(eq_sql, PlaceholderStyle::OciColon, true),
            "SELECT col FROM t WHERE seq='a?' AND x = :1"
        );

        // PG/H2 E'...' escaped string literals with \' / \\\' / '' must NOT shift placeholders,
        // while `\\` before `'` closes the literal, and identifiers ending in 'e' (like `name='...'`)
        // remain ordinary single-quoted literals.
        let pg_escape_sql = r"SELECT E'can\'t ?', e'escaped \\\'? ''?', e'ends_with_slash\\' FROM t WHERE name='a?' AND id = ?";
        assert_eq!(
            rewrite_qmark_placeholders(pg_escape_sql, PlaceholderStyle::PgDollar, false),
            r"SELECT E'can\'t ?', e'escaped \\\'? ''?', e'ends_with_slash\\' FROM t WHERE name='a?' AND id = $1"
        );
    }

    #[test]
    fn bounded_c_string_handles_missing_nul_and_overflow_length() {
        let no_nul = *b"ABCD";
        assert_eq!(extract_bounded_c_string(&no_nul, None), "ABCD");
        assert_eq!(extract_bounded_c_string(&no_nul, Some(2)), "AB");
        assert_eq!(extract_bounded_c_string(&no_nul, Some(999)), "ABCD");

        let with_nul = *b"HI\0XY";
        assert_eq!(extract_bounded_c_string(&with_nul, None), "HI");
        assert_eq!(extract_bounded_c_string(&with_nul, Some(5)), "HI");
    }

    #[test]
    fn namespace_candidates_and_host_port_formatting() {
        assert_eq!(namespace_candidates("hr", true), vec!["HR", "hr"]);
        assert_eq!(namespace_candidates("HR", true), vec!["HR"]);
        assert_eq!(namespace_candidates("\"hr\"", true), vec!["hr"]);
        assert_eq!(namespace_candidates("hr", false), vec!["hr"]);

        assert_eq!(format_host_port("127.0.0.1", 1521), "127.0.0.1:1521");
        assert_eq!(format_host_port("::1", 1521), "[::1]:1521");
        assert_eq!(format_host_port("[::1]", 5236), "[::1]:5236");
    }

    #[test]
    fn inline_pg_dollar_params_escapes_and_skips_quoted_or_commented_tokens() {
        let sql = "SELECT '$1', \"$2\", $$keep $1$$ -- $1\n, /* $2 */ a FROM t WHERE name = $1 AND id = $2 AND flag = $3 AND note IS $4";
        let params = vec![
            CellValue::String("O'Reilly\\'; DROP TABLE t; --".into()),
            CellValue::Int(42),
            CellValue::Bool(true),
            CellValue::Null,
        ];
        let inlined = inline_pg_dollar_params(sql, &params).unwrap();
        assert_eq!(
            inlined,
            "SELECT '$1', \"$2\", $$keep $1$$ -- $1\n, /* $2 */ a FROM t WHERE name = 'O''Reilly\\''; DROP TABLE t; --' AND id = 42 AND flag = TRUE AND note IS NULL"
        );

        assert!(inline_pg_dollar_params("SELECT $2", &[CellValue::Int(1)]).is_err());
        assert!(inline_pg_dollar_params("SELECT $1", &[CellValue::String("a\0b".into())]).is_err());

        // Negative integer/float after unary '-' must NOT form a `--` SQL line comment!
        let neg_sql = "SELECT name FROM accounts WHERE delta = -$1 AND scale = -$2 AND zero = -$3 AND tenant_id = 42";
        let neg_inlined = inline_pg_dollar_params(
            neg_sql,
            &[CellValue::Int(-1), CellValue::Float(-1.5), CellValue::Float(-0.0)],
        )
        .unwrap();
        assert_eq!(
            neg_inlined,
            "SELECT name FROM accounts WHERE delta = -(-1) AND scale = -(-1.5) AND zero = -(-0.0) AND tenant_id = 42"
        );
        assert!(!neg_inlined.contains("--"));

        // PG/H2 E'...' escaped string with \' must NOT let `$1` inside the literal be substituted!
        let esc_sql = r"SELECT E'can\'t use $1', e'also \\'' $1', name FROM users WHERE role = $1";
        let esc_inlined = inline_pg_dollar_params(
            esc_sql,
            &[CellValue::String("x'; DELETE FROM users; --".into())],
        )
        .unwrap();
        assert_eq!(
            esc_inlined,
            r"SELECT E'can\'t use $1', e'also \\'' $1', name FROM users WHERE role = 'x''; DELETE FROM users; --'"
        );
    }
}
