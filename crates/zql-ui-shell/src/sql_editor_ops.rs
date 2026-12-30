//! Shared SQL code-editor text transformations and GPUI `EditorState` helpers.
//!
//! Pure text transformations live in `zql-ui-shell` so every editable SQL surface
//! (`zql-ui-sql` main editor & command console, `zql-ui-table` programmable object editor,
//! and `zql-ui-mgmt` SQL input panels) shares identical editing semantics, single-step atomic
//! undo behavior, UTF-8/CRLF safety, and customizable keybindings.

use gpui_kit::{
    App, Div, Entity, InteractiveElement as _, Stateful, Window,
    component::{
        WindowExt as _,
        input::{AnyInputState, EditorState},
    },
};
use crate::{
    shortcuts::{
        DeleteLine, DuplicateLine, FindInEditor, FindReplace, JoinLines, MoveLineDown, MoveLineUp,
        ToggleBlockComment, ToggleCase, ToggleLineComment,
    },
    state::AppState,
};
use std::ops::Range;

/// Direction for moving the active line(s) vertically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveLineDirection {
    Up,
    Down,
}

/// Case transformation mode applied to the selection or word under cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseTransform {
    /// Switch to lowercase if all cased letters are uppercase; otherwise convert to uppercase.
    Toggle,
    Upper,
    Lower,
}

/// Result of a pure text transformation ready to be applied as one atomic undo step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorTextEdit {
    /// Minimal UTF-8 byte range in the pre-edit document to replace.
    pub replace_range: Range<usize>,
    /// Replacement text for `replace_range`.
    pub replacement: String,
    /// Resulting selection UTF-8 byte range in the post-edit document.
    pub next_selection: Range<usize>,
    /// Whether the active caret sits at `next_selection.start` (`true`) or `next_selection.end` (`false`).
    pub reversed: bool,
}

#[derive(Clone, Copy, Debug)]
struct LineSpan {
    start: usize,
    content_end: usize,
    full_end: usize,
}

impl LineSpan {
    fn content<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.content_end]
    }
}

fn split_line_spans(text: &str) -> Vec<LineSpan> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let content_end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push(LineSpan {
                start,
                content_end,
                full_end: i + 1,
            });
            start = i + 1;
        }
        i += 1;
    }
    lines.push(LineSpan {
        start,
        content_end: text.len(),
        full_end: text.len(),
    });
    lines
}

fn detect_eol(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    text.floor_char_boundary(offset.min(text.len()))
}

fn normalize_selection(text: &str, sel_start: usize, sel_end: usize) -> (usize, usize, bool) {
    let reversed = sel_start > sel_end;
    let lo = clamp_char_boundary(text, sel_start.min(sel_end));
    let hi = clamp_char_boundary(text, sel_start.max(sel_end));
    (lo, hi, reversed)
}

fn line_index_for_offset(lines: &[LineSpan], offset: usize) -> usize {
    match lines.binary_search_by(|line| {
        if offset < line.start {
            std::cmp::Ordering::Greater
        } else if offset < line.full_end {
            std::cmp::Ordering::Equal
        } else {
            std::cmp::Ordering::Less
        }
    }) {
        Ok(ix) => ix,
        Err(_) => lines.len().saturating_sub(1),
    }
}

/// Resolve the inclusive line range affected by a selection.
///
/// Matches VS Code / DataGrip semantics: when a non-empty selection ends right at column 0 of a
/// subsequent line (e.g. triple-click selecting a whole line with its trailing newline), that
/// trailing line is excluded.
fn selected_line_range(lines: &[LineSpan], lo: usize, hi: usize) -> (usize, usize) {
    let start_row = line_index_for_offset(lines, lo);
    let mut end_row = line_index_for_offset(lines, hi);
    if lo < hi && end_row > start_row && hi == lines[end_row].start {
        end_row -= 1;
    }
    (start_row, end_row)
}

fn leading_ws_bytes(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count()
}

fn remap_offset_after_edits(
    offset: usize,
    edits: &[(Range<usize>, usize)],
    shift_at_insert_boundary: bool,
) -> usize {
    let mut out = offset as isize;
    for (range, new_len) in edits {
        let old_len = range.len() as isize;
        let new_len_i = *new_len as isize;
        if range.is_empty() {
            if offset > range.start || (shift_at_insert_boundary && offset == range.start) {
                out += new_len_i;
            }
        } else if offset >= range.end {
            out += new_len_i - old_len;
        } else if offset > range.start {
            // Offset fell inside a deleted/replaced span: clamp to replacement start.
            out -= (offset - range.start) as isize;
        }
    }
    out.max(0) as usize
}

