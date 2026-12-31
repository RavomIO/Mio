//! Fixed-width terminal cell layout with bounded trailing-space borrowing.
//!
//! When a wide glyph (such as a CJK ideograph) sits in a fixed-width terminal grid cell followed
//! by one or more ASCII spaces (`' '`), it may borrow those adjacent spaces up to an explicit
//! limit, clamped to the end of the row and the next non-space cell. Narrow and normal-width
//! characters stay centered inside their own cell.

use crate::IRect;
use crate::font::{TextFont, draw_text_line};
use crate::pixel::Color;
use crate::surface::{Canvas, ClippedCanvas};

/// Clamps an explicit trailing-space borrow request for cell `col` in `row`.
///
/// The returned count never exceeds `requested`, never runs past the end of `row`,
/// and stops immediately before the first non-space character after `col`.
#[inline]
pub fn clamped_space_borrow(row: &[char], col: usize, requested: usize) -> usize {
    if requested == 0 || col >= row.len() {
        return 0;
    }
    let mut borrowed = 0usize;
    let mut idx = col.saturating_add(1);
    while borrowed < requested && idx < row.len() {
        if row[idx] != ' ' {
            break;
        }
        borrowed += 1;
        idx += 1;
    }
    borrowed
}

/// Computes total pixel width of a cell plus its `borrowed_spaces` trailing cells.
#[inline]
pub const fn cell_span_width(cell_w: i32, borrowed_spaces: usize) -> i32 {
    if cell_w <= 0 {
        return 0;
    }
    let span_cells = (borrowed_spaces as i32).saturating_add(1);
    cell_w.saturating_mul(span_cells)
}

/// Computes `(draw_x, clip_rect)` for a glyph in `col` with `borrowed_spaces` trailing cells.
///
/// - Normal / narrow glyphs (`glyph_adv <= cell_w`) remain centered in their own cell.
/// - Wide glyphs (`glyph_adv > cell_w`) left-align at `cell_x` so they expand into borrowed
///   trailing spaces, while `clip_rect` guarantees they never overwrite the next non-space cell.
#[inline]
pub fn glyph_draw_offset_and_clip(
    origin_x: i32,
    row_y: i32,
    col: usize,
    cell_w: i32,
    cell_h: i32,
    glyph_adv: i32,
    borrowed_spaces: usize,
) -> (i32, IRect) {
    let cell_x = origin_x.saturating_add((col as i32).saturating_mul(cell_w));
    let span_w = cell_span_width(cell_w, borrowed_spaces);
    let clip = IRect::new(cell_x, row_y, span_w, cell_h);
    let draw_x = if glyph_adv <= cell_w {
        cell_x.saturating_add((cell_w - glyph_adv) / 2)
    } else {
        cell_x
    };
    (draw_x, clip)
}

/// Draws a fixed-width terminal row onto `canvas`, allowing wide glyphs to borrow up to
/// `requested_borrow` adjacent trailing spaces (clamped to row end and next non-space).
///
/// Clears the row background first so previously borrowed ink is erased cleanly when a
/// trailing space turns into a non-space character or a wide glyph is removed.
#[allow(clippy::too_many_arguments)]
pub fn draw_term_row<C: Canvas + ?Sized>(
    canvas: &mut C,
    font: &dyn TextFont,
    origin_x: i32,
    row_y: i32,
    cell_w: i32,
    cell_h: i32,
    row: &[char],
    requested_borrow: u8,
    fg: Color,
    bg: Color,
) -> IRect {
    if row.is_empty() || cell_w <= 0 || cell_h <= 0 {
        return IRect::EMPTY;
    }
    let row_w = cell_w.saturating_mul(row.len() as i32);
    let row_rect = IRect::new(origin_x, row_y, row_w, cell_h);
    canvas.fill_rect(row_rect, bg);

    let mut utf8_buf = [0u8; 4];
    for (col, &ch) in row.iter().enumerate() {
        if ch == ' ' {
            continue;
        }
        let adv = font.char_advance(ch);
        let borrowed = if adv > cell_w {
            clamped_space_borrow(row, col, requested_borrow as usize)
        } else {
            0
        };
        let (draw_x, clip) =
            glyph_draw_offset_and_clip(origin_x, row_y, col, cell_w, cell_h, adv, borrowed);
        let mut clipped = ClippedCanvas::new(canvas, clip);
        let s = ch.encode_utf8(&mut utf8_buf);
        draw_text_line(font, &mut clipped, draw_x, row_y, s, fg, None);
    }
    row_rect
}

