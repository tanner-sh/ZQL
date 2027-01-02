//! Pure selection-aware UTF-16 diff calculation for importing browser `<textarea>`
//! `input` events from [`crate::ime_mirror::ImeMirror`] into GPUI.
//!
//! When the mirror element holds a non-empty selection `[sel_start, sel_end)` and the
//! browser replaces it directly (without a separate backspace) with text that shares a
//! prefix or suffix with the selected text, an unclamped prefix/suffix diff would creep
//! inside `[sel_start, sel_end)`. Because the app always replaces at least
//! `[sel_start, sel_end)` via `replace_text_in_range(sel_start - removed_before .. sel_end + removed_after, inserted_text)`,
//! any prefix exceeding `sel_start` or suffix exceeding `old_len - sel_end` would silently
//! swallow characters. Clamping the untouched prefix and suffix strictly outside
//! `[sel_start, sel_end)` (and never splitting UTF-16 surrogate pairs) guarantees an exact
//! algebraic roundtrip for every edit shape.

/// Relative edit shape imported from an `ImeMirror` `input` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImeInputDiff {
    pub(crate) removed_before_selection: usize,
    pub(crate) removed_after_selection: usize,
    pub(crate) inserted_text: String,
}

const fn is_high_surrogate(unit: u16) -> bool {
    matches!(unit, 0xD800..=0xDBFF)
}

const fn is_low_surrogate(unit: u16) -> bool {
    matches!(unit, 0xDC00..=0xDFFF)
}