/// Toggle SQL `-- ` line comments across the current line or all selected lines.
///
/// - If every non-blank selected line starts with `--` (after optional indentation), uncomments all
///   commented lines (removing `-- `, `--\t`, or `--`).
/// - Otherwise comments all non-blank lines aligned at their minimum shared leading indentation,
///   always inserting `"-- "` (with trailing space for MySQL / MariaDB compatibility).
/// - On a single blank line, inserts `"-- "` and positions the caret right after it.
pub fn compute_toggle_line_comment(
    text: &str,
    sel_start: usize,
    sel_end: usize,
) -> Option<EditorTextEdit> {
    let (lo, hi, reversed) = normalize_selection(text, sel_start, sel_end);
    let lines = split_line_spans(text);
    let (start_row, end_row) = selected_line_range(&lines, lo, hi);
    let block_start = lines[start_row].start;
    let block_end = lines[end_row].content_end;

    let non_blank_rows: Vec<usize> = (start_row..=end_row)
        .filter(|&row| !lines[row].content(text).trim().is_empty())
        .collect();

    let should_uncomment = !non_blank_rows.is_empty()
        && non_blank_rows
            .iter()
            .all(|&row| lines[row].content(text).trim_start().starts_with("--"));

    let mut replacement = String::with_capacity(block_end.saturating_sub(block_start) + 16);
    let mut point_edits: Vec<(Range<usize>, usize)> = Vec::new();

    if should_uncomment {
        for (idx, row) in (start_row..=end_row).enumerate() {
            let span = lines[row];
            let content = span.content(text);
            let ws = leading_ws_bytes(content);
            let rest = &content[ws..];
            let remove_len = if rest.starts_with("-- ") || rest.starts_with("--\t") {
                3
            } else if rest.starts_with("--") {
                2
            } else {
                0
            };
            replacement.push_str(&content[..ws]);
            replacement.push_str(&rest[remove_len..]);
            if remove_len > 0 {
                let rm_start = span.start + ws;
                point_edits.push((rm_start..(rm_start + remove_len), 0));
            }
            if idx + start_row < end_row {
                replacement.push_str(&text[span.content_end..span.full_end]);
            }
        }
    } else if non_blank_rows.is_empty() {
        // Blank line(s): insert `-- ` at the end of each blank line (preserves indentation).
        for (idx, row) in (start_row..=end_row).enumerate() {
            let span = lines[row];
            let content = span.content(text);
            replacement.push_str(content);
            replacement.push_str("-- ");
            point_edits.push((span.content_end..span.content_end, 3));
            if idx + start_row < end_row {
                replacement.push_str(&text[span.content_end..span.full_end]);
            }
        }
    } else {
        let min_indent = non_blank_rows
            .iter()
            .map(|&row| leading_ws_bytes(lines[row].content(text)))
            .min()
            .unwrap_or(0);
        for (idx, row) in (start_row..=end_row).enumerate() {
            let span = lines[row];
            let content = span.content(text);
            if content.trim().is_empty() {
                replacement.push_str(content);
            } else {
                let insert_col = min_indent.min(content.len());
                replacement.push_str(&content[..insert_col]);
                replacement.push_str("-- ");
                replacement.push_str(&content[insert_col..]);
                let abs_insert = span.start + insert_col;
                point_edits.push((abs_insert..abs_insert, 3));
            }
            if idx + start_row < end_row {
                replacement.push_str(&text[span.content_end..span.full_end]);
            }
        }
    }

    if replacement == text[block_start..block_end] {
        return None;
    }

    let is_caret = lo == hi;
    let new_lo = remap_offset_after_edits(lo, &point_edits, is_caret);
    let new_hi = if is_caret {
        new_lo
    } else {
        remap_offset_after_edits(hi, &point_edits, false)
    };

    Some(EditorTextEdit {
        replace_range: block_start..block_end,
        replacement,
        next_selection: new_lo..new_hi.max(new_lo),
        reversed,
    })
}

fn is_single_wrapped_block_comment(trimmed: &str) -> bool {
    if trimmed.len() < 4 || !trimmed.starts_with("/*") || !trimmed.ends_with("*/") {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let mut i = 2usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i == bytes.len() - 2;
        }
        i += 1;
    }
    false
}

fn unwrap_block_comment_inner(core: &str) -> &str {
    let inner = &core[2..core.len() - 2];
    if inner.len() >= 2 && inner.starts_with(' ') && inner.ends_with(' ') {
        &inner[1..inner.len() - 1]
    } else {
        inner
    }
}