/// Computes the minimal dirty [`IRect`] when a terminal row updates from `prev` to `next`,
/// accounting for borrowed trailing spaces so old wide-glyph ink is always invalidated.
pub fn diff_term_row_damage(
    prev: &[char],
    next: &[char],
    origin_x: i32,
    row_y: i32,
    cell_w: i32,
    cell_h: i32,
    requested_borrow: u8,
) -> Option<IRect> {
    if cell_w <= 0 || cell_h <= 0 {
        return None;
    }
    let len = prev.len().max(next.len());
    if len == 0 {
        return None;
    }
    let mut dirty = IRect::EMPTY;
    let req = requested_borrow as usize;
    for col in 0..len {
        let a = prev.get(col).copied().unwrap_or(' ');
        let b = next.get(col).copied().unwrap_or(' ');
        if a != b {
            let b_prev = clamped_space_borrow(prev, col, req);
            let b_next = clamped_space_borrow(next, col, req);
            let span_w = cell_span_width(cell_w, b_prev.max(b_next));
            let cell_x = origin_x.saturating_add((col as i32).saturating_mul(cell_w));
            dirty = dirty.union(IRect::new(cell_x, row_y, span_w, cell_h));
        }
    }
    (!dirty.is_empty()).then_some(dirty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{Pixel, Rgb565};
    use crate::surface::StripBuffer;

    struct MockMixedFont;

    impl TextFont for MockMixedFont {
        fn line_height(&self) -> i32 {
            8
        }
        fn ascent(&self) -> i32 {
            7
        }
        fn char_advance(&self, ch: char) -> i32 {
            match ch {
                '0'..='9' => 4,
                ' ' => 6,
                c if c.is_ascii() => 6,
                _ => 12,
            }
        }
        fn draw_line_dyn(
            &self,
            canvas: &mut dyn Canvas,
            x: i32,
            y: i32,
            text: &str,
            fg: Color,
            _bg: Option<Color>,
        ) -> IRect {
            let mut w = 0i32;
            for ch in text.chars() {
                let adv = self.char_advance(ch);
                let rect = IRect::new(x + w, y, adv, 6);
                canvas.fill_rect(rect, fg);
                w += adv;
            }
            IRect::new(x, y, w, 6)
        }
    }

    #[test]
    fn borrow_clamps_to_row_end_and_next_non_space() {
        let row = ['中', ' ', ' ', 'A', ' '];
        assert_eq!(clamped_space_borrow(&row, 0, 1), 1);
        assert_eq!(clamped_space_borrow(&row, 0, 2), 2);
        assert_eq!(clamped_space_borrow(&row, 0, 5), 2);
        assert_eq!(clamped_space_borrow(&row, 3, 5), 1);
        assert_eq!(clamped_space_borrow(&row, 4, 5), 0);
        assert_eq!(clamped_space_borrow(&row, 10, 2), 0);
    }

    #[test]
    fn mixed_ascii_cjk_narrow_digits_do_not_overwrite_next_char() {
        let font = MockMixedFont;
        let cell_w = 6;
        let cell_h = 8;
        let fg = Color::WHITE;
        let bg = Color::BLACK;
        let fg_px = Rgb565::from_color(fg);
        let bg_px = Rgb565::from_color(bg);

        // CJK followed by one space and '1' (narrow digit)
        let row = ['中', ' ', '1'];
        let mut raw = [Rgb565::default(); 18 * 8];
        let dirty = {
            let mut buf = StripBuffer::new(IRect::new(0, 0, 18, 8), &mut raw).unwrap();
            draw_term_row(&mut buf, &font, 0, 0, cell_w, cell_h, &row, 2, fg, bg)
        };
        assert_eq!(dirty, IRect::new(0, 0, 18, 8));

        // CJK borrows exactly 1 space -> occupies x in [0, 12).
        for (x, &px) in raw[..12].iter().enumerate() {
            assert_eq!(px, fg_px, "expected CJK ink at x={x}");
        }
        // Narrow digit '1' (adv 4) is centered in cell 2 ([12, 18)) -> ink at [13, 17).
        assert_eq!(raw[12], bg_px);
        for (x, &px) in raw[13..17].iter().enumerate() {
            assert_eq!(px, fg_px, "expected digit ink at x={}", x + 13);
        }
        assert_eq!(raw[17], bg_px);
    }

    #[test]
    fn space_becoming_content_clears_old_ink_and_last_column_clips() {
        let font = MockMixedFont;
        let cell_w = 6;
        let cell_h = 8;
        let fg = Color::WHITE;
        let bg = Color::BLACK;
        let fg_px = Rgb565::from_color(fg);
        let bg_px = Rgb565::from_color(bg);

        let prev = ['中', ' '];
        let next = ['中', 'A'];
        let mut raw = [Rgb565::default(); 12 * 8];

        {
            let mut buf = StripBuffer::new(IRect::new(0, 0, 12, 8), &mut raw).unwrap();
            draw_term_row(&mut buf, &font, 0, 0, cell_w, cell_h, &prev, 2, fg, bg);
        }
        for &px in &raw[..12] {
            assert_eq!(px, fg_px);
        }

        // Dirty rect covers cell 1 and stops at row end.
        let dmg = diff_term_row_damage(&prev, &next, 0, 0, cell_w, cell_h, 2);
        assert_eq!(dmg, Some(IRect::new(6, 0, 6, 8)));

        // Redrawing with 'A' in col 1 clips '中' to [0, 6) and renders 'A' cleanly in [6, 12).
        {
            let mut buf = StripBuffer::new(IRect::new(0, 0, 12, 8), &mut raw).unwrap();
            draw_term_row(&mut buf, &font, 0, 0, cell_w, cell_h, &next, 2, fg, bg);
        }
        assert_eq!(raw[5], fg_px);
        assert_eq!(raw[6], fg_px);

        // Last column CJK with no trailing spaces clips strictly to [6, 12).
        let last_col = [' ', '中'];
        {
            let mut buf = StripBuffer::new(IRect::new(0, 0, 12, 8), &mut raw).unwrap();
            draw_term_row(&mut buf, &font, 0, 0, cell_w, cell_h, &last_col, 2, fg, bg);
        }
        for &px in &raw[..6] {
            assert_eq!(px, bg_px);
        }
        for &px in &raw[6..12] {
            assert_eq!(px, fg_px);
        }
    }
}
