//! Pure viewport- and element-clamped coordinate calculation for the hidden IME `<textarea>`.

/// Axis-aligned rectangle in CSS / logical window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RectF64 {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl RectF64 {
    pub(crate) const fn new(left: f64, top: f64, width: f64, height: f64) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }

    pub(crate) fn is_finite(self) -> bool {
        self.left.is_finite()
            && self.top.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }
}

/// Maps logical GPUI caret/composition bounds into viewport-fixed CSS pixel
/// coordinates `(left, top, height)` for the hidden IME `<textarea>`.
///
/// When `element` (the focused input/editor's visible bounding box) is known,
/// the logical caret anchor is first clamped inside `element` so scrolling a
/// focused line out of the editor's top/bottom/left/right edge never lets the
/// IME candidate window drift over surrounding toolbars or panes. The result
/// is then translated by `canvas` origin and clamped strictly inside the
/// browser viewport to prevent overflow/scrollbars.
pub(crate) fn clamp_ime_rect(
    caret: RectF64,
    element: Option<RectF64>,
    canvas_left: f64,
    canvas_top: f64,
    viewport_w: f64,
    viewport_h: f64,
) -> Option<(i32, i32, i32)> {
    if !caret.left.is_finite()
        || !caret.top.is_finite()
        || !caret.height.is_finite()
        || !canvas_left.is_finite()
        || !canvas_top.is_finite()
    {
        return None;
    }

    let vw = if viewport_w.is_finite() && viewport_w > 0.0 {
        viewport_w
    } else {
        1.0
    };
    let vh = if viewport_h.is_finite() && viewport_h > 0.0 {
        viewport_h
    } else {
        1.0
    };

    let max_height = (vh - 1.0).max(16.0);
    let mut height = if caret.height > 0.0 {
        caret.height.clamp(16.0, max_height)
    } else {
        20.0_f64.min(max_height)
    };

    let mut logical_x = caret.left;
    let mut logical_y = caret.top;

    if let Some(el) = element
        && el.is_finite()
        && el.width > 0.0
        && el.height > 0.0
    {
        height = height.min(el.height.max(16.0));
        let max_el_x = (el.left + el.width - 1.0).max(el.left);
        let max_el_y = (el.top + el.height - height).max(el.top);
        logical_x = logical_x.clamp(el.left, max_el_x);
        logical_y = logical_y.clamp(el.top, max_el_y);
    }

    let max_left = (vw - 2.0).max(0.0);
    let max_top = (vh - height).max(0.0);
    let left = (canvas_left + logical_x).clamp(0.0, max_left);
    let top = (canvas_top + logical_y).clamp(0.0, max_top);

    Some((
        left.round() as i32,
        top.round() as i32,
        height.round() as i32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_caret_inside_element_and_viewport_unchanged() {
        let editor = RectF64::new(280.0, 148.0, 1140.0, 190.0);
        let caret = RectF64::new(515.0, 232.0, 2.0, 21.0);
        assert_eq!(
            clamp_ime_rect(caret, Some(editor), 0.0, 0.0, 1440.0, 900.0),
            Some((515, 232, 21))
        );
    }

    #[test]
    fn clamps_caret_scrolled_above_and_below_editor_bounds() {
        let editor = RectF64::new(280.0, 148.0, 1140.0, 190.0);

        // Focused line scrolled above top edge of editor into toolbar area.
        let scrolled_up = RectF64::new(499.0, 86.0, 2.0, 21.0);
        assert_eq!(
            clamp_ime_rect(scrolled_up, Some(editor), 0.0, 0.0, 1440.0, 900.0),
            Some((499, 148, 21))
        );

        // Focused line scrolled below bottom edge of editor into result grid.
        let scrolled_down = RectF64::new(499.0, 412.0, 2.0, 21.0);
        assert_eq!(
            clamp_ime_rect(scrolled_down, Some(editor), 0.0, 0.0, 1440.0, 900.0),
            Some((499, 317, 21)) // 148 + 190 - 21 = 317
        );
    }

    #[test]
    fn clamps_horizontal_overflow_and_applies_canvas_offset_with_viewport_bounds() {
        let input = RectF64::new(460.0, 420.0, 500.0, 32.0);

        // Caret scrolled past left & right edges of single-line input.
        let left_out = RectF64::new(410.0, 427.0, 1.0, 20.0);
        assert_eq!(
            clamp_ime_rect(left_out, Some(input), 12.0, 8.0, 1440.0, 900.0),
            Some((472, 435, 20))
        );

        let right_out = RectF64::new(1050.0, 427.0, 1.0, 20.0);
        assert_eq!(
            clamp_ime_rect(right_out, Some(input), 12.0, 8.0, 1440.0, 900.0),
            Some((971, 435, 20)) // 460 + 500 - 1 + 12 = 971
        );

        // Viewport clamping still protects against off-screen canvas offsets.
        let near_edge = RectF64::new(900.0, 880.0, 1.0, 24.0);
        assert_eq!(
            clamp_ime_rect(near_edge, None, 600.0, 50.0, 1440.0, 900.0),
            Some((1438, 876, 24))
        );
    }

    #[test]
    fn rejects_non_finite_coordinates() {
        let bad = RectF64::new(f64::NAN, 100.0, 1.0, 20.0);
        assert_eq!(clamp_ime_rect(bad, None, 0.0, 0.0, 1440.0, 900.0), None);
    }
}