/// Computes the exact edit shape relative to `stored_selection` (element-local UTF-16
/// offsets, normalized if reversed or out-of-bounds) that transforms `old_value` into
/// `new_value`.
///
/// Returns `None` only when the edit is a true no-op (collapsed selection with no text
/// change).
pub(crate) fn compute_ime_input_diff(
    old_value: &str,
    new_value: &str,
    stored_selection: (u32, u32),
    post_edit_caret: Option<usize>,
) -> Option<ImeInputDiff> {
    let old_units: Vec<u16> = old_value.encode_utf16().collect();
    let new_units: Vec<u16> = new_value.encode_utf16().collect();
    let old_len = old_units.len();
    let new_len = new_units.len();

    let raw_start = (stored_selection.0 as usize).min(old_len);
    let raw_end = (stored_selection.1 as usize).min(old_len);
    let (sel_start, sel_end) = if raw_start <= raw_end {
        (raw_start, raw_end)
    } else {
        (raw_end, raw_start)
    };

    if old_units == new_units && sel_start == sel_end {
        return None;
    }

    // Never allow the untouched prefix or suffix to intrude into `[sel_start, sel_end)` so
    // replacing a non-empty selection with prefix/suffix-overlapping text replaces the whole
    // selection atomically and never swallows shared characters.
    let max_prefix = sel_start.min(new_len);
    let max_suffix = (old_len - sel_end).min(new_len);

    // Anchor the untouched suffix at the browser's post-edit caret when valid within
    // `max_suffix`; otherwise fall back to greedy suffix matching clamped to `max_suffix`.
    let anchored_suffix_length = post_edit_caret
        .filter(|&caret| caret <= new_len)
        .map(|caret| new_len - caret)
        .filter(|&suffix_length| {
            suffix_length <= max_suffix
                && old_units[old_len - suffix_length..] == new_units[new_len - suffix_length..]
        });
    let mut suffix_length = anchored_suffix_length.unwrap_or_else(|| {
        old_units
            .iter()
            .rev()
            .zip(new_units.iter().rev())
            .take(max_suffix)
            .take_while(|(old_unit, new_unit)| old_unit == new_unit)
            .count()
    });
    // Never start the preserved suffix on a lone low surrogate (mid UTF-16 surrogate pair).
    if suffix_length > 0 && is_low_surrogate(old_units[old_len - suffix_length]) {
        suffix_length -= 1;
    }

    let prefix_cap = max_prefix
        .min(old_len - suffix_length)
        .min(new_len - suffix_length);
    let mut prefix_length = old_units
        .iter()
        .zip(&new_units)
        .take(prefix_cap)
        .take_while(|(old_unit, new_unit)| old_unit == new_unit)
        .count();
    // Never end the preserved prefix on a lone high surrogate (mid UTF-16 surrogate pair).
    if prefix_length > 0 && is_high_surrogate(old_units[prefix_length - 1]) {
        prefix_length -= 1;
    }

    let replaced_old_end = old_len - suffix_length;
    let removed_before_selection = sel_start.saturating_sub(prefix_length);
    let removed_after_selection = replaced_old_end.saturating_sub(sel_end);
    let inserted_slice = &new_units[prefix_length..new_len - suffix_length];

    if sel_start == sel_end
        && removed_before_selection == 0
        && removed_after_selection == 0
        && inserted_slice.is_empty()
    {
        return None;
    }

    Some(ImeInputDiff {
        removed_before_selection,
        removed_after_selection,
        inserted_text: String::from_utf16_lossy(inserted_slice),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates GPUI's `handler.replace_text_in_range(Some(range), &diff.inserted_text)`
    /// on UTF-16 code units so every test verifies the exact end-to-end resulting document.
    fn apply_diff(old_value: &str, stored_selection: (u32, u32), diff: &ImeInputDiff) -> String {
        let old_units: Vec<u16> = old_value.encode_utf16().collect();
        let raw_start = (stored_selection.0 as usize).min(old_units.len());
        let raw_end = (stored_selection.1 as usize).min(old_units.len());
        let (sel_start, sel_end) = if raw_start <= raw_end {
            (raw_start, raw_end)
        } else {
            (raw_end, raw_start)
        };
        let range_start = sel_start.saturating_sub(diff.removed_before_selection);
        let range_end = (sel_end + diff.removed_after_selection).min(old_units.len());
        let mut out = Vec::new();
        out.extend_from_slice(&old_units[..range_start]);
        out.extend(diff.inserted_text.encode_utf16());
        out.extend_from_slice(&old_units[range_end..]);
        String::from_utf16(&out).expect("result must be valid UTF-16 without split surrogates")
    }

    #[test]
    fn select_all_replaced_with_shared_prefix_does_not_swallow_prefix() {
        // Select all "admin" and replace directly with "admin123"
        for caret in [Some(8), None] {
            let diff = compute_ime_input_diff("admin", "admin123", (0, 5), caret)
                .expect("edit should be emitted");
            assert_eq!(diff.removed_before_selection, 0);
            assert_eq!(diff.removed_after_selection, 0);
            assert_eq!(diff.inserted_text, "admin123");
            assert_eq!(apply_diff("admin", (0, 5), &diff), "admin123");
        }

        // Select all "hello world" and replace directly with shorter shared prefix "hello"
        for caret in [Some(5), None] {
            let diff = compute_ime_input_diff("hello world", "hello", (0, 11), caret)
                .expect("edit should be emitted");
            assert_eq!(diff.removed_before_selection, 0);
            assert_eq!(diff.removed_after_selection, 0);
            assert_eq!(diff.inserted_text, "hello");
            assert_eq!(apply_diff("hello world", (0, 11), &diff), "hello");
        }
    }

    #[test]
    fn middle_selection_replaced_with_shared_prefix_or_suffix() {
        // "foo [bar] baz" -> "foo bar_new baz" (shared prefix inside selection)
        for sel in [(4, 7), (7, 4)] {
            for caret in [Some(11), None] {
                let diff =
                    compute_ime_input_diff("foo bar baz", "foo bar_new baz", sel, caret)
                        .expect("edit should be emitted");
                assert_eq!(diff.removed_before_selection, 0);
                assert_eq!(diff.removed_after_selection, 0);
                assert_eq!(diff.inserted_text, "bar_new");
                assert_eq!(apply_diff("foo bar baz", sel, &diff), "foo bar_new baz");
            }
        }

        // "foo [bar] baz" -> "foo new_bar baz" (shared suffix inside selection)
        for sel in [(4, 7), (7, 4)] {
            for caret in [Some(11), None] {
                let diff =
                    compute_ime_input_diff("foo bar baz", "foo new_bar baz", sel, caret)
                        .expect("edit should be emitted");
                assert_eq!(diff.removed_before_selection, 0);
                assert_eq!(diff.removed_after_selection, 0);
                assert_eq!(diff.inserted_text, "new_bar");
                assert_eq!(apply_diff("foo bar baz", sel, &diff), "foo new_bar baz");
            }
        }
    }

    #[test]
    fn cjk_multibyte_and_utf16_surrogate_pair_selection_and_caret_edits() {
        // CJK select-all shared prefix replacement (e.g. inline table cell edit)
        let old_cjk = "許家豪";
        let new_cjk = "許家豪-Web编辑已提交";
        let old_len = old_cjk.encode_utf16().count() as u32;
        let new_len = new_cjk.encode_utf16().count();
        let diff = compute_ime_input_diff(old_cjk, new_cjk, (0, old_len), Some(new_len))
            .expect("edit should be emitted");
        assert_eq!(diff.inserted_text, new_cjk);
        assert_eq!(apply_diff(old_cjk, (0, old_len), &diff), new_cjk);

        // CJK Extension B surrogate pair ("𠀀" = 2 UTF-16 units) + BMP CJK selected replacement
        let old_ext = "𠀀测试";
        let new_ext = "𠀀测试-更新";
        let ext_old_len = old_ext.encode_utf16().count() as u32; // 4 UTF-16 units
        assert_eq!(ext_old_len, 4);
        let diff = compute_ime_input_diff(
            old_ext,
            new_ext,
            (0, ext_old_len),
            Some(new_ext.encode_utf16().count()),
        )
        .expect("edit should be emitted");
        assert_eq!(diff.inserted_text, new_ext);
        assert_eq!(apply_diff(old_ext, (0, ext_old_len), &diff), new_ext);

        // Emoji surrogate pairs sharing high surrogate 0xD83D ("😀" -> "😁")
        // 1) Selected replacement
        let diff_sel = compute_ime_input_diff("😀", "😁", (0, 2), Some(2)).unwrap();
        assert_eq!(diff_sel.inserted_text, "😁");
        assert_eq!(apply_diff("😀", (0, 2), &diff_sel), "😁");

        // 2) Collapsed caret right after "😀" replaced by "😁" must not split surrogate pair
        let diff_caret = compute_ime_input_diff("a😀b", "a😁b", (3, 3), Some(3)).unwrap();
        assert_eq!(diff_caret.removed_before_selection, 2);
        assert_eq!(diff_caret.removed_after_selection, 0);
        assert_eq!(diff_caret.inserted_text, "😁");
        assert!(!diff_caret.inserted_text.contains('\u{FFFD}'));
        assert_eq!(apply_diff("a😀b", (3, 3), &diff_caret), "a😁b");

        // 3) Middle selection containing surrogate pair with shared prefix & suffix
        let mid_old = "前😀中后"; // UTF-16: 前(0) 😀(1..3) 中(3) 后(4)
        let mid_new = "前😀中_新后";
        let diff_mid = compute_ime_input_diff(mid_old, mid_new, (1, 4), Some(6)).unwrap();
        assert_eq!(diff_mid.inserted_text, "😀中_新");
        assert_eq!(apply_diff(mid_old, (1, 4), &diff_mid), mid_new);
    }

    #[test]
    fn collapsed_caret_insert_backspace_delete_autocorrect_and_noop() {
        // Normal insert at collapsed caret
        let ins = compute_ime_input_diff("你好", "你世好", (1, 1), Some(2)).unwrap();
        assert_eq!(ins.removed_before_selection, 0);
        assert_eq!(ins.removed_after_selection, 0);
        assert_eq!(ins.inserted_text, "世");
        assert_eq!(apply_diff("你好", (1, 1), &ins), "你世好");

        // Ambiguous prefix/suffix insertion anchored by post-edit caret
        let ambig = compute_ime_input_diff("a pact", "a pactor pact", (2, 2), Some(9)).unwrap();
        assert_eq!(ambig.removed_before_selection, 0);
        assert_eq!(ambig.removed_after_selection, 0);
        assert_eq!(ambig.inserted_text, "pactor ");
        assert_eq!(apply_diff("a pact", (2, 2), &ambig), "a pactor pact");

        // Backspace before caret
        let bs = compute_ime_input_diff("你好", "你", (2, 2), Some(1)).unwrap();
        assert_eq!(bs.removed_before_selection, 1);
        assert_eq!(bs.removed_after_selection, 0);
        assert_eq!(bs.inserted_text, "");
        assert_eq!(apply_diff("你好", (2, 2), &bs), "你");

        // Forward delete after caret
        let del = compute_ime_input_diff("你好", "你", (1, 1), Some(1)).unwrap();
        assert_eq!(del.removed_before_selection, 0);
        assert_eq!(del.removed_after_selection, 1);
        assert_eq!(del.inserted_text, "");
        assert_eq!(apply_diff("你好", (1, 1), &del), "你");

        // Autocorrect replacing word before caret
        let ac = compute_ime_input_diff("teh ", "the ", (4, 4), Some(4)).unwrap();
        assert_eq!(apply_diff("teh ", (4, 4), &ac), "the ");

        // Post-composition style multi-char insertion
        let comp =
            compute_ime_input_diff("SELECT  FROM t", "SELECT 订单编号 FROM t", (7, 7), Some(11))
                .unwrap();
        assert_eq!(comp.removed_before_selection, 0);
        assert_eq!(comp.removed_after_selection, 0);
        assert_eq!(comp.inserted_text, "订单编号");
        assert_eq!(
            apply_diff("SELECT  FROM t", (7, 7), &comp),
            "SELECT 订单编号 FROM t"
        );

        // Replacing non-empty selection with identical text collapses selection cleanly
        let same_sel = compute_ime_input_diff("admin", "admin", (0, 5), Some(5)).unwrap();
        assert_eq!(same_sel.inserted_text, "admin");
        assert_eq!(apply_diff("admin", (0, 5), &same_sel), "admin");

        // True no-op on collapsed caret returns None
        assert_eq!(compute_ime_input_diff("admin", "admin", (5, 5), Some(5)), None);
    }

    #[test]
    fn exhaustive_roundtrip_identity_holds_for_all_selection_and_edit_shapes() {
        let cases: &[(&str, (u32, u32), &str, Option<usize>)] = &[
            ("abc", (0, 3), "abcdef", Some(6)),
            ("abc", (0, 3), "ab", Some(2)),
            ("abc", (0, 3), "", Some(0)),
            ("abc", (3, 0), "zabc", Some(4)),
            ("abc", (1, 2), "abbcc", None),
            ("aaaa", (1, 3), "aaa", Some(2)),
            ("aaaa", (1, 3), "aaaaa", Some(4)),
            ("foo bar baz", (4, 7), "foo bar baz", Some(7)),
            ("foo bar baz", (4, 7), "foo  baz", Some(4)),
            ("中文测试文本", (2, 4), "中文测试扩展文本", Some(6)),
            ("中文测试文本", (2, 4), "中文扩展测试文本", None),
            ("a😀😀b", (1, 5), "a😀😁b", Some(5)),
            ("a😀😀b", (1, 3), "a😀😀😀b", Some(5)),
            ("", (0, 0), "新输入", Some(3)),
            ("旧内容", (0, 3), "", Some(0)),
        ];

        for &(old, sel, new, caret) in cases {
            if let Some(diff) = compute_ime_input_diff(old, new, sel, caret) {
                assert_eq!(
                    apply_diff(old, sel, &diff),
                    new,
                    "roundtrip mismatch for old={old:?}, sel={sel:?}, new={new:?}, caret={caret:?}, diff={diff:?}"
                );
            } else {
                assert_eq!(old, new);
            }
        }
    }
}
