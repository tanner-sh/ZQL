//! Workspace-wide anti-regression guard for ZQL trilingual (`zh-CN` / `zh-TW` / `en`) i18n.
//!
//! Verifies:
//! 1. All 12 workspace crates under `crates/*/src/**/*.rs` contain zero bare Chinese characters
//!    (CJK ideographs or Chinese fullwidth punctuation) in production code outside `src/i18n/`
//!    and `src/i18n.rs`, after accurately stripping comments, doc comments, and `#[cfg(test)]`
//!    items/modules (including multiline and raw strings).
//! 2. `scripts/package_macos.sh` declares `CFBundleLocalizations` (`zh_CN`, `zh_TW`, `en`) and
//!    matching `.lproj` directories.
//! 3. `crates/zql-server/src/web_ui/index.html` sends `X-Zql-Lang`, renders a `<select` language
//!    switcher, and contains zero bare Chinese outside its `I18N` dictionary and language endonyms
//!    (`简体中文` / `繁體中文`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use zql_core::i18n::contains_cjk;

const EXPECTED_WORKSPACE_CRATES: usize = 12;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("zql-app must reside at <workspace>/crates/zql-app")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Returns `true` for `.../src/i18n.rs` or any file under `.../src/i18n/...`.
fn is_i18n_dictionary_path(crate_src_dir: &Path, file: &Path) -> bool {
    let Ok(rel) = file.strip_prefix(crate_src_dir) else {
        return false;
    };
    let mut comps = rel.components();
    match comps.next() {
        Some(Component::Normal(first)) => first == "i18n.rs" || first == "i18n",
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    StringLit(String),
    CharLit(String),
    Punct(char),
    Other(char),
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    line: usize,
}

/// Tokenize Rust source while accurately skipping line/doc comments (`//`, `///`, `//!`) and
/// nested block/doc comments (`/* ... */`, `/** ... */`, `/*! ... */`), and preserving exact
/// 1-based line numbers for regular, byte, C, and raw (including multiline) string literals.
fn tokenize_rust(src: &str) -> Vec<Token> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                line += 1;
            }
            i += 1;
            continue;
        }

        // Line comments (//, ///, //!)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comments (/* ... */, /** ... */, /*! ... */)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            continue;
        }

        // Raw string literals: r"...", r#"..."#, br#"..."#, cr#"..."#
        if let Some((content_start, hashes)) = try_match_raw_string_prefix(bytes, i) {
            let start_line = line;
            let mut j = content_start;
            let mut closed = false;
            while j < len {
                if bytes[j] == b'\n' {
                    line += 1;
                    j += 1;
                } else if bytes[j] == b'"' {
                    let mut matched_hashes = 0usize;
                    while matched_hashes < hashes
                        && j + 1 + matched_hashes < len
                        && bytes[j + 1 + matched_hashes] == b'#'
                    {
                        matched_hashes += 1;
                    }
                    if matched_hashes == hashes {
                        let content = &src[content_start..j];
                        tokens.push(Token {
                            kind: TokenKind::StringLit(content.to_string()),
                            line: start_line,
                        });
                        i = j + 1 + hashes;
                        closed = true;
                        break;
                    }
                    j += 1;
                } else {
                    j += 1;
                }
            }
            if !closed {
                let content = &src[content_start..len];
                tokens.push(Token {
                    kind: TokenKind::StringLit(content.to_string()),
                    line: start_line,
                });
                i = len;
            }
            continue;
        }

        // Regular / byte / C string literals: "...", b"...", c"..."
        if b == b'"' || (matches!(b, b'b' | b'c') && i + 1 < len && bytes[i + 1] == b'"') {
            let start_line = line;
            let content_start = if b == b'"' { i + 1 } else { i + 2 };
            let mut j = content_start;
            let mut closed = false;
            while j < len {
                let cur = bytes[j];
                if cur == b'\\' {
                    j += 1;
                    if j < len {
                        if bytes[j] == b'\n' {
                            line += 1;
                        }
                        j += 1;
                    }
                } else if cur == b'"' {
                    let content = &src[content_start..j];
                    tokens.push(Token {
                        kind: TokenKind::StringLit(content.to_string()),
                        line: start_line,
                    });
                    i = j + 1;
                    closed = true;
                    break;
                } else {
                    if cur == b'\n' {
                        line += 1;
                    }
                    j += 1;
                }
            }
            if !closed {
                let content = &src[content_start..len];
                tokens.push(Token {
                    kind: TokenKind::StringLit(content.to_string()),
                    line: start_line,
                });
                i = len;
            }
            continue;
        }

        // Byte char literal: b'x' or b'\''
        if b == b'b'
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && let Some((end, lit)) = try_scan_char_literal(src, i + 1)
        {
            tokens.push(Token {
                kind: TokenKind::CharLit(lit),
                line,
            });
            i = end;
            continue;
        }

        // Char literal vs lifetime/label ('a, 'static, 'label:)
        if b == b'\'' {
            if let Some((end, lit)) = try_scan_char_literal(src, i) {
                tokens.push(Token {
                    kind: TokenKind::CharLit(lit),
                    line,
                });
                i = end;
                continue;
            }
            tokens.push(Token {
                kind: TokenKind::Punct('\''),
                line,
            });
            i += 1;
            continue;
        }

        // Identifiers (ASCII or Unicode)
        let ch = src[i..].chars().next().unwrap();
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let next_ch = src[i..].chars().next().unwrap();
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    i += next_ch.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Ident(src[start..i].to_string()),
                line,
            });
            continue;
        }

        // ASCII punctuation & digits
        if ch.is_ascii() {
            tokens.push(Token {
                kind: TokenKind::Punct(ch),
                line,
            });
            i += 1;
        } else {
            tokens.push(Token {
                kind: TokenKind::Other(ch),
                line,
            });
            i += ch.len_utf8();
        }
    }

    tokens
}