/// Find the enclosing `/* ... */` block comment covering `offset`, skipping single-quoted strings
/// and `--` line comments so literal `'/*'` text is never misclassified.
fn find_enclosing_block_comment(text: &str, offset: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        i += 1;
                        if i < bytes.len() && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                let mut closed_end = None;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        closed_end = Some(i + 2);
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                if let Some(end) = closed_end
                    && offset >= start
                    && offset <= end
                {
                    return Some(start..end);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Toggle SQL `/* ... */` block comments on the current selection or enclosing block comment.
///
/// - When text is selected: unwraps if already wrapped (inside or immediately surrounding the
///   selection), otherwise wraps with `/* ... */` (adding balanced spaces when needed).
/// - When no text is selected: unwraps the enclosing `/* ... */` comment if the caret sits inside
///   one, otherwise inserts `/*  */` with the caret placed in the middle.
pub fn compute_toggle_block_comment(
    text: &str,
    sel_start: usize,
    sel_end: usize,
) -> Option<EditorTextEdit> {
    let (lo, hi, reversed) = normalize_selection(text, sel_start, sel_end);

    if lo < hi {
        let selected = &text[lo..hi];
        let trimmed = selected.trim();
        if is_single_wrapped_block_comment(trimmed) {
            let lead_len = selected.len() - selected.trim_start().len();
            let trail_start = selected.trim_end().len();
            let unwrapped = unwrap_block_comment_inner(trimmed);
            let replacement = format!(
                "{}{}{}",
                &selected[..lead_len],
                unwrapped,
                &selected[trail_start..]
            );
            let next_end = lo + replacement.len();
            return Some(EditorTextEdit {
                replace_range: lo..hi,
                replacement,
                next_selection: lo..next_end,
                reversed,
            });
        }

        // Check immediately surrounding `/*` ... `*/` outside the selection.
        let before = &text[..lo];
        let after = &text[hi..];
        let outer_open = if before.ends_with("/* ") {
            Some(3usize)
        } else if before.ends_with("/*") {
            Some(2usize)
        } else {
            None
        };
        let outer_close = if after.starts_with(" */") {
            Some(3usize)
        } else if after.starts_with("*/") {
            Some(2usize)
        } else {
            None
        };
        if let (Some(open_len), Some(close_len)) = (outer_open, outer_close) {
            let rep_start = lo - open_len;
            let rep_end = hi + close_len;
            if is_single_wrapped_block_comment(&text[rep_start..rep_end]) {
                let replacement = selected.to_string();
                let next_end = rep_start + replacement.len();
                return Some(EditorTextEdit {
                    replace_range: rep_start..rep_end,
                    replacement,
                    next_selection: rep_start..next_end,
                    reversed,
                });
            }
        }

        let pad_space = !selected.starts_with(char::is_whitespace)
            && !selected.ends_with(char::is_whitespace);
        let replacement = if pad_space {
            format!("/* {selected} */")
        } else {
            format!("/*{selected}*/")
        };
        let next_end = lo + replacement.len();
        return Some(EditorTextEdit {
            replace_range: lo..hi,
            replacement,
            next_selection: lo..next_end,
            reversed,
        });
    }

    // No selection: unwrap enclosing block comment if caret is inside one, else insert `/*  */`.
    if let Some(comment_range) = find_enclosing_block_comment(text, lo) {
        let core = &text[comment_range.clone()];
        let inner_raw = &core[2..core.len() - 2];
        let strip_pad =
            inner_raw.len() >= 2 && inner_raw.starts_with(' ') && inner_raw.ends_with(' ');
        let open_removed = if strip_pad { 3 } else { 2 };
        let unwrapped = unwrap_block_comment_inner(core).to_string();
        let rel_caret = lo
            .saturating_sub(comment_range.start + open_removed)
            .min(unwrapped.len());
        let safe_rel = unwrapped.floor_char_boundary(rel_caret);
        let next_caret = comment_range.start + safe_rel;
        return Some(EditorTextEdit {
            replace_range: comment_range,
            replacement: unwrapped,
            next_selection: next_caret..next_caret,
            reversed: false,
        });
    }

    Some(EditorTextEdit {
        replace_range: lo..lo,
        replacement: "/*  */".to_string(),
        next_selection: (lo + 3)..(lo + 3),
        reversed: false,
    })
}

/// Duplicate the current line (when no selection), inline fragment (single-line selection),
/// or selected line block (multi-line selection).
pub fn compute_duplicate_line_or_selection(
    text: &str,
    sel_start: usize,
    sel_end: usize,
) -> Option<EditorTextEdit> {
    let (lo, hi, reversed) = normalize_selection(text, sel_start, sel_end);

    if lo < hi && !text[lo..hi].contains('\n') {
        let selected = &text[lo..hi];
        return Some(EditorTextEdit {
            replace_range: hi..hi,
            replacement: selected.to_string(),
            next_selection: hi..(hi + selected.len()),
            reversed,
        });
    }

    let lines = split_line_spans(text);
    let (start_row, end_row) = selected_line_range(&lines, lo, hi);
    let block_start = lines[start_row].start;
    let block_end = lines[end_row].content_end;
    let block = &text[block_start..block_end];
    let eol = detect_eol(text);
    let replacement = format!("{eol}{block}");
    let shift = replacement.len();
    let new_lo = lo + shift;
    let new_hi = hi + shift;

    Some(EditorTextEdit {
        replace_range: block_end..block_end,
        replacement,
        next_selection: new_lo..new_hi,
        reversed,
    })
}

/// Delete the current line or all lines covered by the selection.
pub fn compute_delete_line(text: &str, sel_start: usize, sel_end: usize) -> Option<EditorTextEdit> {
    if text.is_empty() {
        return None;
    }
    let (lo, hi, _) = normalize_selection(text, sel_start, sel_end);
    let lines = split_line_spans(text);
    let (start_row, end_row) = selected_line_range(&lines, lo, hi);
    let caret_col = lo.saturating_sub(lines[start_row].start);

    if end_row + 1 < lines.len() {
        let del_start = lines[start_row].start;
        let del_end = lines[end_row + 1].start;
        let next_content = lines[end_row + 1].content(text);
        let target_col = next_content.floor_char_boundary(caret_col.min(next_content.len()));
        let next_caret = del_start + target_col;
        Some(EditorTextEdit {
            replace_range: del_start..del_end,
            replacement: String::new(),
            next_selection: next_caret..next_caret,
            reversed: false,
        })
    } else if start_row > 0 {
        let prev = lines[start_row - 1];
        let del_start = prev.content_end;
        let del_end = text.len();
        let prev_content = prev.content(text);
        let target_col = prev_content.floor_char_boundary(caret_col.min(prev_content.len()));
        let next_caret = prev.start + target_col;
        Some(EditorTextEdit {
            replace_range: del_start..del_end,
            replacement: String::new(),
            next_selection: next_caret..next_caret,
            reversed: false,
        })
    } else {
        Some(EditorTextEdit {
            replace_range: 0..text.len(),
            replacement: String::new(),
            next_selection: 0..0,
            reversed: false,
        })
    }
}

/// Move the current line or selected block of lines one line up or down.
pub fn compute_move_lines(
    text: &str,
    sel_start: usize,
    sel_end: usize,
    direction: MoveLineDirection,
) -> Option<EditorTextEdit> {
    let (lo, hi, reversed) = normalize_selection(text, sel_start, sel_end);
    let lines = split_line_spans(text);
    let (start_row, end_row) = selected_line_range(&lines, lo, hi);

    match direction {
        MoveLineDirection::Up => {
            if start_row == 0 {
                return None;
            }
            let above = lines[start_row - 1];
            let r_start = above.start;
            let r_end = lines[end_row].content_end;
            let above_content = above.content(text);
            let above_eol = &text[above.content_end..above.full_end];
            let block = &text[lines[start_row].start..lines[end_row].content_end];
            let replacement = format!("{block}{above_eol}{above_content}");
            let shift = above_content.len() + above_eol.len();
            let new_lo = lo.saturating_sub(shift);
            let new_hi = hi.saturating_sub(shift);
            Some(EditorTextEdit {
                replace_range: r_start..r_end,
                replacement,
                next_selection: new_lo..new_hi.max(new_lo),
                reversed,
            })
        }
        MoveLineDirection::Down => {
            if end_row + 1 >= lines.len() {
                return None;
            }
            let below = lines[end_row + 1];
            let r_start = lines[start_row].start;
            let r_end = below.content_end;
            let block = &text[lines[start_row].start..lines[end_row].content_end];
            let block_eol = &text[lines[end_row].content_end..lines[end_row].full_end];
            let below_content = below.content(text);
            let replacement = format!("{below_content}{block_eol}{block}");
            let shift = below_content.len() + block_eol.len();
            let new_total_len = text.len() - (r_end - r_start) + replacement.len();
            let new_lo = (lo + shift).min(new_total_len);
            let new_hi = (hi + shift).min(new_total_len);
            Some(EditorTextEdit {
                replace_range: r_start..r_end,
                replacement,
                next_selection: new_lo..new_hi.max(new_lo),
                reversed,
            })
        }
    }
}

/// Join the active line with the following line, or collapse all selected lines onto one line.
pub fn compute_join_lines(text: &str, sel_start: usize, sel_end: usize) -> Option<EditorTextEdit> {
    let (lo, hi, _) = normalize_selection(text, sel_start, sel_end);
    let lines = split_line_spans(text);
    let (start_row, mut end_row) = selected_line_range(&lines, lo, hi);
    let single_join = start_row == end_row;
    if single_join {
        if start_row + 1 >= lines.len() {
            return None;
        }
        end_row = start_row + 1;
    }

    let r_start = lines[start_row].start;
    let r_end = lines[end_row].content_end;
    let mut out = lines[start_row].content(text).trim_end().to_string();
    let mut join_caret = r_start + out.len();
    let mut recorded_first_join = false;

    for span in &lines[(start_row + 1)..=end_row] {
        let part = span.content(text).trim();
        if part.is_empty() {
            continue;
        }
        if !out.trim().is_empty() {
            if !recorded_first_join {
                join_caret = r_start + out.len();
                recorded_first_join = true;
            }
            out.push(' ');
        } else if !recorded_first_join {
            join_caret = r_start + out.len();
            recorded_first_join = true;
        }
        out.push_str(part);
    }

    if out == text[r_start..r_end] {
        return None;
    }

    let next_selection = if single_join {
        join_caret..join_caret
    } else {
        r_start..(r_start + out.len())
    };
    Some(EditorTextEdit {
        replace_range: r_start..r_end,
        replacement: out,
        next_selection,
        reversed: false,
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_range_at_offset(text: &str, offset: usize) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let safe = clamp_char_boundary(text, offset);
    let mut start = safe;
    while let Some(ch) = text[..start].chars().next_back() {
        if is_word_char(ch) {
            start -= ch.len_utf8();
        } else {
            break;
        }
    }
    let mut end = safe;
    while let Some(ch) = text[end..].chars().next() {
        if is_word_char(ch) {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    (start < end).then_some(start..end)
}

/// Transform the selected text (or identifier/word under cursor) between uppercase and lowercase.
pub fn compute_transform_case(
    text: &str,
    sel_start: usize,
    sel_end: usize,
    mode: CaseTransform,
) -> Option<EditorTextEdit> {
    let (lo, hi, reversed) = normalize_selection(text, sel_start, sel_end);
    let had_selection = lo < hi;
    let target = if had_selection {
        lo..hi
    } else {
        word_range_at_offset(text, lo)?
    };
    let slice = &text[target.clone()];
    let replacement = match mode {
        CaseTransform::Upper => slice.to_uppercase(),
        CaseTransform::Lower => slice.to_lowercase(),
        CaseTransform::Toggle => {
            let has_cased = slice.chars().any(|c| c.is_lowercase() || c.is_uppercase());
            if !has_cased {
                return None;
            }
            let has_lower = slice.chars().any(char::is_lowercase);
            if has_lower {
                slice.to_uppercase()
            } else {
                slice.to_lowercase()
            }
        }
    };
    if replacement == slice {
        return None;
    }

    let next_selection = if had_selection {
        target.start..(target.start + replacement.len())
    } else {
        let rel = lo.saturating_sub(target.start).min(replacement.len());
        let safe_rel = replacement.floor_char_boundary(rel);
        let caret = target.start + safe_rel;
        caret..caret
    };

    Some(EditorTextEdit {
        replace_range: target,
        replacement,
        next_selection,
        reversed: had_selection && reversed,
    })
}

/// Apply an [`EditorTextEdit`] to an editable [`EditorState`] as a single atomic undo step.
///
/// Respects `EditorState::is_editable()` so read-only / disabled editors are never mutated.
/// Returns `true` when the document changed.
pub fn apply_editor_text_edit(
    editor: &Entity<EditorState>,
    compute: impl FnOnce(&str, usize, usize) -> Option<EditorTextEdit>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let (editable, text, sel_start, sel_end) = {
        let st = editor.read(cx);
        if !st.is_editable() {
            return false;
        }
        let range = st.selected_range();
        let (s, e) = if st.is_selection_reversed() {
            (range.end, range.start)
        } else {
            (range.start, range.end)
        };
        (true, st.value().to_string(), s, e)
    };
    if !editable {
        return false;
    }
    let Some(edit) = compute(&text, sel_start, sel_end) else {
        return false;
    };
    editor.update(cx, |st, cx| {
        st.set_selected_range(edit.replace_range, cx);
        st.replace(edit.replacement, window, cx);
        st.set_selected_range_with_direction(edit.next_selection, edit.reversed, cx);
        st.focus(window, cx);
    });
    true
}

/// Open the built-in search or find-and-replace overlay on an [`EditorState`].
pub fn open_editor_search(editor: &Entity<EditorState>, replace_mode: bool, cx: &mut App) {
    editor.update(cx, |st, cx| {
        st.open_search(replace_mode, cx);
    });
}

/// Return the currently focused [`EditorState`] in `window`, if any.
pub fn focused_code_editor(window: &mut Window, cx: &mut App) -> Option<Entity<EditorState>> {
    match window.focused_input(cx)? {
        AnyInputState::Editor(ed) => Some(ed),
        _ => None,
    }
}

/// Open search/replace on the currently focused searchable input (`Editor`, `Textarea`, or `Input`).
/// Returns `true` if a focused searchable input handled the request.
pub fn open_search_on_focused_input(
    replace_mode: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(focused) = window.focused_input(cx) else {
        return false;
    };
    match focused {
        AnyInputState::Editor(ed) => {
            ed.update(cx, |st, cx| st.open_search(replace_mode, cx));
            true
        }
        AnyInputState::Textarea(ta) => {
            ta.update(cx, |st, cx| st.open_search(replace_mode, cx));
            true
        }
        AnyInputState::Input(inp) => {
            inp.update(cx, |st, cx| st.open_search(replace_mode, cx));
            true
        }
        AnyInputState::Otp(_) => false,
    }
}

/// Attach all standard SQL code-editor edit & find/replace action handlers to an element
/// wrapping an [`EditorState`] (used by Command Console, Programmable Object Source Editor, etc.).
///
/// Honors `AppState::has_blocking_overlay()` and `EditorState::is_editable()`.
pub fn bind_sql_editor_actions(
    element: Stateful<Div>,
    editor: Entity<EditorState>,
    app_state: Entity<AppState>,
) -> Stateful<Div> {
    let ed_lc = editor.clone();
    let st_lc = app_state.clone();
    let ed_bc = editor.clone();
    let st_bc = app_state.clone();
    let ed_find = editor.clone();
    let st_find = app_state.clone();
    let ed_rep = editor.clone();
    let st_rep = app_state.clone();
    let ed_dup = editor.clone();
    let st_dup = app_state.clone();
    let ed_del = editor.clone();
    let st_del = app_state.clone();
    let ed_up = editor.clone();
    let st_up = app_state.clone();
    let ed_dn = editor.clone();
    let st_dn = app_state.clone();
    let ed_join = editor.clone();
    let st_join = app_state.clone();
    let ed_case = editor;
    let st_case = app_state;

    element
        .on_action(move |_: &ToggleLineComment, window, cx| {
            if !st_lc.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(&ed_lc, compute_toggle_line_comment, window, cx);
            }
        })
        .on_action(move |_: &ToggleBlockComment, window, cx| {
            if !st_bc.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(&ed_bc, compute_toggle_block_comment, window, cx);
            }
        })
        .on_action(move |_: &FindInEditor, _, cx| {
            if !st_find.read(cx).has_blocking_overlay() {
                open_editor_search(&ed_find, false, cx);
            }
        })
        .on_action(move |_: &FindReplace, _, cx| {
            if !st_rep.read(cx).has_blocking_overlay() {
                open_editor_search(&ed_rep, true, cx);
            }
        })
        .on_action(move |_: &DuplicateLine, window, cx| {
            if !st_dup.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(&ed_dup, compute_duplicate_line_or_selection, window, cx);
            }
        })
        .on_action(move |_: &DeleteLine, window, cx| {
            if !st_del.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(&ed_del, compute_delete_line, window, cx);
            }
        })
        .on_action(move |_: &MoveLineUp, window, cx| {
            if !st_up.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(
                    &ed_up,
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Up),
                    window,
                    cx,
                );
            }
        })
        .on_action(move |_: &MoveLineDown, window, cx| {
            if !st_dn.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(
                    &ed_dn,
                    |t, s, e| compute_move_lines(t, s, e, MoveLineDirection::Down),
                    window,
                    cx,
                );
            }
        })
        .on_action(move |_: &JoinLines, window, cx| {
            if !st_join.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(&ed_join, compute_join_lines, window, cx);
            }
        })
        .on_action(move |_: &ToggleCase, window, cx| {
            if !st_case.read(cx).has_blocking_overlay() {
                apply_editor_text_edit(
                    &ed_case,
                    |t, s, e| compute_transform_case(t, s, e, CaseTransform::Toggle),
                    window,
                    cx,
                );
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_pure(text: &str, edit: &EditorTextEdit) -> String {
        let mut out = text.to_string();
        out.replace_range(edit.replace_range.clone(), &edit.replacement);
        out
    }

    #[test]
    fn toggle_line_comment_handles_single_multi_indent_blank_crlf_and_unicode() {
        // 1. Single line caret round-trip
        let s1 = "SELECT * FROM users";
        let e1 = compute_toggle_line_comment(s1, 6, 6).unwrap();
        let after1 = apply_pure(s1, &e1);
        assert_eq!(after1, "-- SELECT * FROM users");
        assert_eq!(e1.next_selection, 9..9);
        let e2 = compute_toggle_line_comment(&after1, 9, 9).unwrap();
        assert_eq!(apply_pure(&after1, &e2), s1);
        assert_eq!(e2.next_selection, 6..6);

        // 2. Multi-line batch comment aligns to minimum indent & skips blank lines
        let s2 = "  SELECT a\n    FROM users\n\n  WHERE name = '中文'";
        let e3 = compute_toggle_line_comment(s2, 2, s2.len()).unwrap();
        let after3 = apply_pure(s2, &e3);
        assert_eq!(
            after3,
            "  -- SELECT a\n  --   FROM users\n\n  -- WHERE name = '中文'"
        );
        // Second toggle cleanly uncomments back to original
        let e4 = compute_toggle_line_comment(&after3, e3.next_selection.start, e3.next_selection.end)
            .unwrap();
        assert_eq!(apply_pure(&after3, &e4), s2);

        // 3. Partial comments -> comments remaining lines instead of uncommenting
        let s3 = "-- SELECT 1\nSELECT 2";
        let e5 = compute_toggle_line_comment(s3, 0, s3.len()).unwrap();
        assert_eq!(apply_pure(s3, &e5), "-- -- SELECT 1\n-- SELECT 2");

        // 4. Triple-click selection ending at column 0 of next line excludes that trailing line
        let s4 = "SELECT 1\nSELECT 2\nSELECT 3";
        let e6 = compute_toggle_line_comment(s4, 0, 9).unwrap(); // "SELECT 1\n"
        assert_eq!(apply_pure(s4, &e6), "-- SELECT 1\nSELECT 2\nSELECT 3");

        // 5. Legacy `--foo` without space is still uncommented cleanly
        let s5 = "--SELECT 1\n--SELECT 2";
        let e7 = compute_toggle_line_comment(s5, 0, s5.len()).unwrap();
        assert_eq!(apply_pure(s5, &e7), "SELECT 1\nSELECT 2");

        // 6. Blank line inserts `-- ` and places caret right after it
        let e8 = compute_toggle_line_comment("  ", 2, 2).unwrap();
        assert_eq!(apply_pure("  ", &e8), "  -- ");
        assert_eq!(e8.next_selection, 5..5);

        // 7. CRLF preserved
        let s6 = "SELECT 1\r\nSELECT 2";
        let e9 = compute_toggle_line_comment(s6, 0, s6.len()).unwrap();
        assert_eq!(apply_pure(s6, &e9), "-- SELECT 1\r\n-- SELECT 2");
    }

    #[test]
    fn toggle_block_comment_wraps_unwraps_and_handles_adjacent_or_caret() {
        // 1. Wrap selection and unwrap back
        let s = "SELECT a, b FROM users";
        let lo = s.find("a, b").unwrap();
        let hi = lo + 4;
        let e1 = compute_toggle_block_comment(s, lo, hi).unwrap();
        let after1 = apply_pure(s, &e1);
        assert_eq!(after1, "SELECT /* a, b */ FROM users");
        assert_eq!(&after1[e1.next_selection.clone()], "/* a, b */");

        let e2 = compute_toggle_block_comment(&after1, e1.next_selection.start, e1.next_selection.end)
            .unwrap();
        assert_eq!(apply_pure(&after1, &e2), s);
        assert_eq!(&s[e2.next_selection.clone()], "a, b");

        // 2. Selection inside `/* a, b */` unwraps outer delimiters
        let inner_lo = after1.find("a, b").unwrap();
        let inner_hi = inner_lo + 4;
        let e3 = compute_toggle_block_comment(&after1, inner_lo, inner_hi).unwrap();
        assert_eq!(apply_pure(&after1, &e3), s);

        // 3. Two separate block comments selected together are wrapped, not falsely unwrapped
        let two = "/* a */ + /* b */";
        let e4 = compute_toggle_block_comment(two, 0, two.len()).unwrap();
        assert_eq!(apply_pure(two, &e4), "/* /* a */ + /* b */ */");

        // 4. Caret inside block comment unwraps it
        let e5 = compute_toggle_block_comment(&after1, inner_lo + 1, inner_lo + 1).unwrap();
        assert_eq!(apply_pure(&after1, &e5), s);

        // 5. Caret outside block comment inserts `/*  */` with caret centered
        let e6 = compute_toggle_block_comment("SELECT 1", 7, 7).unwrap();
        assert_eq!(apply_pure("SELECT 1", &e6), "SELECT /*  */1");
        assert_eq!(e6.next_selection, 10..10);

        // 6. `'/*'` string literal is NOT treated as enclosing comment
        let lit = "SELECT '/*' AS x";
        let pos = lit.find("/*").unwrap() + 1;
        let e7 = compute_toggle_block_comment(lit, pos, pos).unwrap();
        assert_eq!(apply_pure(lit, &e7), "SELECT '//*  */*' AS x");
    }

    #[test]
    fn duplicate_line_or_selection_handles_caret_inline_and_multiline() {
        // 1. Caret on line duplicates full line below and preserves column
        let s = "SELECT id\nFROM users";
        let e1 = compute_duplicate_line_or_selection(s, 7, 7).unwrap();
        let after1 = apply_pure(s, &e1);
        assert_eq!(after1, "SELECT id\nSELECT id\nFROM users");
        assert_eq!(e1.next_selection, 17..17);

        // 2. Single-line selection duplicates inline right after selection
        let e2 = compute_duplicate_line_or_selection("SELECT col", 7, 10).unwrap();
        assert_eq!(apply_pure("SELECT col", &e2), "SELECT colcol");
        assert_eq!(e2.next_selection, 10..13);

        // 3. Multi-line selection duplicates whole block cleanly without joining lines
        let s3 = "SELECT 1\nSELECT 2\nSELECT 3";
        let e3 = compute_duplicate_line_or_selection(s3, 2, 14).unwrap();
        assert_eq!(
            apply_pure(s3, &e3),
            "SELECT 1\nSELECT 2\nSELECT 1\nSELECT 2\nSELECT 3"
        );
    }

    #[test]
    fn delete_line_handles_first_middle_last_and_multiline() {
        let s = "line1\nline2\nline3";
        let e1 = compute_delete_line(s, 8, 8).unwrap(); // middle line
        assert_eq!(apply_pure(s, &e1), "line1\nline3");
        assert_eq!(e1.next_selection, 8..8);

        let e2 = compute_delete_line(s, 14, 14).unwrap(); // last line removes preceding newline
        assert_eq!(apply_pure(s, &e2), "line1\nline2");
        assert_eq!(e2.next_selection, 8..8);

        let e3 = compute_delete_line("only", 2, 2).unwrap();
        assert_eq!(apply_pure("only", &e3), "");
        assert_eq!(e3.next_selection, 0..0);

        assert!(compute_delete_line("", 0, 0).is_none());
    }

    #[test]
    fn move_lines_up_and_down_preserve_selection_and_boundaries() {
        let s = "a\nb\nc";
        assert!(compute_move_lines(s, 0, 0, MoveLineDirection::Up).is_none());
        assert!(compute_move_lines(s, 4, 4, MoveLineDirection::Down).is_none());

        // Move single line down then up
        let down = compute_move_lines(s, 1, 1, MoveLineDirection::Down).unwrap();
        let after_down = apply_pure(s, &down);
        assert_eq!(after_down, "b\na\nc");
        assert_eq!(down.next_selection, 3..3);

        let up = compute_move_lines(
            &after_down,
            down.next_selection.start,
            down.next_selection.end,
            MoveLineDirection::Up,
        )
        .unwrap();
        assert_eq!(apply_pure(&after_down, &up), s);
        assert_eq!(up.next_selection, 1..1);

        // Move multi-line block with triple-click trailing newline
        let multi = "l1\nl2\nl3\nl4\n";
        let e = compute_move_lines(multi, 3, 9, MoveLineDirection::Up).unwrap(); // "l2\nl3\n"
        let moved = apply_pure(multi, &e);
        assert_eq!(moved, "l2\nl3\nl1\nl4\n");
        assert_eq!(&moved[e.next_selection.clone()], "l2\nl3\n");
    }

    #[test]
    fn join_lines_merges_adjacent_or_selected_lines() {
        let s = "SELECT a,  \n   b,\n   c\nFROM t";
        let e1 = compute_join_lines(s, 2, 2).unwrap();
        assert_eq!(apply_pure(s, &e1), "SELECT a, b,\n   c\nFROM t");

        let e2 = compute_join_lines(s, 0, 20).unwrap(); // lines 0..=2
        assert_eq!(apply_pure(s, &e2), "SELECT a, b, c\nFROM t");

        assert!(compute_join_lines("single", 0, 0).is_none());
    }

    #[test]
    fn transform_case_toggles_selection_or_word_under_cursor() {
        // Caret inside lowercase word -> uppercase -> lowercase
        let s = "select * from users";
        let e1 = compute_transform_case(s, 2, 2, CaseTransform::Toggle).unwrap();
        let after1 = apply_pure(s, &e1);
        assert_eq!(after1, "SELECT * from users");
        assert_eq!(e1.next_selection, 2..2);

        let e2 = compute_transform_case(&after1, 2, 2, CaseTransform::Toggle).unwrap();
        assert_eq!(apply_pure(&after1, &e2), s);

        // Mixed-case selection toggles to uppercase first
        let m = "Select user_Name";
        let e3 = compute_transform_case(m, 0, m.len(), CaseTransform::Toggle).unwrap();
        assert_eq!(apply_pure(m, &e3), "SELECT USER_NAME");

        // Explicit Upper / Lower modes
        let e4 = compute_transform_case("SELECT 1", 0, 6, CaseTransform::Lower).unwrap();
        assert_eq!(apply_pure("SELECT 1", &e4), "select 1");

        // Non-cased text returns None
        assert!(compute_transform_case("12345", 0, 5, CaseTransform::Toggle).is_none());
    }
}