fn try_match_raw_string_prefix(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let len = bytes.len();
    let r_pos = if bytes[start] == b'r' {
        start
    } else if matches!(bytes[start], b'b' | b'c') && start + 1 < len && bytes[start + 1] == b'r' {
        start + 1
    } else {
        return None;
    };
    let mut j = r_pos + 1;
    let mut hashes = 0usize;
    while j < len && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
    }
    if j < len && bytes[j] == b'"' {
        Some((j + 1, hashes))
    } else {
        None
    }
}

/// Attempt to scan a Rust char literal starting at the opening `'` byte index.
/// Returns `None` for lifetimes/labels such as `'a`, `'static`, or `'outer:`.
fn try_scan_char_literal(src: &str, quote_pos: usize) -> Option<(usize, String)> {
    let rest = &src[quote_pos + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\n' || first == '\'' {
        return None;
    }
    if first == '\\' {
        // Escaped char literal: '\n', '\'', '\\', '\x7f', '\u{4e00}'
        let mut escaped = true;
        for (idx, c) in chars {
            if c == '\n' {
                return None;
            }
            if !escaped && c == '\'' {
                let end = quote_pos + 1 + idx + 1;
                return Some((end, rest[..idx].to_string()));
            }
            escaped = false;
        }
        None
    } else {
        let (next_idx, next_char) = chars.next()?;
        if next_char == '\'' {
            let end = quote_pos + 1 + next_idx + 1;
            Some((end, first.to_string()))
        } else {
            None
        }
    }
}

/// Returns `true` when the token slice inside `#[...]` or `#![...]` is strictly test-gated
/// (`cfg(test)` or `cfg(all(..., test, ...))`), while returning `false` for `cfg(not(test))`
/// or `cfg(any(test, ...))`.
fn is_cfg_test_attr(attr_tokens: &[Token]) -> bool {
    let Some(Token {
        kind: TokenKind::Ident(head),
        ..
    }) = attr_tokens.first()
    else {
        return false;
    };
    if head != "cfg" {
        return false;
    }
    if !matches!(
        (attr_tokens.get(1), attr_tokens.last()),
        (
            Some(Token {
                kind: TokenKind::Punct('('),
                ..
            }),
            Some(Token {
                kind: TokenKind::Punct(')'),
                ..
            })
        )
    ) || attr_tokens.len() < 3
    {
        return false;
    }
    let inner = &attr_tokens[2..attr_tokens.len() - 1];
    // Exact `cfg(test)`
    if inner.len() == 1
        && matches!(
            &inner[0].kind,
            TokenKind::Ident(id) if id == "test"
        )
    {
        return true;
    }
    // `cfg(all(..., test, ...))`
    if matches!(&inner.first().map(|t| &t.kind), Some(TokenKind::Ident(id)) if id == "all")
        && matches!(
            (inner.get(1), inner.last()),
            (
                Some(Token {
                    kind: TokenKind::Punct('('),
                    ..
                }),
                Some(Token {
                    kind: TokenKind::Punct(')'),
                    ..
                })
            )
        )
    {
        let args = &inner[2..inner.len() - 1];
        let mut depth = 0usize;
        for tok in args {
            match &tok.kind {
                TokenKind::Punct('(') => depth += 1,
                TokenKind::Punct(')') => depth = depth.saturating_sub(1),
                TokenKind::Ident(id) if depth == 0 && id == "test" => return true,
                _ => {}
            }
        }
    }
    false
}

/// Find the matching `]` for an attribute whose `[` is at `open_bracket_idx`.
fn find_matching_bracket(tokens: &[Token], open_bracket_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_bracket_idx) {
        match tok.kind {
            TokenKind::Punct('[') => depth += 1,
            TokenKind::Punct(']') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Skip the Rust item immediately following a `#[cfg(test)]` attribute, returning the index of the
/// next token after the skipped item and an optional external module name if the skipped item was
/// `[pub[(...)]] mod <ident>;`.
fn skip_cfg_test_item(tokens: &[Token], mut idx: usize) -> (usize, Option<String>) {
    // Skip any additional outer attributes attached to the same item (`#[allow(...)]`, etc.).
    while idx + 1 < tokens.len()
        && matches!(tokens[idx].kind, TokenKind::Punct('#'))
        && matches!(tokens[idx + 1].kind, TokenKind::Punct('['))
    {
        if let Some(close) = find_matching_bracket(tokens, idx + 1) {
            idx = close + 1;
        } else {
            return (tokens.len(), None);
        }
    }

    // Check for external module declaration: `[pub [(...)]] mod <ident>;`
    let mut probe = idx;
    if matches!(tokens.get(probe).map(|t| &t.kind), Some(TokenKind::Ident(id)) if id == "pub") {
        probe += 1;
        if matches!(
            tokens.get(probe).map(|t| &t.kind),
            Some(TokenKind::Punct('('))
        ) {
            let mut p_depth = 0usize;
            while probe < tokens.len() {
                match tokens[probe].kind {
                    TokenKind::Punct('(') => p_depth += 1,
                    TokenKind::Punct(')') => {
                        p_depth = p_depth.saturating_sub(1);
                        probe += 1;
                        if p_depth == 0 {
                            break;
                        }
                        continue;
                    }
                    _ => {}
                }
                probe += 1;
            }
        }
    }
    if matches!(tokens.get(probe).map(|t| &t.kind), Some(TokenKind::Ident(id)) if id == "mod")
        && let Some(Token {
            kind: TokenKind::Ident(mod_name),
            ..
        }) = tokens.get(probe + 1)
        && matches!(
            tokens.get(probe + 2).map(|t| &t.kind),
            Some(TokenKind::Punct(';'))
        )
    {
        return (probe + 3, Some(mod_name.clone()));
    }

    // Generic item skip: consume until top-level `;` or balanced `{ ... }`.
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut entered_brace = false;

    while idx < tokens.len() {
        match tokens[idx].kind {
            TokenKind::Punct('(') => paren_depth += 1,
            TokenKind::Punct(')') => paren_depth = paren_depth.saturating_sub(1),
            TokenKind::Punct('[') => bracket_depth += 1,
            TokenKind::Punct(']') => bracket_depth = bracket_depth.saturating_sub(1),
            TokenKind::Punct('{') => {
                brace_depth += 1;
                entered_brace = true;
            }
            TokenKind::Punct('}') => {
                brace_depth = brace_depth.saturating_sub(1);
                if entered_brace && brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 {
                    return (idx + 1, None);
                }
            }
            TokenKind::Punct(';')
                if !entered_brace && brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 =>
            {
                return (idx + 1, None);
            }
            _ => {}
        }
        idx += 1;
    }

    (tokens.len(), None)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CjkViolation {
    line: usize,
    snippet: String,
}

#[derive(Debug, Default)]
struct ScanResult {
    violations: Vec<CjkViolation>,
    external_test_mods: Vec<String>,
}

/// Scan a single Rust source string and return all bare-Chinese production-code violations
/// along with any external `#[cfg(test)] mod <name>;` declarations found.
fn scan_rust_production_source(src: &str) -> ScanResult {
    let tokens = tokenize_rust(src);
    let source_lines: Vec<&str> = src.lines().collect();
    let mut result = ScanResult::default();
    let mut seen_lines = BTreeSet::new();

    let mut idx = 0usize;
    let mut brace_depth = 0usize;
    while idx < tokens.len() {
        // File-level `#![cfg(test)]` marks the entire file as test-only.
        if brace_depth == 0
            && idx + 2 < tokens.len()
            && matches!(tokens[idx].kind, TokenKind::Punct('#'))
            && matches!(tokens[idx + 1].kind, TokenKind::Punct('!'))
            && matches!(tokens[idx + 2].kind, TokenKind::Punct('['))
            && let Some(close) = find_matching_bracket(&tokens, idx + 2)
        {
            if is_cfg_test_attr(&tokens[idx + 3..close]) {
                return ScanResult::default();
            }
            idx = close + 1;
            continue;
        }

        // Outer `#[cfg(test)]` skips the annotated item/module.
        if idx + 1 < tokens.len()
            && matches!(tokens[idx].kind, TokenKind::Punct('#'))
            && matches!(tokens[idx + 1].kind, TokenKind::Punct('['))
            && let Some(close) = find_matching_bracket(&tokens, idx + 1)
            && is_cfg_test_attr(&tokens[idx + 2..close])
        {
            let (next_idx, ext_mod) = skip_cfg_test_item(&tokens, close + 1);
            if let Some(m) = ext_mod {
                result.external_test_mods.push(m);
            }
            idx = next_idx;
            continue;
        }

        match &tokens[idx].kind {
            TokenKind::Punct('{') => brace_depth += 1,
            TokenKind::Punct('}') => brace_depth = brace_depth.saturating_sub(1),
            TokenKind::StringLit(text) | TokenKind::CharLit(text) | TokenKind::Ident(text) => {
                for (offset, subline) in text.split('\n').enumerate() {
                    if contains_cjk(subline) {
                        let line_no = tokens[idx].line + offset;
                        if seen_lines.insert(line_no) {
                            let snippet = source_lines
                                .get(line_no.saturating_sub(1))
                                .copied()
                                .unwrap_or(subline)
                                .trim()
                                .to_string();
                            result.violations.push(CjkViolation {
                                line: line_no,
                                snippet,
                            });
                        }
                    }
                }
            }
            TokenKind::Other(ch) => {
                let mut buf = [0u8; 4];
                if contains_cjk(ch.encode_utf8(&mut buf)) {
                    let line_no = tokens[idx].line;
                    if seen_lines.insert(line_no) {
                        let snippet = source_lines
                            .get(line_no.saturating_sub(1))
                            .copied()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        result.violations.push(CjkViolation {
                            line: line_no,
                            snippet,
                        });
                    }
                }
            }
            TokenKind::Punct(_) => {}
        }

        idx += 1;
    }

    result
}

fn resolve_external_mod_paths(parent_file: &Path, mod_name: &str) -> Vec<PathBuf> {
    let Some(parent_dir) = parent_file.parent() else {
        return Vec::new();
    };
    let file_name = parent_file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let stem = parent_file
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    let mut candidates = Vec::new();
    if matches!(file_name, "lib.rs" | "main.rs" | "mod.rs") {
        candidates.push(parent_dir.join(format!("{mod_name}.rs")));
        candidates.push(parent_dir.join(mod_name).join("mod.rs"));
    } else {
        candidates.push(parent_dir.join(stem).join(format!("{mod_name}.rs")));
        candidates.push(parent_dir.join(stem).join(mod_name).join("mod.rs"));
        candidates.push(parent_dir.join(format!("{mod_name}.rs")));
    }
    candidates.into_iter().filter(|p| p.exists()).collect()
}

#[test]
fn workspace_production_rust_sources_have_zero_bare_chinese() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut crate_dirs: Vec<PathBuf> = fs::read_dir(&crates_dir)
        .expect("read crates/")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.join("src").is_dir())
        .collect();
    crate_dirs.sort();

    assert_eq!(
        crate_dirs.len(),
        EXPECTED_WORKSPACE_CRATES,
        "expected {EXPECTED_WORKSPACE_CRATES} workspace crates under crates/, found {:?}",
        crate_dirs
    );

    // Pass 1: discover all source files and collect external `#[cfg(test)] mod <name>;` files.
    let mut all_candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut excluded_test_files: HashSet<PathBuf> = HashSet::new();
    let mut excluded_test_dirs: Vec<PathBuf> = Vec::new();

    for crate_dir in &crate_dirs {
        let src_dir = crate_dir.join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        for file in files {
            if is_i18n_dictionary_path(&src_dir, &file) {
                continue;
            }
            all_candidates.push((src_dir.clone(), file));
        }
    }

    // Run scans and accumulate external `#[cfg(test)] mod ...;` exclusions before reporting.
    let mut per_file_results: BTreeMap<PathBuf, Vec<CjkViolation>> = BTreeMap::new();
    for (_src_dir, file) in &all_candidates {
        let content = fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", file.display()));
        let scan = scan_rust_production_source(&content);
        for mod_name in scan.external_test_mods {
            for resolved in resolve_external_mod_paths(file, &mod_name) {
                if resolved.file_name().and_then(|n| n.to_str()) == Some("mod.rs")
                    && let Some(dir) = resolved.parent()
                {
                    excluded_test_dirs.push(dir.to_path_buf());
                }
                excluded_test_files.insert(resolved);
            }
        }
        if !scan.violations.is_empty() {
            per_file_results.insert(file.clone(), scan.violations);
        }
    }

    let mut report = Vec::new();
    for (file, violations) in per_file_results {
        if excluded_test_files.contains(&file)
            || excluded_test_dirs.iter().any(|dir| file.starts_with(dir))
        {
            continue;
        }
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        for v in violations {
            report.push(format!("{rel}:{}: {}", v.line, v.snippet));
        }
    }

    assert!(
        report.is_empty(),
        "Found {} bare Chinese violation(s) in workspace production Rust sources:\n{}",
        report.len(),
        report.join("\n")
    );
}

#[test]
fn rust_scanner_self_test_handles_comments_raw_strings_and_cfg_test() {
    let sample = r###"
//! 文档注释里的中文应忽略：测试！
// 行注释里的中文应忽略（括号）
/* 外层块注释 /* 嵌套中文注释 */ 仍在注释里 */

#[cfg(test)]
mod external_helper;

pub fn clean<'a, 'b>(x: &'a str, y: &'b str) -> (&'a str, &'b str) {
    let raw_ok = r#"ASCII only"#;
    let _ = (raw_ok, x, y);
    (x, y)
}

#[cfg(test)]
#[allow(dead_code)]
mod mid_file_tests {
    const IGNORED: &str = "测试模块中的中文应忽略";
}

pub fn leaked() -> (&'static str, &'static str, &'static str) {
    let a = "line 1 ascii
第二行含中文";
    let b = r#"原始字符串「标点」"#;
    let c = "escaped \"全角：\"";
    (a, b, c)
}
"###;

    let res = scan_rust_production_source(sample);
    assert_eq!(res.external_test_mods, vec!["external_helper"]);
    assert_eq!(res.violations.len(), 3, "violations: {:?}", res.violations);
    assert!(res.violations[0].snippet.contains("第二行含中文"));
    assert!(res.violations[1].snippet.contains("原始字符串"));
    assert!(res.violations[2].snippet.contains("全角"));
}

#[test]
fn macos_packaging_script_declares_trilingual_localizations() {
    let root = workspace_root();
    let script_path = root.join("scripts/package_macos.sh");
    let content = fs::read_to_string(&script_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", script_path.display()));

    assert!(
        content.contains("<key>CFBundleLocalizations</key>"),
        "scripts/package_macos.sh must declare CFBundleLocalizations in Info.plist"
    );
    let block_start = content
        .find("<key>CFBundleLocalizations</key>")
        .expect("CFBundleLocalizations key");
    let block_tail = &content[block_start..];
    let block_end = block_tail
        .find("</array>")
        .expect("CFBundleLocalizations array closing tag");
    let block = &block_tail[..block_end];

    for code in ["zh_CN", "zh_TW", "en"] {
        assert!(
            block.contains(&format!("<string>{code}</string>")),
            "CFBundleLocalizations must include <string>{code}</string>"
        );
    }
    for lproj in ["zh-Hans.lproj", "zh-Hant.lproj", "en.lproj"] {
        assert!(
            content.contains(lproj),
            "scripts/package_macos.sh must create {lproj}"
        );
    }
}

#[test]
fn web_ui_html_supports_trilingual_switching_and_has_no_stray_chinese() {
    let root = workspace_root();
    let html_path = root.join("crates/zql-server/src/web_ui/index.html");
    let content = fs::read_to_string(&html_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", html_path.display()));

    assert!(
        content.contains("X-Zql-Lang"),
        "web_ui/index.html must send the X-Zql-Lang header"
    );
    assert!(
        content.contains("<select") && content.contains("langSelect"),
        "web_ui/index.html must include a <select> language switcher"
    );
    for opt in [
        r#"value="system""#,
        r#"value="zh-CN""#,
        r#"value="zh-TW""#,
        r#"value="en""#,
    ] {
        assert!(
            content.contains(opt),
            "web_ui/index.html language switcher missing option {opt}"
        );
    }

    // Strip the I18N dictionary block (bounded by markers or `const I18N = { ... };`).
    let stripped_dict = if let (Some(start), Some(end)) = (
        content.find("/* I18N_DICT_START */"),
        content.find("/* I18N_DICT_END */"),
    ) {
        assert!(start < end, "invalid I18N_DICT marker ordering");
        let after_end = end + "/* I18N_DICT_END */".len();
        format!("{}{}", &content[..start], &content[after_end..])
    } else {
        let start = content
            .find("const I18N = {")
            .expect("web_ui/index.html must contain const I18N dictionary");
        let brace_open = content[start..].find('{').unwrap() + start;
        let mut depth = 0usize;
        let mut end = None;
        for (offset, ch) in content[brace_open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end = Some(brace_open + offset + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end.expect("unterminated const I18N object");
        format!("{}{}", &content[..start], &content[end..])
    };

    // Strip allowed language endonyms (`简体中文` / `繁體中文`) and verify zero stray Chinese remains.
    let without_endonyms = stripped_dict
        .replace("简体中文", "")
        .replace("繁體中文", "");

    let mut stray = Vec::new();
    for (idx, line) in without_endonyms.lines().enumerate() {
        if contains_cjk(line) {
            stray.push(format!("index.html:{}: {}", idx + 1, line.trim()));
        }
    }

    assert!(
        stray.is_empty(),
        "Found stray bare Chinese in crates/zql-server/src/web_ui/index.html outside I18N dict & endonyms:\n{}",
        stray.join("\n")
    );
}
