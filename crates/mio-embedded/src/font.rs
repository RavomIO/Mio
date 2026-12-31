//! `#![no_std]` zero-heap typography engine:
//! - [`BitmapFont`] & [`FONT_5X7`] (ultra-compact `475 B` 5×7 printable ASCII bitmap font).
//! - [`TextFont`] & [`PackedFont`] (`1 / 2 / 4 / 8 bpp` anti-aliased proportional + CJK + symbol
//!   subset font engine with `O(log N)` binary-search glyph lookup, `lv_font_conv`-class bit packing,
//!   and automatic [`FONT_5X7`] fallback).
//! - [`WrappedLineIter`], [`measure_text_wrapped`], and [`draw_text_wrapped`] (zero-heap automatic
//!   line wrapping across `\n`, ASCII word spaces, CJK ideographs, fullwidth punctuation, and symbols).

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

struct DynCanvasWrap<'a, C: Canvas + ?Sized>(&'a mut C);

impl<C: Canvas + ?Sized> Canvas for DynCanvasWrap<'_, C> {
    #[inline]
    fn clip_rect(&self) -> IRect {
        self.0.clip_rect()
    }
    #[inline]
    fn clear(&mut self, color: Color) {
        self.0.clear(color);
    }
    #[inline]
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        self.0.set_pixel(x, y, color);
    }
    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
        self.0.blend_pixel(x, y, fg, alpha);
    }
    #[inline]
    fn fill_rect(&mut self, rect: IRect, color: Color) {
        self.0.fill_rect(rect, color);
    }
    #[inline]
    fn blend_alpha_mask(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
    ) {
        self.0
            .blend_alpha_mask(pos, width, height, bpp, packed, fg);
    }
    #[inline]
    fn blend_alpha_mask_clipped(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
        clip: IRect,
    ) {
        self.0
            .blend_alpha_mask_clipped(pos, width, height, bpp, packed, fg, clip);
    }
}

/// Unicode soft hyphen (`U+00AD`): invisible break opportunity that renders `'-'` only when broken.
pub const SOFT_HYPHEN: char = '\u{00AD}';

/// Unicode zero-width space (`U+200B`): invisible break opportunity with zero advance.
pub const ZERO_WIDTH_SPACE: char = '\u{200B}';

/// Returns `true` for invisible line-break hint characters (`U+00AD`, `U+200B`).
#[inline]
pub const fn is_zero_width_break_hint(ch: char) -> bool {
    ch == SOFT_HYPHEN || ch == ZERO_WIDTH_SPACE
}

/// Object-safe `#![no_std]` proportional, multi-size, anti-aliased & CJK-capable font interface.
///
/// Implemented by both [`Font5x7`] (`7px` 1-bpp ASCII) and [`PackedFont`] (`1/2/4/8 bpp` CJK & multi-size).
pub trait TextFont: Sync {
    /// Nominal line height in physical pixels.
    fn line_height(&self) -> i32;

    /// Baseline ascent from top of line box in physical pixels.
    fn ascent(&self) -> i32;

    /// Horizontal advance of a single character in physical pixels.
    fn char_advance(&self, ch: char) -> i32;

    /// Horizontal kerning adjustment between `left` and `right` in physical pixels.
    #[inline]
    fn kern_pair(&self, _left: char, _right: char) -> i32 {
        0
    }

    /// Returns the ellipsis string to use when truncating text.
    #[inline]
    fn ellipsis_str(&self) -> &'static str {
        "..."
    }

    /// Returns `true` if this font provides an explicit glyph for `ch`.
    fn has_glyph(&self, ch: char) -> bool {
        let _ = ch;
        false
    }

    /// Draws a single glyph at `(cursor_x, y)` and returns its horizontal advance in pixels.
    fn draw_glyph_dyn(
        &self,
        canvas: &mut dyn Canvas,
        cursor_x: i32,
        y: i32,
        ch: char,
        fg: Color,
    ) -> i32 {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        self.draw_line_dyn(canvas, cursor_x, y, s, fg, None).width()
    }

    /// Measures a single line of UTF-8 text (`(width, height)` in physical pixels).
    fn measure_line(&self, text: &str) -> (i32, i32) {
        let mut w = 0i32;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            if is_zero_width_break_hint(ch) {
                continue;
            }
            if let Some(p) = prev {
                w += self.kern_pair(p, ch);
            }
            w += self.char_advance(ch);
            prev = Some(ch);
        }
        (w, self.line_height())
    }

    /// Actual ink bounding box of a single character drawn at `(x, y)` in physical pixels.
    ///
    /// Unlike [`Self::char_advance`], which is used for layout advancement, this includes
    /// negative left bearings, right overhangs (e.g. italics), ascenders, and descenders.
    /// Returns [`IRect::EMPTY`] for glyphs with no visible ink (such as spaces).
    fn char_ink_bounds(&self, x: i32, y: i32, ch: char) -> IRect {
        if ch == ' ' {
            return IRect::EMPTY;
        }
        IRect::new(x, y, self.char_advance(ch), self.line_height())
    }

    /// Actual ink bounding box of a single line of UTF-8 text drawn at `(x, y)`.
    ///
    /// Unions each glyph's [`Self::char_ink_bounds`] while advancing the pen by
    /// [`Self::char_advance`], leaving layout width untouched.
    fn line_ink_bounds(&self, x: i32, y: i32, text: &str) -> IRect {
        let mut cursor_x = x;
        let mut bounds = IRect::EMPTY;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            let glyph_bounds = self.char_ink_bounds(cursor_x, y, ch);
            if !glyph_bounds.is_empty() {
                bounds = if bounds.is_empty() {
                    glyph_bounds
                } else {
                    bounds.union(glyph_bounds)
                };
            }
            cursor_x += self.char_advance(ch);
        }
        bounds
    }

    /// Draws a single line of UTF-8 text onto an object-safe [`Canvas`].
    fn draw_line_dyn(
        &self,
        canvas: &mut dyn Canvas,
        x: i32,
        y: i32,
        text: &str,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect;
}

/// Ergonomic extension helpers for any [`TextFont`] on any generic `C: Canvas + ?Sized`.
pub fn draw_text_line<C: Canvas + ?Sized>(
    font: &dyn TextFont,
    canvas: &mut C,
    x: i32,
    y: i32,
    text: &str,
    fg: Color,
    bg: Option<Color>,
) -> IRect {
    let mut wrap = DynCanvasWrap(canvas);
    font.draw_line_dyn(&mut wrap, x, y, text, fg, bg)
}

/// Draws a box-drawing or block-element character filling the entire `cell` line box so that
/// strokes connect seamlessly across adjacent rows even when line height exceeds glyph ink height.
///
/// Returns `true` if `ch` was rendered as a box-drawing/block symbol, or `false` otherwise.
pub fn draw_box_drawing_cell<C: Canvas + ?Sized>(
    canvas: &mut C,
    cell: IRect,
    ch: char,
    fg: Color,
) -> bool {
    if cell.is_empty() {
        return matches!(
            ch,
            '─' | '│'
                | '┌'
                | '┐'
                | '└'
                | '┘'
                | '├'
                | '┤'
                | '┬'
                | '┴'
                | '┼'
                | '▀'
                | '▄'
                | '█'
                | '▌'
                | '▐'
        );
    }

    let x0 = cell.x0;
    let y0 = cell.y0;
    let w = cell.width();
    let h = cell.height();
    let cx = x0 + w / 2;
    let cy = y0 + h / 2;

    let (up, down, left, right) = match ch {
        '─' => (false, false, true, true),
        '│' => (true, true, false, false),
        '┌' => (false, true, false, true),
        '┐' => (false, true, true, false),
        '└' => (true, false, false, true),
        '┘' => (true, false, true, false),
        '├' => (true, true, false, true),
        '┤' => (true, true, true, false),
        '┬' => (false, true, true, true),
        '┴' => (true, false, true, true),
        '┼' => (true, true, true, true),
        '█' => {
            canvas.fill_rect(cell, fg);
            return true;
        }
        '▀' => {
            canvas.fill_rect(IRect::new(x0, y0, w, (h / 2).max(1)), fg);
            return true;
        }
        '▄' => {
            let top = y0 + h / 2;
            canvas.fill_rect(IRect::new(x0, top, w, (cell.y1 - top).max(1)), fg);
            return true;
        }
        '▌' => {
            canvas.fill_rect(IRect::new(x0, y0, (w / 2).max(1), h), fg);
            return true;
        }
        '▐' => {
            let left_x = x0 + w / 2;
            canvas.fill_rect(IRect::new(left_x, y0, (cell.x1 - left_x).max(1), h), fg);
            return true;
        }
        _ => return false,
    };

    if up {
        canvas.fill_rect(IRect::new(cx, y0, 1, (cy - y0) + 1), fg);
    }
    if down {
        canvas.fill_rect(IRect::new(cx, cy, 1, cell.y1 - cy), fg);
    }
    if left {
        canvas.fill_rect(IRect::new(x0, cy, (cx - x0) + 1, 1), fg);
    }
    if right {
        canvas.fill_rect(IRect::new(cx, cy, cell.x1 - cx, 1), fg);
    }
    true
}

/// Draws a single line of fixed-cell text with optional seamless box-drawing/block rendering.
///
/// When `box_drawing` is `false`, this delegates directly to [`draw_text_line`] so output matches
/// the original font path identically. When `true`, recognized box-drawing and block symbols fill
/// the full `(char_advance, line_height)` cell while regular characters keep their normal baseline.
pub fn draw_text_line_with_box_drawing<C: Canvas + ?Sized>(
    font: &dyn TextFont,
    canvas: &mut C,
    pos: (i32, i32),
    text: &str,
    fg: Color,
    bg: Option<Color>,
    box_drawing: bool,
) -> IRect {
    let (x, y) = pos;
    if !box_drawing {
        return draw_text_line(font, canvas, x, y, text, fg, bg);
    }

    let lh = font.line_height();
    let clip = canvas.clip_rect();
    let mut cursor_x = x;
    let mut buf = [0u8; 4];

    for ch in text.chars() {
        if ch == '\n' {
            break;
        }
        let adv = font.char_advance(ch);
        let cell = IRect::new(cursor_x, y, adv, lh);
        if cell.x1 > clip.x0 && cell.x0 < clip.x1 && cell.y1 > clip.y0 && cell.y0 < clip.y1 {
            if let Some(bg_c) = bg {
                canvas.fill_rect(cell, bg_c);
            }
            if !draw_box_drawing_cell(canvas, cell, ch, fg) {
                let s = ch.encode_utf8(&mut buf);
                let mut wrap = DynCanvasWrap(canvas);
                font.draw_line_dyn(&mut wrap, cursor_x, y, s, fg, None);
            }
        }
        cursor_x += adv;
    }

    IRect::new(x, y, (cursor_x - x).max(0), lh)
}

/// Vertical anchor used to align an inline element without font metrics
/// (such as an icon or badge) against a shared text baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BaselineAnchor {
    /// Aligns the element's bottom edge to the baseline (`ascent = height`).
    Bottom,
    /// Aligns the element's vertical center to the baseline (`ascent = height / 2`).
    Center,
    /// Aligns the element's top edge to the baseline (`ascent = 0`).
    Top,
    /// Custom baseline offset measured downward from the element's top edge.
    Offset(i32),
}

impl BaselineAnchor {
    /// Computes the element's ascent above the baseline for a given element height.
    #[inline]
    pub const fn ascent_for(self, height: i32) -> i32 {
        let h = if height > 0 { height } else { 0 };
        match self {
            Self::Bottom => h,
            Self::Center => h / 2,
            Self::Top => 0,
            Self::Offset(off) => off,
        }
    }
}

/// Vertical metrics of an inline element relative to its own top edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct InlineMetrics {
    /// Distance from the element's top edge down to its baseline.
    pub ascent: i32,
    /// Distance from the baseline down to the element's bottom edge.
    pub descent: i32,
}

impl InlineMetrics {
    /// Creates inline metrics from explicit ascent and descent values.
    #[inline]
    pub const fn new(ascent: i32, descent: i32) -> Self {
        Self { ascent, descent }
    }

    /// Extracts inline metrics from any [`TextFont`].
    #[inline]
    pub fn from_font(font: &dyn TextFont) -> Self {
        let ascent = font.ascent();
        let raw_descent = font.line_height().saturating_sub(ascent);
        let descent = if raw_descent > 0 { raw_descent } else { 0 };
        Self { ascent, descent }
    }

    /// Computes inline metrics for a graphic element without font metrics using `anchor`.
    #[inline]
    pub const fn from_graphic(height: i32, anchor: BaselineAnchor) -> Self {
        let h = if height > 0 { height } else { 0 };
        let ascent = anchor.ascent_for(h);
        let descent = h.saturating_sub(ascent);
        Self { ascent, descent }
    }

    /// Total element height (`ascent + descent`).
    #[inline]
    pub const fn height(self) -> i32 {
        self.ascent.saturating_add(self.descent)
    }

    /// Top Y coordinate that places this element's baseline at `baseline_y`.
    #[inline]
    pub const fn align_y(self, baseline_y: i32) -> i32 {
        baseline_y.saturating_sub(self.ascent)
    }
}

/// Shared baseline and vertical line-box metrics for a row of mixed inline elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BaselineLineMetrics {
    /// Maximum ascent above the shared baseline across all elements.
    pub max_ascent: i32,
    /// Maximum descent below the shared baseline across all elements.
    pub max_descent: i32,
    /// First-line baseline Y offset from the top of the line box (`== max_ascent`).
    pub baseline_offset: i32,
    /// Total line-box height required so no element is clipped (`max_ascent + max_descent`).
    pub line_height: i32,
}

impl BaselineLineMetrics {
    /// Computes shared baseline metrics for a slice of inline elements without allocation.
    #[inline]
    pub const fn from_slice(items: &[InlineMetrics]) -> Self {
        let mut max_ascent = 0i32;
        let mut max_descent = 0i32;
        let mut i = 0;
        while i < items.len() {
            let item = items[i];
            if item.ascent > max_ascent {
                max_ascent = item.ascent;
            }
            if item.descent > max_descent {
                max_descent = item.descent;
            }
            i += 1;
        }
        Self {
            max_ascent,
            max_descent,
            baseline_offset: max_ascent,
            line_height: max_ascent.saturating_add(max_descent),
        }
    }

    /// Shared baseline Y coordinate when the line box starts at `line_top`.
    #[inline]
    pub const fn baseline_y(self, line_top: i32) -> i32 {
        line_top.saturating_add(self.baseline_offset)
    }

    /// Top Y coordinate for `item` so its baseline aligns with the shared line baseline.
    #[inline]
    pub const fn item_y(self, line_top: i32, item: InlineMetrics) -> i32 {
        self.baseline_y(line_top).saturating_sub(item.ascent)
    }

    /// Top whitespace above `item` inside the shared line box.
    #[inline]
    pub const fn top_padding(self, item: InlineMetrics) -> i32 {
        self.max_ascent.saturating_sub(item.ascent)
    }

    /// Bottom whitespace below `item` inside the shared line box.
    #[inline]
    pub const fn bottom_padding(self, item: InlineMetrics) -> i32 {
        self.max_descent.saturating_sub(item.descent)
    }
}

/// Returns `true` for CJK ideographs, Kana, Hangul, fullwidth punctuation, and Emoji where a line
/// break is permitted immediately after (or before) the character without requiring ASCII spaces.
#[inline]
pub const fn is_cjk_breakable(ch: char) -> bool {
    let u = ch as u32;
    (u >= 0x2E80 && u <= 0x9FFF)
        || (u >= 0xF900 && u <= 0xFAFF)
        || (u >= 0xFE30 && u <= 0xFE6F)
        || (u >= 0xFF01 && u <= 0xFFEF)
        || (u >= 0x1F300 && u <= 0x1FAFF)
}

/// Returns `true` for CJK closing/trailing punctuation prohibited at the start of a wrapped line
/// (避头 / line-start forbidden characters).
#[inline]
pub const fn is_cjk_no_line_start(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '〃'
            | '々'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〕'
            | '〗'
            | '〙'
            | '〛'
            | '〜'
            | '，'
            | '．'
            | '：'
            | '；'
            | '？'
            | '！'
            | '）'
            | '］'
            | '｝'
            | '｠'
            | '’'
            | '”'
            | '…'
            | '—'
            | '·'
    )
}

/// Returns `true` for CJK opening punctuation prohibited at the end of a wrapped line
/// (避尾 / line-end forbidden characters).
#[inline]
pub const fn is_cjk_no_line_end(ch: char) -> bool {
    matches!(
        ch,
        '〈' | '《'
            | '「'
            | '『'
            | '【'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
            | '（'
            | '［'
            | '｛'
            | '｟'
            | '‘'
            | '“'
    )
}

/// Maximum number of characters to look back when applying CJK kinsoku (避头尾) rules.
const KINSOKU_LOOKBACK: usize = 4;

/// Zero-heap iterator yielding wrapped UTF-8 line slices fitting within `max_width` pixels.
///
/// Honors explicit `\n`, breaks on ASCII spaces for Latin words, breaks cleanly between CJK
/// ideographs / fullwidth punctuation, and falls back to character-level breaking if a single
/// unspaced token exceeds `max_width`.
///
/// A single wrapped line produced by [`WrappedLineIter::next_line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrappedLine<'a> {
    /// UTF-8 slice for this line (excluding any consumed break delimiter).
    pub text: &'a str,
    /// `true` when this line broke at a soft hyphen (`U+00AD`) and should render a trailing `'-'`.
    pub trailing_hyphen: bool,
}

/// Optionally enables bounded CJK punctuation line-start/line-end (避头尾 / kinsoku) rules via
/// [`WrappedLineIter::with_kinsoku`].
pub struct WrappedLineIter<'a> {
    font: &'a dyn TextFont,
    rem: &'a str,
    max_width: i32,
    kinsoku: bool,
    done: bool,
}

impl<'a> WrappedLineIter<'a> {
    #[inline]
    pub fn new(font: &'a dyn TextFont, text: &'a str, max_width: i32) -> Self {
        Self {
            font,
            rem: text,
            max_width: max_width.max(1),
            kinsoku: false,
            done: text.is_empty(),
        }
    }

    /// Enables or disables bounded CJK punctuation kinsoku (避头尾) lookback.
    #[inline]
    pub fn with_kinsoku(mut self, enabled: bool) -> Self {
        self.kinsoku = enabled;
        self
    }

    /// Adjusts a proposed break `(end_b, next_b)` using bounded lookback to avoid leaving
    /// opening punctuation at line end or closing punctuation at line start.
    /// Always guarantees strict forward progress (`end_b > 0` or `next_b > 0`).
    fn apply_kinsoku(&self, end_b: usize, next_b: usize) -> (usize, usize) {
        if !self.kinsoku || end_b == 0 {
            return (end_b, next_b);
        }

        let left_ch = self.rem[..end_b].chars().next_back();
        let right_ch = self.rem[next_b..].chars().next();

        let bad_left = left_ch.is_some_and(is_cjk_no_line_end);
        let bad_right = right_ch.is_some_and(is_cjk_no_line_start);
        if !bad_left && !bad_right {
            return (end_b, next_b);
        }

        let mut cand = end_b;
        for _ in 0..KINSOKU_LOOKBACK {
            let Some((prev_idx, prev_ch)) = self.rem[..cand].char_indices().next_back() else {
                break;
            };
            if prev_idx == 0 {
                break;
            }
            let Some((_, left)) = self.rem[..prev_idx].char_indices().next_back() else {
                break;
            };
            let valid_pair = !is_cjk_no_line_end(left) && !is_cjk_no_line_start(prev_ch);
            let breakable = is_cjk_breakable(left)
                || left == ' '
                || left == '\t'
                || is_cjk_breakable(prev_ch);
            if valid_pair && breakable {
                return (prev_idx, prev_idx);
            }
            cand = prev_idx;
        }

        // No valid break found within bounded lookback: fall back to original break
        // to guarantee strict forward progress.
        (end_b, next_b)
    }

    /// Returns the next wrapped line along with whether it ended at a soft hyphen (`U+00AD`).
    pub fn next_line(&mut self) -> Option<WrappedLine<'a>> {
        if self.done {
            return None;
        }
        if self.rem.is_empty() {
            self.done = true;
            return None;
        }

        let mut width = 0i32;
        let mut prev: Option<char> = None;
        let mut has_visible = false;
        let mut last_break_end: Option<(usize, usize, bool)> = None;

        for (byte_idx, ch) in self.rem.char_indices() {
            let ch_len = ch.len_utf8();
            if ch == '\n' {
                let line = &self.rem[..byte_idx];
                self.rem = &self.rem[byte_idx + 1..];
                if self.rem.is_empty() {
                    self.done = true;
                }
                return Some(WrappedLine {
                    text: line,
                    trailing_hyphen: false,
                });
            }

            if is_zero_width_break_hint(ch) {
                if has_visible {
                    last_break_end = Some((byte_idx, byte_idx + ch_len, ch == SOFT_HYPHEN));
                }
                continue;
            }

            let kern = prev.map(|p| self.font.kern_pair(p, ch)).unwrap_or(0);
            let adv = self.font.char_advance(ch) + kern;
            if has_visible && width + adv > self.max_width {
                if ch == ' ' || ch == '\t' {
                    let line = &self.rem[..byte_idx];
                    self.rem = self.rem[byte_idx + ch_len..].trim_start_matches(' ');
                    if self.rem.is_empty() {
                        self.done = true;
                    }
                    return Some(WrappedLine {
                        text: line,
                        trailing_hyphen: false,
                    });
                }
                if let Some((end_b, next_b, trailing_hyphen)) = last_break_end {
                    let (end_b, next_b) = self.apply_kinsoku(end_b, next_b);
                    let line = &self.rem[..end_b];
                    self.rem = &self.rem[next_b..];
                    if self.rem.is_empty() {
                        self.done = true;
                    }
                    return Some(WrappedLine {
                        text: line,
                        trailing_hyphen,
                    });
                }
                // Single token wider than max_width: break at current char boundary
                let (end_b, next_b) = self.apply_kinsoku(byte_idx, byte_idx);
                let line = &self.rem[..end_b];
                self.rem = &self.rem[next_b..];
                return Some(WrappedLine {
                    text: line,
                    trailing_hyphen: false,
                });
            }

            width += adv;
            prev = Some(ch);
            has_visible = true;

            if ch == ' ' || ch == '\t' {
                last_break_end = Some((byte_idx, byte_idx + ch_len, false));
            } else if is_cjk_breakable(ch) {
                let after = byte_idx + ch_len;
                last_break_end = Some((after, after, false));
            }
        }

        let line = self.rem;
        self.rem = "";
        self.done = true;
        Some(WrappedLine {
            text: line,
            trailing_hyphen: false,
        })
    }
}

impl<'a> Iterator for WrappedLineIter<'a> {
    type Item = &'a str;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.next_line().map(|line| line.text)
    }
}

/// Measures multi-line wrapped UTF-8 text (`(max_line_width, total_height)` in physical pixels).
pub fn measure_text_wrapped(font: &dyn TextFont, text: &str, max_width: i32) -> (i32, i32) {
    let lh = font.line_height();
    if text.is_empty() {
        return (0, lh);
    }
    let mut widest = 0i32;
    let mut lines = 0i32;
    let mut iter = WrappedLineIter::new(font, text, max_width);
    while let Some(line) = iter.next_line() {
        let (mut w, _) = font.measure_line(line.text);
        if line.trailing_hyphen {
            w += font.char_advance('-');
        }
        if w > widest {
            widest = w;
        }
        lines += 1;
    }
    (widest, (lines.max(1)) * lh)
}

/// Draws multi-line wrapped UTF-8 text starting at `(x, y)` within `max_width` and returns its bounds.
pub fn draw_text_wrapped<C: Canvas + ?Sized>(
    font: &dyn TextFont,
    canvas: &mut C,
    x: i32,
    y: i32,
    max_width: i32,
    text: &str,
    fg: Color,
) -> IRect {
    let lh = font.line_height();
    let clip = canvas.clip_rect();
    let mut cur_y = y;
    let mut widest = 0i32;
    let mut wrap = DynCanvasWrap(canvas);
    let mut iter = WrappedLineIter::new(font, text, max_width);

    while let Some(line) = iter.next_line() {
        if cur_y + lh > clip.y0 && cur_y < clip.y1 {
            let r = font.draw_line_dyn(&mut wrap, x, cur_y, line.text, fg, None);
            let mut line_w = r.width();
            if line.trailing_hyphen {
                let hr = font.draw_line_dyn(&mut wrap, x + line_w, cur_y, "-", fg, None);
                line_w += hr.width();
            }
            if line_w > widest {
                widest = line_w;
            }
        } else {
            let (mut w, _) = font.measure_line(line.text);
            if line.trailing_hyphen {
                w += font.char_advance('-');
            }
            if w > widest {
                widest = w;
            }
        }
        cur_y += lh;
    }
    IRect::new(x, y, widest, (cur_y - y).max(lh))
}

/// Cached UTF-8 byte range and measured pixel width for a single wrapped line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WrappedLineSpan {
    /// Start byte offset within the source `&str`.
    pub start: u32,
    /// Exclusive end byte offset within the source `&str`.
    pub end: u32,
    /// Measured physical pixel width of this line.
    pub width: i32,
}

impl WrappedLineSpan {
    /// Returns the UTF-8 line slice from `text` if the stored byte range is in bounds.
    #[inline]
    pub fn slice<'a>(&self, text: &'a str) -> Option<&'a str> {
        text.get(self.start as usize..self.end as usize)
    }
}

/// Invalidation key for [`WrappedTextCache`].
///
/// A cached layout is reused only when `text_version`, `font_id`, `max_width`, and `text_len`
/// all match. Callers must bump `text_version` (or supply a content hash) whenever text content
/// changes — including same-length in-place replacements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrapCacheKey {
    pub text_version: u64,
    pub font_id: usize,
    pub max_width: i32,
    pub text_len: usize,
}

impl WrapCacheKey {
    #[inline]
    pub fn new(text_version: u64, font: &dyn TextFont, text: &str, max_width: i32) -> Self {
        Self {
            text_version,
            font_id: core::ptr::from_ref(font) as *const () as usize,
            max_width: max_width.max(1),
            text_len: text.len(),
        }
    }
}

/// Caller-owned, zero-heap cache for cross-frame reuse of wrapped text line boundaries.
///
/// Stores up to `N` [`WrappedLineSpan`] entries inline. When the input wraps to more than `N`
/// lines, the cache stops at `N` entries and sets [`Self::is_truncated`] to `true`.
pub struct WrappedTextCache<const N: usize> {
    key: Option<WrapCacheKey>,
    lines: [WrappedLineSpan; N],
    len: usize,
    truncated: bool,
    max_line_width: i32,
    line_height: i32,
}

impl<const N: usize> Default for WrappedTextCache<N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WrappedTextCache<N> {
    /// Creates an empty cache.
    #[inline]
    pub const fn new() -> Self {
        Self {
            key: None,
            lines: [WrappedLineSpan {
                start: 0,
                end: 0,
                width: 0,
            }; N],
            len: 0,
            truncated: false,
            max_line_width: 0,
            line_height: 0,
        }
    }

    /// Maximum number of line spans that can be cached inline.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns `true` if the cache currently holds a valid layout for `key`.
    #[inline]
    pub fn is_valid_for(&self, key: WrapCacheKey) -> bool {
        self.key == Some(key)
    }

    /// Clears the cached layout so the next [`Self::update`] rebuilds it.
    #[inline]
    pub fn invalidate(&mut self) {
        self.key = None;
        self.len = 0;
        self.truncated = false;
        self.max_line_width = 0;
        self.line_height = 0;
    }

    /// Returns the cached line spans.
    #[inline]
    pub fn lines(&self) -> &[WrappedLineSpan] {
        &self.lines[..self.len]
    }

    /// Returns `true` if the last layout exceeded the fixed capacity `N`.
    #[inline]
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Returns `(max_line_width, total_height)` for the cached layout.
    #[inline]
    pub fn measured_size(&self) -> (i32, i32) {
        (self.max_line_width, (self.len.max(1) as i32) * self.line_height)
    }

    /// Ensures the cache matches `(text_version, font, text, max_width)`.
    ///
    /// Returns `true` on a cache hit (no relayout performed) and `false` when the cache was
    /// rebuilt.
    pub fn update(
        &mut self,
        text_version: u64,
        font: &dyn TextFont,
        text: &str,
        max_width: i32,
    ) -> bool {
        let key = WrapCacheKey::new(text_version, font, text, max_width);
        if self.key == Some(key) {
            return true;
        }

        let lh = font.line_height();
        self.len = 0;
        self.truncated = false;
        self.max_line_width = 0;
        self.line_height = lh;

        if !text.is_empty() {
            let base = text.as_ptr() as usize;
            for line in WrappedLineIter::new(font, text, key.max_width) {
                if self.len >= N {
                    self.truncated = true;
                    break;
                }
                let start = line.as_ptr() as usize - base;
                let end = start + line.len();
                let (w, _) = font.measure_line(line);
                if w > self.max_line_width {
                    self.max_line_width = w;
                }
                self.lines[self.len] = WrappedLineSpan {
                    start: start as u32,
                    end: end as u32,
                    width: w,
                };
                self.len += 1;
            }
        }

        self.key = Some(key);
        false
    }

    /// Measures multi-line wrapped text using the cache, rebuilding only when invalidated.
    pub fn measure(
        &mut self,
        text_version: u64,
        font: &dyn TextFont,
        text: &str,
        max_width: i32,
    ) -> (i32, i32) {
        self.update(text_version, font, text, max_width);
        self.measured_size()
    }

    /// Draws multi-line wrapped text using the cached line spans, rebuilding only when invalidated.
    #[allow(clippy::too_many_arguments)]
    pub fn draw<C: Canvas + ?Sized>(
        &mut self,
        text_version: u64,
        font: &dyn TextFont,
        canvas: &mut C,
        x: i32,
        y: i32,
        max_width: i32,
        text: &str,
        fg: Color,
    ) -> IRect {
        self.update(text_version, font, text, max_width);
        let lh = self.line_height;
        let clip = canvas.clip_rect();
        let mut cur_y = y;
        let mut widest = 0i32;
        let mut wrap = DynCanvasWrap(canvas);

        for span in &self.lines[..self.len] {
            let Some(line) = span.slice(text) else {
                break;
            };
            if cur_y + lh > clip.y0 && cur_y < clip.y1 {
                let r = font.draw_line_dyn(&mut wrap, x, cur_y, line, fg, None);
                if r.width() > widest {
                    widest = r.width();
                }
            } else if span.width > widest {
                widest = span.width;
            }
            cur_y += lh;
        }
        IRect::new(x, y, widest, (cur_y - y).max(lh))
    }
}

/// Default maximum number of fallback fonts in [`FontFallbackChain`].
pub const MAX_FONT_FALLBACKS: usize = 4;

/// Fixed-capacity bounded font fallback chain (`#![no_std]`, zero-heap).
///
/// Stores a primary font plus up to `N` fallback fonts (`1 + N` total).
/// Measurement and rendering share [`Self::resolve_glyph`], baseline alignment
/// (using `max(line_height)` and `max(ascent)` across active fonts), and the
/// missing-glyph placeholder policy.
pub struct FontFallbackChain<'a, const N: usize = MAX_FONT_FALLBACKS> {
    primary: &'a dyn TextFont,
    fallbacks: [Option<&'a dyn TextFont>; N],
    fallback_len: usize,
    line_height: i32,
    ascent: i32,
}

impl<'a, const N: usize> FontFallbackChain<'a, N> {
    /// Creates a new chain with only the primary font.
    #[inline]
    pub fn new(primary: &'a dyn TextFont) -> Self {
        Self {
            primary,
            fallbacks: [None; N],
            fallback_len: 0,
            line_height: primary.line_height(),
            ascent: primary.ascent(),
        }
    }

    /// Creates a new chain from a primary font and up to `N` fallback fonts.
    pub fn with_fallbacks(primary: &'a dyn TextFont, fallbacks: &[&'a dyn TextFont]) -> Self {
        let mut chain = Self::new(primary);
        for &fb in fallbacks.iter().take(N) {
            chain.push_fallback(fb);
        }
        chain
    }

    /// Appends a fallback font if capacity remains. Returns `false` when full.
    pub fn push_fallback(&mut self, font: &'a dyn TextFont) -> bool {
        if self.fallback_len >= N {
            return false;
        }
        self.fallbacks[self.fallback_len] = Some(font);
        self.fallback_len += 1;
        self.line_height = self.line_height.max(font.line_height());
        self.ascent = self.ascent.max(font.ascent());
        true
    }

    /// Total number of active fonts in the chain (primary + fallbacks).
    #[inline]
    pub fn len(&self) -> usize {
        1 + self.fallback_len
    }

    /// Always `false` because a primary font is required.
    #[inline]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Worst-case number of font lookups per character (`1 + fallback_len`).
    #[inline]
    pub fn max_lookups(&self) -> usize {
        self.len()
    }

    /// Resolves `ch` against the primary font then each fallback in order.
    ///
    /// Returns `(matched_font, lookups_performed)`.
    pub fn resolve_glyph(&self, ch: char) -> (Option<&'a dyn TextFont>, usize) {
        if self.primary.has_glyph(ch) {
            return (Some(self.primary), 1);
        }
        let mut lookups = 1usize;
        for slot in &self.fallbacks[..self.fallback_len] {
            if let Some(font) = *slot {
                lookups += 1;
                if font.has_glyph(ch) {
                    return (Some(font), lookups);
                }
            }
        }
        (None, lookups)
    }

    #[inline]
    fn glyph_y_offset(&self, font: &dyn TextFont, y: i32) -> i32 {
        y + (self.ascent - font.ascent()).max(0)
    }

    #[inline]
    fn missing_advance(&self, ch: char) -> i32 {
        if ch.is_ascii() {
            FONT_5X7.advance_x()
        } else {
            self.line_height
        }
    }
}

impl<const N: usize> TextFont for FontFallbackChain<'_, N> {
    #[inline]
    fn line_height(&self) -> i32 {
        self.line_height
    }

    #[inline]
    fn ascent(&self) -> i32 {
        self.ascent
    }

    #[inline]
    fn has_glyph(&self, ch: char) -> bool {
        self.resolve_glyph(ch).0.is_some()
    }

    fn char_advance(&self, ch: char) -> i32 {
        if let (Some(font), _) = self.resolve_glyph(ch) {
            font.char_advance(ch)
        } else {
            self.missing_advance(ch)
        }
    }

    fn draw_line_dyn(
        &self,
        canvas: &mut dyn Canvas,
        x: i32,
        y: i32,
        text: &str,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect {
        let lh = self.line_height;
        if let Some(bg_c) = bg {
            let (tw, _) = self.measure_line(text);
            canvas.fill_rect(IRect::new(x, y, tw, lh), bg_c);
        }
        let mut cursor_x = x;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            if let (Some(font), _) = self.resolve_glyph(ch) {
                let gy = self.glyph_y_offset(font, y);
                cursor_x += font.draw_glyph_dyn(canvas, cursor_x, gy, ch, fg);
            } else if ch.is_ascii() {
                let gy = self.glyph_y_offset(&FONT_5X7, y);
                FONT_5X7.draw_char(canvas, cursor_x, gy, ch, fg, None);
                cursor_x += FONT_5X7.advance_x();
            } else {
                let box_sz = (lh - 2).max(6);
                canvas.stroke_rect(IRect::new(cursor_x + 1, y + 1, box_sz - 2, box_sz), 1, fg);
                cursor_x += lh;
            }
        }
        IRect::new(x, y, (cursor_x - x).max(0), lh)
    }
}

/// Glyph descriptor inside an offline-packed [`PackedFont`] (`lv_font_conv`-equivalent format).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedGlyph {
    /// Unicode scalar value (table MUST be sorted ascending by `ch` for `O(log N)` binary search).
    pub ch: char,
    /// Horizontal cursor advance in pixels.
    pub advance_x: u8,
    /// Horizontal bearing offset from cursor `x` in pixels.
    pub offset_x: i8,
    /// Vertical offset from top of line box (`y`) in pixels.
    pub offset_y: i8,
    /// Bitmap bounding box width in pixels.
    pub width: u8,
    /// Bitmap bounding box height in pixels.
    pub height: u8,
    /// Byte offset into [`PackedFont::data`].
    pub data_offset: u32,
}

/// Sparse kerning adjustment pair stored inside a [`PackedFont`].
///
/// Must be sorted ascending by `(left, right)` for `O(log K)` binary search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernPair {
    /// Preceding character code point.
    pub left: char,
    /// Following character code point.
    pub right: char,
    /// Horizontal adjustment in physical pixels (typically negative, e.g. `-1` for `AV`).
    pub dx: i8,
}

/// `#![no_std]` zero-heap `1 / 2 / 4 / 8 bpp` anti-aliased proportional & CJK subset font.
/// Explicit display-scene policy for choosing font alpha-coverage bit depth (`1/2/4/8 bpp`).
///
/// Only the selected font instance adopts the returned depth; the engine never implicitly
/// downgrades all fonts globally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontUsage {
    /// Crisp 1-bpp monochrome text (OLED / tiny icons / fixed status labels).
    Monochrome,
    /// Fixed large headings where 2-bpp edges keep Flash usage low.
    Heading,
    /// Standard UI body text (4-bpp anti-aliasing).
    Body,
    /// Small body text or high-contrast captions where smooth edges matter most (8-bpp).
    SmallBody,
}

impl FontUsage {
    /// Returns the explicit alpha-coverage bit depth (`1`, `2`, `4`, or `8`) for this usage.
    #[inline]
    pub const fn coverage_bpp(self) -> u8 {
        match self {
            Self::Monochrome => 1,
            Self::Heading => 2,
            Self::Body => 4,
            Self::SmallBody => 8,
        }
    }
}

/// Compact `#![no_std]` anti-aliased & CJK-capable font stored in Flash `.rodata`.
///
/// Generated offline by `tools/cpui-fontconv` from any `.ttf` / `.otf` font (such as Fusion Pixel
/// Font, HarmonyOS Sans SC, or Noto Sans CJK) and stored purely in Flash `.rodata` (`0` RAM / `0` Heap).
#[derive(Debug, Clone, Copy)]
pub struct PackedFont {
    /// Line height in physical pixels.
    pub line_height: u8,
    /// Baseline ascent from top of line box in physical pixels.
    pub ascent: u8,
    /// Bits per alpha sample (`1`, `2`, `4`, or `8`).
    pub bpp: u8,
    /// Sorted glyph table (`O(log N)` binary search).
    pub glyphs: &'static [PackedGlyph],
    /// Tightly MSB-first bit-packed glyph alpha bitmaps in `.rodata`.
    pub data: &'static [u8],
    /// Sorted sparse kerning table (`O(log K)` binary search); empty slice skips lookup.
    pub kern_pairs: &'static [KernPair],
}

/// Hit/miss counters recorded by a caller-owned [`GlyphCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GlyphCacheStats {
    /// Total number of lookup requests processed.
    pub lookups: u32,
    /// Number of lookups served from the cache without binary search.
    pub hits: u32,
    /// Number of lookups that fell through to binary search.
    pub misses: u32,
}

impl GlyphCacheStats {
    /// Returns the hit rate as an integer percentage (`0..=100`).
    #[inline]
    pub const fn hit_rate_pct(&self) -> u32 {
        if self.lookups == 0 {
            0
        } else {
            ((self.hits as u64 * 100) / self.lookups as u64) as u32
        }
    }
}

const GLYPH_CACHE_EMPTY_CH: u32 = u32::MAX;
const GLYPH_CACHE_MISSING_IDX: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GlyphCacheEntry {
    font_ptr: usize,
    ch: u32,
    glyph_idx: u32,
}

impl GlyphCacheEntry {
    const EMPTY: Self = Self {
        font_ptr: 0,
        ch: GLYPH_CACHE_EMPTY_CH,
        glyph_idx: GLYPH_CACHE_MISSING_IDX,
    };
}

/// Caller-owned, fixed-capacity, `#![no_std]` zero-heap direct-mapped cache for [`PackedFont::lookup`].
///
/// Entries are keyed by `(font.glyphs.as_ptr(), ch)`, so multiple [`PackedFont`] instances and
/// missing-glyph fallbacks (negative cache entries) are strictly isolated with zero global state.
#[derive(Debug, Clone, Copy)]
pub struct GlyphCache<const N: usize> {
    entries: [GlyphCacheEntry; N],
    stats: GlyphCacheStats,
}

impl<const N: usize> GlyphCache<N> {
    /// Creates an empty fixed-capacity glyph lookup cache.
    pub const fn new() -> Self {
        Self {
            entries: [GlyphCacheEntry::EMPTY; N],
            stats: GlyphCacheStats {
                lookups: 0,
                hits: 0,
                misses: 0,
            },
        }
    }

    /// Clears all cached entries while preserving statistics.
    pub fn clear(&mut self) {
        self.entries = [GlyphCacheEntry::EMPTY; N];
    }

    /// Resets hit/miss/lookup counters to zero.
    pub fn reset_stats(&mut self) {
        self.stats = GlyphCacheStats::default();
    }

    /// Returns the accumulated lookup statistics.
    #[inline]
    pub const fn stats(&self) -> GlyphCacheStats {
        self.stats
    }

    /// Returns the fixed slot capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Looks up `ch` in `font`, using the caller-owned cache when `N > 0`.
    #[inline]
    pub fn lookup(&mut self, font: &PackedFont, ch: char) -> Option<&'static PackedGlyph> {
        let ch_u32 = ch as u32;
        self.stats.lookups = self.stats.lookups.saturating_add(1);

        if N == 0 {
            self.stats.misses = self.stats.misses.saturating_add(1);
            return font.lookup(ch);
        }

        let font_ptr = font.glyphs.as_ptr() as usize;
        let slot = (ch_u32 as usize)
            .wrapping_mul(31)
            .wrapping_add(font_ptr >> 2)
            % N;
        let entry = self.entries[slot];
        if entry.ch == ch_u32 && entry.font_ptr == font_ptr {
            self.stats.hits = self.stats.hits.saturating_add(1);
            return if entry.glyph_idx == GLYPH_CACHE_MISSING_IDX {
                None
            } else {
                font.glyphs.get(entry.glyph_idx as usize)
            };
        }

        self.stats.misses = self.stats.misses.saturating_add(1);
        let idx = font
            .glyphs
            .binary_search_by_key(&ch_u32, |g| g.ch as u32)
            .ok();
        let glyph_idx = match idx {
            Some(i) if i < GLYPH_CACHE_MISSING_IDX as usize => i as u32,
            _ => GLYPH_CACHE_MISSING_IDX,
        };
        self.entries[slot] = GlyphCacheEntry {
            font_ptr,
            ch: ch_u32,
            glyph_idx,
        };
        idx.map(|i| &font.glyphs[i])
    }
}

impl<const N: usize> Default for GlyphCache<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl PackedFont {
    /// Looks up `ch` via `O(log N)` binary search.
    #[inline]
    pub fn lookup(&self, ch: char) -> Option<&'static PackedGlyph> {
        self.glyphs
            .binary_search_by_key(&(ch as u32), |g| g.ch as u32)
            .ok()
            .map(|idx| &self.glyphs[idx])
    }

    /// Looks up the kerning offset in pixels between `left` and `right`.
    /// Returns `0` immediately when `self.kern_pairs` is empty.
    #[inline]
    pub fn kern_pair(&self, left: char, right: char) -> i32 {
        if self.kern_pairs.is_empty() {
            return 0;
        }
        let key = (left as u32, right as u32);
        self.kern_pairs
            .binary_search_by_key(&key, |p| (p.left as u32, p.right as u32))
            .ok()
            .map(|idx| self.kern_pairs[idx].dx as i32)
            .unwrap_or(0)
    }

    /// Total `.rodata` payload bytes for the glyph table and packed bitmap data.
    #[inline]
    pub fn asset_bytes(&self) -> usize {
        core::mem::size_of_val(self.glyphs) + self.data.len()
    }

    /// Returns `true` if `self` and `other` share identical line height, baseline ascent, and
    /// per-glyph layout metrics (advance, bounding box, offsets), regardless of `bpp`.
    pub fn matches_metrics(&self, other: &Self) -> bool {
        if self.line_height != other.line_height
            || self.ascent != other.ascent
            || self.glyphs.len() != other.glyphs.len()
        {
            return false;
        }
        self.glyphs.iter().zip(other.glyphs.iter()).all(|(a, b)| {
            a.ch == b.ch
                && a.width == b.width
                && a.height == b.height
                && a.offset_x == b.offset_x
                && a.offset_y == b.offset_y
                && a.advance_x == b.advance_x
        })
    }

    /// Looks up `ch` using a caller-owned fixed-capacity [`GlyphCache`].
    #[inline]
    pub fn lookup_cached<const N: usize>(
        &self,
        cache: &mut GlyphCache<N>,
        ch: char,
    ) -> Option<&'static PackedGlyph> {
        cache.lookup(self, ch)
    }
}

impl TextFont for PackedFont {
    #[inline]
    fn line_height(&self) -> i32 {
        self.line_height as i32
    }

    #[inline]
    fn ascent(&self) -> i32 {
        self.ascent as i32
    }

    #[inline]
    fn has_glyph(&self, ch: char) -> bool {
        self.lookup(ch).is_some()
    }

    fn draw_glyph_dyn(
        &self,
        canvas: &mut dyn Canvas,
        cursor_x: i32,
        y: i32,
        ch: char,
        fg: Color,
    ) -> i32 {
        let Some(g) = self.lookup(ch) else {
            return 0;
        };
        let clip = canvas.clip_rect();
        let adv = g.advance_x as i32;
        let gx = cursor_x + g.offset_x as i32;
        let gy = y + g.offset_y as i32;
        let gw = g.width as usize;
        let gh = g.height as usize;
        if gw > 0
            && gh > 0
            && gx + (gw as i32) > clip.x0
            && gx < clip.x1
            && gy + (gh as i32) > clip.y0
            && gy < clip.y1
        {
            let total_bits = gw * gh * (self.bpp as usize);
            let byte_len = total_bits.div_ceil(8);
            let start = g.data_offset as usize;
            if let Some(slice) = self.data.get(start..start + byte_len) {
                canvas.blend_alpha_mask((gx, gy), gw, gh, self.bpp, slice, fg);
            }
        }
        adv
    }

    #[inline]
    fn char_advance(&self, ch: char) -> i32 {
        if is_zero_width_break_hint(ch) {
            return 0;
        }
        if let Some(g) = self.lookup(ch) {
            g.advance_x as i32
        } else if ch.is_ascii() {
            FONT_5X7.advance_x()
        } else {
            self.line_height as i32
        }
    }

    #[inline]
    fn kern_pair(&self, left: char, right: char) -> i32 {
        PackedFont::kern_pair(self, left, right)
    }

    fn char_ink_bounds(&self, x: i32, y: i32, ch: char) -> IRect {
        if let Some(g) = self.lookup(ch) {
            if g.width == 0 || g.height == 0 {
                return IRect::EMPTY;
            }
            IRect::new(
                x + g.offset_x as i32,
                y + g.offset_y as i32,
                g.width as i32,
                g.height as i32,
            )
        } else if ch.is_ascii() {
            let lh = self.line_height as i32;
            let y_off = y + (lh - FONT_5X7.glyph_height()).max(0) / 2;
            FONT_5X7.char_ink_bounds(x, y_off, ch)
        } else {
            let lh = self.line_height as i32;
            let box_sz = (lh - 2).max(6);
            IRect::new(x + 1, y + 1, box_sz - 2, box_sz)
        }
    }

    fn draw_line_dyn(
        &self,
        canvas: &mut dyn Canvas,
        x: i32,
        y: i32,
        text: &str,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect {
        let lh = self.line_height as i32;
        let clip = canvas.clip_rect();
        if let Some(bg_c) = bg {
            let (tw, _) = self.measure_line(text);
            canvas.fill_rect(IRect::new(x, y, tw, lh), bg_c);
        }
        let mut cursor_x = x;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if ch == '\n' {
                break;
            }
            if is_zero_width_break_hint(ch) {
                continue;
            }
            if let Some(p) = prev {
                cursor_x += self.kern_pair(p, ch);
            }
            if let Some(g) = self.lookup(ch) {
                let adv = g.advance_x as i32;
                let gx = cursor_x + g.offset_x as i32;
                let gy = y + g.offset_y as i32;
                let gw = g.width as usize;
                let gh = g.height as usize;
                if gw > 0
                    && gh > 0
                    && gx + (gw as i32) > clip.x0
                    && gx < clip.x1
                    && gy + (gh as i32) > clip.y0
                    && gy < clip.y1
                {
                    let total_bits = gw * gh * (self.bpp as usize);
                    let byte_len = total_bits.div_ceil(8);
                    let start = g.data_offset as usize;
                    if let Some(slice) = self.data.get(start..start + byte_len) {
                        canvas.blend_alpha_mask((gx, gy), gw, gh, self.bpp, slice, fg);
                    }
                }
                cursor_x += adv;
            } else if ch.is_ascii() {
                // Automatic compact ASCII fallback if subset omitted an ASCII glyph
                let y_off = y + (lh - FONT_5X7.glyph_height()).max(0) / 2;
                FONT_5X7.draw_char(canvas, cursor_x, y_off, ch, fg, None);
                cursor_x += FONT_5X7.advance_x();
            } else {
                // Missing CJK placeholder box
                let box_sz = (lh - 2).max(6);
                canvas.stroke_rect(IRect::new(cursor_x + 1, y + 1, box_sz - 2, box_sz), 1, fg);
                cursor_x += lh;
            }
            prev = Some(ch);
        }
        IRect::new(x, y, (cursor_x - x).max(0), lh)
    }
}

/// Fixed-pitch monochrome bitmap font interface.
pub trait BitmapFont {
    /// Glyph bitmap width in pixels.
    fn glyph_width(&self) -> i32;
    /// Glyph bitmap height in pixels.
    fn glyph_height(&self) -> i32;
    /// Horizontal advance per character (including inter-glyph spacing).
    fn advance_x(&self) -> i32;
    /// Vertical line height (including line spacing).
    fn line_height(&self) -> i32;
    /// Draws a single character at `(x, y)` onto `canvas`.
    fn draw_char<C: Canvas + ?Sized>(
        &self,
        canvas: &mut C,
        x: i32,
        y: i32,
        ch: char,
        fg: Color,
        bg: Option<Color>,
    );

    /// Measures a single-line ASCII/UTF-8 string's width and height in pixels.
    fn measure_str(&self, text: &str) -> (i32, i32) {
        let count = text
            .chars()
            .filter(|&ch| !is_zero_width_break_hint(ch))
            .count() as i32;
        if count == 0 {
            return (0, self.glyph_height());
        }
        let w = (count - 1) * self.advance_x() + self.glyph_width();
        (w, self.glyph_height())
    }

    /// Draws a string starting at `(x, y)` and returns its bounding rectangle.
    fn draw_str<C: Canvas + ?Sized>(
        &self,
        canvas: &mut C,
        x: i32,
        y: i32,
        text: &str,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect {
        let mut cursor_x = x;
        let adv = self.advance_x();
        let h = self.glyph_height();
        let clip = canvas.clip_rect();
        for ch in text.chars() {
            if is_zero_width_break_hint(ch) {
                continue;
            }
            // Fast horizontal reject against current strip/page clip rect.
            if cursor_x + adv > clip.x0 && cursor_x < clip.x1 && y + h > clip.y0 && y < clip.y1 {
                self.draw_char(canvas, cursor_x, y, ch, fg, bg);
                if let Some(bg_color) = bg {
                    let gap = adv - self.glyph_width();
                    if gap > 0 {
                        canvas.fill_rect(
                            IRect::new(cursor_x + self.glyph_width(), y, gap, h),
                            bg_color,
                        );
                    }
                }
            }
            cursor_x += adv;
        }
        let (w, _) = self.measure_str(text);
        IRect::new(x, y, w, h)
    }
}

/// Classic 5×7 printable ASCII bitmap font (6×8 cell), column-major (`5 bytes` per glyph,
/// `475 bytes` total in `.rodata`). Fits comfortably on STM32F103C8T6 / CH32 / OLED 128×64.
#[derive(Debug, Clone, Copy, Default)]
pub struct Font5x7;

/// Singleton instance of [`Font5x7`].
pub const FONT_5X7: Font5x7 = Font5x7;

impl BitmapFont for Font5x7 {
    #[inline]
    fn glyph_width(&self) -> i32 {
        5
    }

    #[inline]
    fn glyph_height(&self) -> i32 {
        7
    }

    #[inline]
    fn advance_x(&self) -> i32 {
        6
    }

    #[inline]
    fn line_height(&self) -> i32 {
        9
    }

    fn draw_char<C: Canvas + ?Sized>(
        &self,
        canvas: &mut C,
        x: i32,
        y: i32,
        ch: char,
        fg: Color,
        bg: Option<Color>,
    ) {
        let code = ch as u32;
        let idx = if (0x20..=0x7E).contains(&code) {
            (code - 0x20) as usize
        } else {
            (b'?' - 0x20) as usize
        };
        let cols = &GLYPHS_5X7[idx];
        let clip = canvas.clip_rect();
        let target = IRect::new(x, y, 5, 7).intersect(clip);
        if target.is_empty() {
            return;
        }
        for px in target.x0..target.x1 {
            let col_bits = cols[(px - x) as usize];
            for py in target.y0..target.y1 {
                let row = (py - y) as u8;
                if (col_bits >> row) & 1 != 0 {
                    canvas.set_pixel(px, py, fg);
                } else if let Some(bg_color) = bg {
                    canvas.set_pixel(px, py, bg_color);
                }
            }
        }
    }
}

impl TextFont for Font5x7 {
    #[inline]
    fn line_height(&self) -> i32 {
        7
    }

    #[inline]
    fn ascent(&self) -> i32 {
        7
    }

    #[inline]
    fn has_glyph(&self, ch: char) -> bool {
        let code = ch as u32;
        (0x20..=0x7E).contains(&code)
    }

    fn draw_glyph_dyn(
        &self,
        canvas: &mut dyn Canvas,
        cursor_x: i32,
        y: i32,
        ch: char,
        fg: Color,
    ) -> i32 {
        self.draw_char(canvas, cursor_x, y, ch, fg, None);
        self.advance_x()
    }

    #[inline]
    fn char_advance(&self, ch: char) -> i32 {
        if is_zero_width_break_hint(ch) {
            0
        } else {
            6
        }
    }

    #[inline]
    fn measure_line(&self, text: &str) -> (i32, i32) {
        self.measure_str(text)
    }

    #[inline]
    fn char_ink_bounds(&self, x: i32, y: i32, ch: char) -> IRect {
        if ch == ' ' {
            return IRect::EMPTY;
        }
        IRect::new(x, y, self.glyph_width(), self.glyph_height())
    }

    fn draw_line_dyn(
        &self,
        canvas: &mut dyn Canvas,
        x: i32,
        y: i32,
        text: &str,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect {
        self.draw_str(canvas, x, y, text, fg, bg)
    }
}

/// 5x7 column-major ASCII glyphs (`0x20` ' ' through `0x7E` '~'), LSB = top row.
#[rustfmt::skip]
const GLYPHS_5X7: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x00, 0x00, 0x5F, 0x00, 0x00], // '!'
    [0x00, 0x07, 0x00, 0x07, 0x00], // '"'
    [0x14, 0x7F, 0x14, 0x7F, 0x14], // '#'
    [0x24, 0x2A, 0x7F, 0x2A, 0x12], // '$'
    [0x23, 0x13, 0x08, 0x64, 0x62], // '%'
    [0x36, 0x49, 0x55, 0x22, 0x50], // '&'
    [0x00, 0x05, 0x03, 0x00, 0x00], // '\''
    [0x00, 0x1C, 0x22, 0x41, 0x00], // '('
    [0x00, 0x41, 0x22, 0x1C, 0x00], // ')'
    [0x14, 0x08, 0x3E, 0x08, 0x14], // '*'
    [0x08, 0x08, 0x3E, 0x08, 0x08], // '+'
    [0x00, 0x50, 0x30, 0x00, 0x00], // ','
    [0x08, 0x08, 0x08, 0x08, 0x08], // '-'
    [0x00, 0x60, 0x60, 0x00, 0x00], // '.'
    [0x20, 0x10, 0x08, 0x04, 0x02], // '/'
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // '0'
    [0x00, 0x42, 0x7F, 0x40, 0x00], // '1'
    [0x42, 0x61, 0x51, 0x49, 0x46], // '2'
    [0x21, 0x41, 0x45, 0x4B, 0x31], // '3'
    [0x18, 0x14, 0x12, 0x7F, 0x10], // '4'
    [0x27, 0x45, 0x45, 0x45, 0x39], // '5'
    [0x3C, 0x4A, 0x49, 0x49, 0x30], // '6'
    [0x01, 0x71, 0x09, 0x05, 0x03], // '7'
    [0x36, 0x49, 0x49, 0x49, 0x36], // '8'
    [0x06, 0x49, 0x49, 0x29, 0x1E], // '9'
    [0x00, 0x36, 0x36, 0x00, 0x00], // ':'
    [0x00, 0x56, 0x36, 0x00, 0x00], // ';'
    [0x08, 0x14, 0x22, 0x41, 0x00], // '<'
    [0x14, 0x14, 0x14, 0x14, 0x14], // '='
    [0x00, 0x41, 0x22, 0x14, 0x08], // '>'
    [0x02, 0x01, 0x51, 0x09, 0x06], // '?'
    [0x32, 0x49, 0x79, 0x41, 0x3E], // '@'
    [0x7E, 0x11, 0x11, 0x11, 0x7E], // 'A'
    [0x7F, 0x49, 0x49, 0x49, 0x36], // 'B'
    [0x3E, 0x41, 0x41, 0x41, 0x22], // 'C'
    [0x7F, 0x41, 0x41, 0x22, 0x1C], // 'D'
    [0x7F, 0x49, 0x49, 0x49, 0x41], // 'E'
    [0x7F, 0x09, 0x09, 0x09, 0x01], // 'F'
    [0x3E, 0x41, 0x49, 0x49, 0x7A], // 'G'
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // 'H'
    [0x00, 0x41, 0x7F, 0x41, 0x00], // 'I'
    [0x20, 0x40, 0x41, 0x3F, 0x01], // 'J'
    [0x7F, 0x08, 0x14, 0x22, 0x41], // 'K'
    [0x7F, 0x40, 0x40, 0x40, 0x40], // 'L'
    [0x7F, 0x02, 0x0C, 0x02, 0x7F], // 'M'
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // 'N'
    [0x3E, 0x41, 0x41, 0x41, 0x3E], // 'O'
    [0x7F, 0x09, 0x09, 0x09, 0x06], // 'P'
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // 'Q'
    [0x7F, 0x09, 0x19, 0x29, 0x46], // 'R'
    [0x46, 0x49, 0x49, 0x49, 0x31], // 'S'
    [0x01, 0x01, 0x7F, 0x01, 0x01], // 'T'
    [0x3F, 0x40, 0x40, 0x40, 0x3F], // 'U'
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // 'V'
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // 'W'
    [0x63, 0x14, 0x08, 0x14, 0x63], // 'X'
    [0x07, 0x08, 0x70, 0x08, 0x07], // 'Y'
    [0x61, 0x51, 0x49, 0x45, 0x43], // 'Z'
    [0x00, 0x7F, 0x41, 0x41, 0x00], // '['
    [0x02, 0x04, 0x08, 0x10, 0x20], // '\\'
    [0x00, 0x41, 0x41, 0x7F, 0x00], // ']'
    [0x04, 0x02, 0x01, 0x02, 0x04], // '^'
    [0x40, 0x40, 0x40, 0x40, 0x40], // '_'
    [0x00, 0x01, 0x02, 0x04, 0x00], // '`'
    [0x20, 0x54, 0x54, 0x54, 0x78], // 'a'
    [0x7F, 0x48, 0x44, 0x44, 0x38], // 'b'
    [0x38, 0x44, 0x44, 0x44, 0x20], // 'c'
    [0x38, 0x44, 0x44, 0x48, 0x7F], // 'd'
    [0x38, 0x54, 0x54, 0x54, 0x18], // 'e'
    [0x08, 0x7E, 0x09, 0x01, 0x02], // 'f'
    [0x0C, 0x52, 0x52, 0x52, 0x3E], // 'g'
    [0x7F, 0x08, 0x04, 0x04, 0x78], // 'h'
    [0x00, 0x44, 0x7D, 0x40, 0x00], // 'i'
    [0x20, 0x40, 0x44, 0x3D, 0x00], // 'j'
    [0x7F, 0x10, 0x28, 0x44, 0x00], // 'k'
    [0x00, 0x41, 0x7F, 0x40, 0x00], // 'l'
    [0x7C, 0x04, 0x18, 0x04, 0x78], // 'm'
    [0x7C, 0x08, 0x04, 0x04, 0x78], // 'n'
    [0x38, 0x44, 0x44, 0x44, 0x38], // 'o'
    [0x7C, 0x14, 0x14, 0x14, 0x08], // 'p'
    [0x08, 0x14, 0x14, 0x18, 0x7C], // 'q'
    [0x7C, 0x08, 0x04, 0x04, 0x08], // 'r'
    [0x48, 0x54, 0x54, 0x54, 0x20], // 's'
    [0x04, 0x3F, 0x44, 0x40, 0x20], // 't'
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // 'u'
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // 'v'
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // 'w'
    [0x44, 0x28, 0x10, 0x28, 0x44], // 'x'
    [0x0C, 0x50, 0x50, 0x50, 0x3C], // 'y'
    [0x44, 0x64, 0x54, 0x4C, 0x44], // 'z'
    [0x00, 0x08, 0x36, 0x41, 0x00], // '{'
    [0x00, 0x00, 0x7F, 0x00, 0x00], // '|'
    [0x00, 0x41, 0x36, 0x08, 0x00], // '}'
    [0x10, 0x08, 0x08, 0x10, 0x08], // '~'
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cjk_fonts::FONT_CJK_15_4BPP;
    use crate::pixel::Rgb565;
    use crate::surface::{ClippedCanvas, StripBuffer};

    /// Spy canvas counting `blend_pixel` vs `blend_alpha_mask_clipped` calls.
    struct SpyCanvas<'a, C: Canvas + ?Sized> {
        inner: &'a mut C,
        blend_pixel_calls: usize,
        blend_mask_calls: usize,
        blend_mask_clipped_calls: usize,
    }

    impl<'a, C: Canvas + ?Sized> SpyCanvas<'a, C> {
        fn new(inner: &'a mut C) -> Self {
            Self {
                inner,
                blend_pixel_calls: 0,
                blend_mask_calls: 0,
                blend_mask_clipped_calls: 0,
            }
        }
    }

    impl<C: Canvas + ?Sized> Canvas for SpyCanvas<'_, C> {
        fn clip_rect(&self) -> IRect {
            self.inner.clip_rect()
        }
        fn clear(&mut self, color: Color) {
            self.inner.clear(color);
        }
        fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
            self.inner.set_pixel(x, y, color);
        }
        fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
            self.blend_pixel_calls += 1;
            self.inner.blend_pixel(x, y, fg, alpha);
        }
        fn fill_rect(&mut self, rect: IRect, color: Color) {
            self.inner.fill_rect(rect, color);
        }
        fn blend_alpha_mask(
            &mut self,
            pos: (i32, i32),
            width: usize,
            height: usize,
            bpp: u8,
            packed: &[u8],
            fg: Color,
        ) {
            self.blend_mask_calls += 1;
            self.inner
                .blend_alpha_mask(pos, width, height, bpp, packed, fg);
        }
        fn blend_alpha_mask_clipped(
            &mut self,
            pos: (i32, i32),
            width: usize,
            height: usize,
            bpp: u8,
            packed: &[u8],
            fg: Color,
            clip: IRect,
        ) {
            self.blend_mask_clipped_calls += 1;
            self.inner
                .blend_alpha_mask_clipped(pos, width, height, bpp, packed, fg, clip);
        }
    }

    /// Reference wrapper omitting `blend_alpha_mask` and `blend_alpha_mask_clipped` to force scalar fallback.
    struct FallbackCanvas<'a, C: Canvas + ?Sized>(&'a mut C);

    impl<C: Canvas + ?Sized> Canvas for FallbackCanvas<'_, C> {
        fn clip_rect(&self) -> IRect {
            self.0.clip_rect()
        }
        fn clear(&mut self, color: Color) {
            self.0.clear(color);
        }
        fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
            self.0.set_pixel(x, y, color);
        }
        fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
            self.0.blend_pixel(x, y, fg, alpha);
        }
        fn fill_rect(&mut self, rect: IRect, color: Color) {
            self.0.fill_rect(rect, color);
        }
    }

    #[test]
    fn draw_text_line_and_dyn_canvas_wrap_hit_clipped_mask_fast_path() {
        let strip_rect = IRect::new(0, 0, 48, 24);
        let fg = Color::rgb(0xe8, 0xf2, 0xff);
        let bg_px = Rgb565(0x18c5);
        let partial_clips = [
            IRect::new(4, 3, 28, 12), // all 4 edges clip glyphs
            IRect::new(0, 5, 19, 9),  // right + top + bottom clip
            IRect::new(7, 0, 25, 11), // left + bottom clip
        ];

        for &clip in &partial_clips {
            // 1) draw_text_line(&font, &mut ClippedCanvas::new(&mut spy, clip), ...)
            let mut fast_buf = [bg_px; 48 * 24];
            let mut ref_buf = [bg_px; 48 * 24];
            {
                let mut strip = StripBuffer::new(strip_rect, &mut fast_buf).unwrap();
                let mut spy = SpyCanvas::new(&mut strip);
                {
                    let mut clipped = ClippedCanvas::new(&mut spy, clip);
                    draw_text_line(&FONT_CJK_15_4BPP, &mut clipped, 2, 2, "控制面板", fg, None);
                }
                assert!(
                    spy.blend_mask_clipped_calls > 0,
                    "expected blend_alpha_mask_clipped fast path for clip={clip:?}"
                );
                assert_eq!(
                    spy.blend_pixel_calls, 0,
                    "unexpected scalar blend_pixel fallback for clip={clip:?}"
                );
            }
            {
                let mut strip = StripBuffer::new(strip_rect, &mut ref_buf).unwrap();
                let mut fallback = FallbackCanvas(&mut strip);
                let mut clipped = ClippedCanvas::new(&mut fallback, clip);
                draw_text_line(&FONT_CJK_15_4BPP, &mut clipped, 2, 2, "控制面板", fg, None);
            }
            assert_eq!(
                fast_buf, ref_buf,
                "draw_text_line fast path diverged from scalar fallback for clip={clip:?}"
            );

            // 2) ClippedCanvas wrapping DynCanvasWrap (directly exercises DynCanvasWrap::blend_alpha_mask_clipped)
            let mut wrap_buf = [bg_px; 48 * 24];
            {
                let mut strip = StripBuffer::new(strip_rect, &mut wrap_buf).unwrap();
                let mut spy = SpyCanvas::new(&mut strip);
                {
                    let mut dyn_wrap = DynCanvasWrap(&mut spy);
                    let mut clipped = ClippedCanvas::new(&mut dyn_wrap, clip);
                    FONT_CJK_15_4BPP.draw_line_dyn(&mut clipped, 2, 2, "控制面板", fg, None);
                }
                assert!(
                    spy.blend_mask_clipped_calls > 0,
                    "DynCanvasWrap must forward blend_alpha_mask_clipped for clip={clip:?}"
                );
                assert_eq!(
                    spy.blend_pixel_calls, 0,
                    "DynCanvasWrap fell back to scalar blend_pixel for clip={clip:?}"
                );
            }
            assert_eq!(
                wrap_buf, ref_buf,
                "ClippedCanvas<DynCanvasWrap> diverged from scalar fallback for clip={clip:?}"
            );

            // 3) draw_text_wrapped through ClippedCanvas also stays on fast path
            let mut wrapped_fast = [bg_px; 48 * 24];
            let mut wrapped_ref = [bg_px; 48 * 24];
            {
                let mut strip = StripBuffer::new(strip_rect, &mut wrapped_fast).unwrap();
                let mut spy = SpyCanvas::new(&mut strip);
                {
                    let mut clipped = ClippedCanvas::new(&mut spy, clip);
                    draw_text_wrapped(&FONT_CJK_15_4BPP, &mut clipped, 2, 2, 32, "控制面板", fg);
                }
                assert!(spy.blend_mask_clipped_calls > 0);
                assert_eq!(spy.blend_pixel_calls, 0);
            }
            {
                let mut strip = StripBuffer::new(strip_rect, &mut wrapped_ref).unwrap();
                let mut fallback = FallbackCanvas(&mut strip);
                let mut clipped = ClippedCanvas::new(&mut fallback, clip);
                draw_text_wrapped(&FONT_CJK_15_4BPP, &mut clipped, 2, 2, 32, "控制面板", fg);
            }
            assert_eq!(wrapped_fast, wrapped_ref);
        }
    }

    #[test]
    fn packed_font_kerning_table_measure_draw_and_wrap_match() {
        static GLYPHS: [PackedGlyph; 4] = [
            PackedGlyph { ch: 'A', advance_x: 6, offset_x: 0, offset_y: 0, width: 1, height: 1, data_offset: 0 },
            PackedGlyph { ch: 'T', advance_x: 6, offset_x: 0, offset_y: 0, width: 1, height: 1, data_offset: 0 },
            PackedGlyph { ch: 'V', advance_x: 6, offset_x: 0, offset_y: 0, width: 1, height: 1, data_offset: 0 },
            PackedGlyph { ch: 'o', advance_x: 5, offset_x: 0, offset_y: 0, width: 1, height: 1, data_offset: 0 },
        ];
        static DATA: [u8; 1] = [0xFF];
        static KERN: [KernPair; 2] = [
            KernPair { left: 'A', right: 'V', dx: -2 },
            KernPair { left: 'T', right: 'o', dx: -1 },
        ];
        static FONT_KERNED: PackedFont = PackedFont {
            line_height: 8,
            ascent: 7,
            bpp: 1,
            glyphs: &GLYPHS,
            data: &DATA,
            kern_pairs: &KERN,
        };
        static FONT_PLAIN: PackedFont = PackedFont {
            line_height: 8,
            ascent: 7,
            bpp: 1,
            glyphs: &GLYPHS,
            data: &DATA,
            kern_pairs: &[],
        };

        // Hit pairs: AV (-2), To (-1)
        assert_eq!(FONT_KERNED.kern_pair('A', 'V'), -2);
        assert_eq!(FONT_KERNED.kern_pair('T', 'o'), -1);
        // Miss pairs and empty-table fast path
        assert_eq!(FONT_KERNED.kern_pair('V', 'A'), 0);
        assert_eq!(FONT_PLAIN.kern_pair('A', 'V'), 0);

        // measure_line matches draw_line_dyn returned width
        let (w_av, _) = FONT_KERNED.measure_line("AV");
        assert_eq!(w_av, 6 + 6 - 2);
        let (w_to, _) = FONT_KERNED.measure_line("To");
        assert_eq!(w_to, 6 + 5 - 1);
        let (w_va, _) = FONT_KERNED.measure_line("VA");
        assert_eq!(w_va, 6 + 6);
        let (w_plain, _) = FONT_PLAIN.measure_line("AV");
        assert_eq!(w_plain, 12);

        let mut buf = [Rgb565(0); 32 * 16];
        let mut strip = StripBuffer::new(IRect::new(0, 0, 32, 16), &mut buf).unwrap();
        let rect_av = FONT_KERNED.draw_line_dyn(&mut strip, 0, 0, "AV", Color::WHITE, None);
        assert_eq!(rect_av.width(), w_av);
        let rect_to = FONT_KERNED.draw_line_dyn(&mut strip, 0, 0, "To", Color::WHITE, None);
        assert_eq!(rect_to.width(), w_to);

        // Newline resets kerning for the first character on the next line
        let lines: Vec<&str> = WrappedLineIter::new(&FONT_KERNED, "A\nV", 32).collect();
        assert_eq!(lines, vec!["A", "V"]);
        assert_eq!(FONT_KERNED.measure_line("A\nV").0, 6);
    }

    #[test]
    fn font_usage_coverage_bpp_and_metrics_invariance() {
        assert_eq!(FontUsage::Monochrome.coverage_bpp(), 1);
        assert_eq!(FontUsage::Heading.coverage_bpp(), 2);
        assert_eq!(FontUsage::Body.coverage_bpp(), 4);
        assert_eq!(FontUsage::SmallBody.coverage_bpp(), 8);

        static GLYPHS: [PackedGlyph; 1] = [PackedGlyph {
            ch: 'A',
            width: 4,
            height: 4,
            offset_x: 0,
            offset_y: 1,
            advance_x: 5,
            data_offset: 0,
        }];
        // 4x4 = 16 pixels: 1bpp=2B, 2bpp=4B, 4bpp=8B, 8bpp=16B
        static DATA_1BPP: [u8; 2] = [0xFF; 2];
        static DATA_2BPP: [u8; 4] = [0xAA; 4];
        static DATA_4BPP: [u8; 8] = [0xF0; 8];
        static DATA_8BPP: [u8; 16] = [0x80; 16];

        let fonts = [
            PackedFont {
                line_height: 8,
                ascent: 6,
                bpp: FontUsage::Monochrome.coverage_bpp(),
                glyphs: &GLYPHS,
                data: &DATA_1BPP,
                kern_pairs: &[],
            },
            PackedFont {
                line_height: 8,
                ascent: 6,
                bpp: FontUsage::Heading.coverage_bpp(),
                glyphs: &GLYPHS,
                data: &DATA_2BPP,
                kern_pairs: &[],
            },
            PackedFont {
                line_height: 8,
                ascent: 6,
                bpp: FontUsage::Body.coverage_bpp(),
                glyphs: &GLYPHS,
                data: &DATA_4BPP,
                kern_pairs: &[],
            },
            PackedFont {
                line_height: 8,
                ascent: 6,
                bpp: FontUsage::SmallBody.coverage_bpp(),
                glyphs: &GLYPHS,
                data: &DATA_8BPP,
                kern_pairs: &[],
            },
        ];

        for pair in fonts.windows(2) {
            assert!(pair[0].matches_metrics(&pair[1]));
            assert_eq!(pair[0].measure_line("AA"), pair[1].measure_line("AA"));
            assert_eq!(pair[0].ascent(), pair[1].ascent());
            assert!(pair[0].asset_bytes() < pair[1].asset_bytes());
        }

        // Render on both dark and light backgrounds for every bit depth.
        let strip_rect = IRect::new(0, 0, 16, 12);
        for (bg, fg) in [
            (Rgb565(0x0000), Color::rgb(0xFF, 0xFF, 0xFF)),
            (Rgb565(0xFFFF), Color::rgb(0x00, 0x00, 0x00)),
        ] {
            for f in &fonts {
                let mut buf = [bg; 16 * 12];
                let mut strip = StripBuffer::new(strip_rect, &mut buf).unwrap();
                let drawn = draw_text_line(f, &mut strip, 1, 1, "AA", fg, None);
                assert_eq!(drawn, IRect::new(1, 1, 10, 8));
            }
        }
    }

    #[test]
    fn box_drawing_3_row_cross_is_seamless_on_mono_page_and_rgb565_strips() {
        use crate::pixel::Pixel;
        use crate::surface::MonoPageBuffer;

        // Tall line box (10px) exceeding Font5x7 ink height (7px) to verify vertical continuity.
        struct TallCellFont;
        impl TextFont for TallCellFont {
            fn line_height(&self) -> i32 {
                10
            }
            fn ascent(&self) -> i32 {
                7
            }
            fn char_advance(&self, _ch: char) -> i32 {
                6
            }
            fn draw_line_dyn(
                &self,
                canvas: &mut dyn Canvas,
                x: i32,
                y: i32,
                text: &str,
                fg: Color,
                bg: Option<Color>,
            ) -> IRect {
                FONT_5X7.draw_line_dyn(canvas, x, y, text, fg, bg)
            }
        }

        let font = TallCellFont;
        let rows = ["┌─┬─┐", "├─┼─┤", "└─┴─┘"];
        let lh = font.line_height();
        let cw = font.char_advance('─');
        let fg = Color::WHITE;
        let fg565 = Rgb565::from_color(fg);
        let bg565 = Rgb565(0);

        // 1) Monochrome page buffer (32x32 -> 4 pages of 8 rows)
        let mut mono_buf = [0u8; 32 * 4];
        for page in 0u8..4 {
            let py = (page as i32) * 8;
            let rect = IRect::new(0, py, 32, 8);
            let mut mono = MonoPageBuffer::new(page, rect, &mut mono_buf[(page as usize) * 32..][..32]).unwrap();
            for (r, line) in rows.iter().enumerate() {
                draw_text_line_with_box_drawing(
                    &font,
                    &mut mono,
                    (0, (r as i32) * lh),
                    line,
                    fg,
                    None,
                    true,
                );
            }
        }
        let mono_on = |x: i32, y: i32| -> bool {
            let page = (y / 8) as usize;
            let bit = (y % 8) as u8;
            (mono_buf[page * 32 + x as usize] >> bit) & 1 != 0
        };

        // 2) RGB565 strip buffers (2 strips of height 15 covering y = 0..30)
        let mut strip_pixels = [bg565; 32 * 30];
        for strip_idx in 0..2 {
            let sy = strip_idx * 15;
            let rect = IRect::new(0, sy, 32, 15);
            let mut strip = StripBuffer::new(rect, &mut strip_pixels[(sy as usize) * 32..][..32 * 15]).unwrap();
            for (r, line) in rows.iter().enumerate() {
                draw_text_line_with_box_drawing(
                    &font,
                    &mut strip,
                    (0, (r as i32) * lh),
                    line,
                    fg,
                    None,
                    true,
                );
            }
        }
        let rgb_on = |x: i32, y: i32| -> bool { strip_pixels[(y as usize) * 32 + x as usize] == fg565 };

        // Vertical strokes at columns 0, 2, 4 must be continuous from top center (y=5) to bottom center (y=25).
        for col in [0i32, 2, 4] {
            let cx = col * cw + cw / 2;
            for y in (lh / 2)..=(2 * lh + lh / 2) {
                assert!(mono_on(cx, y), "mono vertical gap at ({cx}, {y})");
                assert!(rgb_on(cx, y), "rgb565 vertical gap at ({cx}, {y})");
            }
        }
        // Horizontal strokes at rows 0, 1, 2 must be continuous from left center to right center.
        for row in 0..3i32 {
            let cy = row * lh + lh / 2;
            for x in (cw / 2)..=(4 * cw + cw / 2) {
                assert!(mono_on(x, cy), "mono horizontal gap at ({x}, {cy})");
                assert!(rgb_on(x, cy), "rgb565 horizontal gap at ({x}, {cy})");
            }
        }
    }

    #[test]
    fn line_ink_bounds_tracks_overhang_space_and_descender_without_changing_advance() {
        // 1-bpp solid glyph bitmaps (sorted by Unicode scalar value for binary search).
        // ' ' : empty 0x0 with advance 4
        // 'L' : negative left bearing (offset_x = -2), width 6, advance 4 -> [-2, 4)
        // 'g' : descender extending below line_height (10): offset_y = 6, height 7 -> [6, 13)
        // 'f' : italic right overhang (offset_x = 1), width 8, advance 5 -> [1, 9)
        static DATA: [u8; 32] = [0xFF; 32];
        static GLYPHS: [PackedGlyph; 4] = [
            PackedGlyph {
                ch: ' ',
                advance_x: 4,
                offset_x: 0,
                offset_y: 0,
                width: 0,
                height: 0,
                data_offset: 0,
            },
            PackedGlyph {
                ch: 'L',
                advance_x: 4,
                offset_x: -2,
                offset_y: 1,
                width: 6,
                height: 8,
                data_offset: 0,
            },
            PackedGlyph {
                ch: 'f',
                advance_x: 5,
                offset_x: 1,
                offset_y: 0,
                width: 8,
                height: 9,
                data_offset: 0,
            },
            PackedGlyph {
                ch: 'g',
                advance_x: 5,
                offset_x: 0,
                offset_y: 6,
                width: 5,
                height: 7,
                data_offset: 0,
            },
        ];
        static TEST_FONT: PackedFont = PackedFont {
            line_height: 10,
            ascent: 8,
            bpp: 1,
            glyphs: &GLYPHS,
            data: &DATA,
            kern_pairs: &[],
        };

        // Space has no ink bounds, but still advances layout width.
        assert!(TEST_FONT.line_ink_bounds(10, 4, "   ").is_empty());
        assert_eq!(TEST_FONT.measure_line("   "), (12, 10));

        // Layout width is purely the sum of advances: 4 + 4 + 5 + 5 = 18.
        assert_eq!(TEST_FONT.measure_line("L gf"), (18, 10));

        // Ink bounds at (10, 4):
        // 'L' at x=10: [8, 14) x [5, 13)
        // ' ' at x=14: EMPTY
        // 'g' at x=18: [18, 23) x [10, 17)
        // 'f' at x=23: [24, 32) x [4, 13)
        // Union: x=[8, 32), y=[4, 17) -> IRect::new(8, 4, 24, 13)
        let ink = TEST_FONT.line_ink_bounds(10, 4, "L gf");
        assert_eq!(ink, IRect::new(8, 4, 24, 13));

        // Verify union of old & new ink bounds covers every pixel changed by moving/replacing text.
        let rect = IRect::new(0, 0, 48, 28);
        let bg = Rgb565(0x0000);
        let fg = Color::rgb(0xFF, 0xFF, 0xFF);
        let mut old_buf = [bg; 48 * 28];
        let mut new_buf = [bg; 48 * 28];

        let old_ink = TEST_FONT.line_ink_bounds(10, 4, "L gf");
        let new_ink = TEST_FONT.line_ink_bounds(14, 6, "L f");
        let erase_union = old_ink.union(new_ink);

        {
            let mut s = StripBuffer::new(rect, &mut old_buf).unwrap();
            draw_text_line(&TEST_FONT, &mut s, 10, 4, "L gf", fg, None);
        }
        {
            let mut s = StripBuffer::new(rect, &mut new_buf).unwrap();
            draw_text_line(&TEST_FONT, &mut s, 14, 6, "L f", fg, None);
        }

        let mut changed = 0usize;
        for y in 0..28i32 {
            for x in 0..48i32 {
                let idx = (y * 48 + x) as usize;
                if old_buf[idx] != new_buf[idx] {
                    changed += 1;
                    assert!(
                        x >= erase_union.x0
                            && x < erase_union.x1
                            && y >= erase_union.y0
                            && y < erase_union.y1,
                        "changed pixel ({x}, {y}) outside erase union {erase_union:?}"
                    );
                }
            }
        }
        assert!(changed > 0);
    }

    #[test]
    fn box_drawing_disabled_matches_original_font_path() {
        let rect = IRect::new(0, 0, 48, 12);
        let fg = Color::WHITE;
        let bg = Rgb565(0x1020);
        let mut a = [bg; 48 * 12];
        let mut b = [bg; 48 * 12];
        {
            let mut sa = StripBuffer::new(rect, &mut a).unwrap();
            draw_text_line(&FONT_5X7, &mut sa, 2, 2, "A┌┼┐B", fg, None);
        }
        {
            let mut sb = StripBuffer::new(rect, &mut b).unwrap();
            draw_text_line_with_box_drawing(&FONT_5X7, &mut sb, (2, 2), "A┌┼┐B", fg, None, false);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn glyph_cache_isolates_fonts_and_missing_glyphs() {
        use crate::cjk_fonts::{FONT_CJK_12_1BPP, FONT_CJK_15_4BPP, FONT_CJK_20_4BPP};

        let mut cache = GlyphCache::<8>::new();
        let samples = ['0', '9', ':', '中', '文', '控', '制', '面', '板', '龘', '🚀'];

        for &ch in &samples {
            let direct_12 = FONT_CJK_12_1BPP.lookup(ch);
            let cached_12 = FONT_CJK_12_1BPP.lookup_cached(&mut cache, ch);
            assert_eq!(cached_12, direct_12);

            let direct_15 = FONT_CJK_15_4BPP.lookup(ch);
            let cached_15 = FONT_CJK_15_4BPP.lookup_cached(&mut cache, ch);
            assert_eq!(cached_15, direct_15);

            let direct_20 = FONT_CJK_20_4BPP.lookup(ch);
            let cached_20 = FONT_CJK_20_4BPP.lookup_cached(&mut cache, ch);
            assert_eq!(cached_20, direct_20);
        }

        // Negative cache for missing glyph must hit on second lookup in same font
        // and stay isolated from other fonts.
        cache.clear();
        cache.reset_stats();
        assert!(FONT_CJK_15_4BPP.lookup_cached(&mut cache, '龘').is_none());
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 0);
        assert!(FONT_CJK_15_4BPP.lookup_cached(&mut cache, '龘').is_none());
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 1);

        // Switching fonts must not reuse the previous font's cached glyph pointer/advance.
        let mut cache_switch = GlyphCache::<8>::new();
        let a_12 = FONT_CJK_12_1BPP.lookup_cached(&mut cache_switch, '控');
        let a_20 = FONT_CJK_20_4BPP.lookup_cached(&mut cache_switch, '控');
        assert_eq!(a_12, FONT_CJK_12_1BPP.lookup('控'));
        assert_eq!(a_20, FONT_CJK_20_4BPP.lookup('控'));
    }

    #[test]
    fn glyph_cache_0_8_32_hit_rates_and_consistency() {
        use crate::cjk_fonts::FONT_CJK_15_4BPP;

        let clock = "12:34:56";
        let repeated_cjk = "控制面板温度状态";
        let cold = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz控制面板温度";

        fn run_workload<const N: usize>(text: &str, rounds: usize) -> GlyphCacheStats {
            let mut cache = GlyphCache::<N>::new();
            for _ in 0..rounds {
                for ch in text.chars() {
                    let got = FONT_CJK_15_4BPP.lookup_cached(&mut cache, ch);
                    assert_eq!(got, FONT_CJK_15_4BPP.lookup(ch));
                }
            }
            cache.stats()
        }

        // Clock digits: 0 slots -> 0% hit, 8/32 slots -> high hit rate after warmup.
        let c0 = run_workload::<0>(clock, 20);
        let c8 = run_workload::<8>(clock, 20);
        let c32 = run_workload::<32>(clock, 20);
        assert_eq!(c0.hits, 0);
        assert_eq!(c0.misses, c0.lookups);
        assert!(c8.hits > 0);
        assert!(c32.hits >= c8.hits);

        // Repeated CJK: 32 slots should capture the working set better than or equal to 8.
        let k0 = run_workload::<0>(repeated_cjk, 20);
        let k8 = run_workload::<8>(repeated_cjk, 20);
        let k32 = run_workload::<32>(repeated_cjk, 20);
        assert_eq!(k0.hits, 0);
        assert!(k32.hits >= k8.hits);

        // Cold workload: 0 slots still 0 hits, larger cache >= smaller cache.
        let w0 = run_workload::<0>(cold, 1);
        let w8 = run_workload::<8>(cold, 1);
        let w32 = run_workload::<32>(cold, 1);
        assert_eq!(w0.hits, 0);
        assert_eq!(w8.lookups, w0.lookups);
        assert_eq!(w32.lookups, w0.lookups);
    }

    #[test]
    fn wrapped_text_cache_matches_iter_and_invalidates_precisely() {
        let font = &FONT_5X7;
        let cases: &[(&str, i32)] = &[
            ("", 64),
            ("a\nb\n\nc", 64),
            ("\nleading and trailing\n", 48),
            ("Hello world from Mio embedded UI", 54),
            ("控制面板 Hello World 测试", 40),
            ("SUPERLONGUNSPACEDTOKEN", 30),
        ];

        let mut cache = WrappedTextCache::<16>::new();
        for (idx, &(text, max_w)) in cases.iter().enumerate() {
            let ver = idx as u64 + 1;
            let hit_first = cache.update(ver, font, text, max_w);
            assert!(!hit_first, "first update for case {idx} must rebuild");
            assert!(!cache.is_truncated());

            let expected: std::vec::Vec<&str> =
                WrappedLineIter::new(font, text, max_w).collect();
            let got: std::vec::Vec<&str> = cache
                .lines()
                .iter()
                .map(|s| s.slice(text).expect("span in bounds"))
                .collect();
            assert_eq!(got, expected, "line mismatch for case {idx}: {text:?}");
            assert_eq!(cache.measured_size(), measure_text_wrapped(font, text, max_w));

            // Second update with identical key must hit cache.
            assert!(cache.update(ver, font, text, max_w));

            // Changing max_width invalidates.
            assert!(!cache.update(ver, font, text, max_w + 12));
            assert!(cache.update(ver, font, text, max_w + 12));
        }

        // Same-length replacement caught by text_version bump.
        let text_a = "AAAA BBBB";
        let text_b = "WWWW WWWW";
        assert_eq!(text_a.len(), text_b.len());
        assert!(!cache.update(100, font, text_a, 42));
        let lines_a: std::vec::Vec<&str> = cache
            .lines()
            .iter()
            .map(|s| s.slice(text_a).unwrap())
            .collect();
        // Same version would hit (documented contract); bumped version rebuilds.
        assert!(!cache.update(101, font, text_b, 42));
        let lines_b: std::vec::Vec<&str> = cache
            .lines()
            .iter()
            .map(|s| s.slice(text_b).unwrap())
            .collect();
        assert_eq!(lines_a, WrappedLineIter::new(font, text_a, 42).collect::<std::vec::Vec<_>>());
        assert_eq!(lines_b, WrappedLineIter::new(font, text_b, 42).collect::<std::vec::Vec<_>>());

        // Font change invalidates.
        {
            use crate::cjk_fonts::FONT_CJK_15_4BPP;
            let hit = cache.update(101, &FONT_CJK_15_4BPP, text_b, 42);
            assert!(!hit, "changing font must invalidate cache");
        }

        // Explicit invalidate clears validity.
        cache.invalidate();
        assert!(cache.lines().is_empty());
        assert!(!cache.is_truncated());
        assert!(!cache.update(101, font, text_b, 42));
    }

    #[test]
    fn wrapped_text_cache_handles_capacity_exhaustion() {
        let font = &FONT_5X7;
        let text = "line1\nline2\nline3\nline4\nline5";
        let mut cache = WrappedTextCache::<3>::new();
        assert!(!cache.update(1, font, text, 64));
        assert!(cache.is_truncated());
        assert_eq!(cache.lines().len(), 3);
        let got: std::vec::Vec<&str> = cache
            .lines()
            .iter()
            .map(|s| s.slice(text).unwrap())
            .collect();
        assert_eq!(got, ["line1", "line2", "line3"]);
        // Still hits cache on subsequent frames.
        assert!(cache.update(1, font, text, 64));
    }

    #[test]
    fn wrapped_text_cache_100_frame_hit_vs_invalidation() {
        let font = &FONT_5X7;
        let text = "Mio embedded UI engine\nStatic paragraph layout cache\nMixed CJK 控制面板 test\nLine four";
        let mut cache = WrappedTextCache::<16>::new();

        // Warm once, then measure 100 cache hits.
        let _ = cache.measure(1, font, text, 80);
        let t_hit = std::time::Instant::now();
        let mut acc = 0i32;
        for _ in 0..100 {
            let (w, h) = cache.measure(1, font, text, 80);
            acc = acc.wrapping_add(w + h);
        }
        let hit_ns = t_hit.elapsed().as_nanos();

        // Measure 100 invalidations (bumping version each frame).
        let t_miss = std::time::Instant::now();
        for v in 2..102u64 {
            let (w, h) = cache.measure(v, font, text, 80);
            acc = acc.wrapping_add(w + h);
        }
        let miss_ns = t_miss.elapsed().as_nanos();

        assert!(acc > 0);
        assert!(hit_ns <= miss_ns || miss_ns > 0);
        std::println!(
            "WrappedTextCache 100 frames (host): hit={hit_ns}ns, invalidate={miss_ns}ns"
        );
    }

    #[test]
    fn font_fallback_chain_width_baseline_clip_and_lookup_bound() {
        use crate::cjk_fonts::FONT_CJK_12_1BPP;

        let fg = Color::rgb(0xff, 0xff, 0xff);
        let bg = Rgb565(0x0000);
        let strip_rect = IRect::new(0, 0, 128, 32);

        // Primary: FONT_5X7 (ascent=7, line_height=7)
        // Fallback 1: FONT_CJK_12_1BPP
        // Fallback 2: FONT_CJK_15_4BPP
        let chain =
            FontFallbackChain::<2>::with_fallbacks(&FONT_5X7, &[&FONT_CJK_12_1BPP, &FONT_CJK_15_4BPP]);
        assert_eq!(chain.len(), 3);
        assert_eq!(chain.max_lookups(), 3);
        assert!(!chain.is_empty());

        // Chain metrics use max across active fonts for shared baseline alignment.
        let expected_lh = TextFont::line_height(&FONT_5X7)
            .max(FONT_CJK_12_1BPP.line_height())
            .max(FONT_CJK_15_4BPP.line_height());
        let expected_ascent = FONT_5X7
            .ascent()
            .max(FONT_CJK_12_1BPP.ascent())
            .max(FONT_CJK_15_4BPP.ascent());
        assert_eq!(chain.line_height(), expected_lh);
        assert_eq!(chain.ascent(), expected_ascent);

        // Worst-case lookup counts: Latin hits primary (1), missing non-ASCII exhausts all (3).
        assert_eq!(chain.resolve_glyph('A').1, 1);
        assert!(chain.resolve_glyph('A').0.is_some());
        assert!(chain.resolve_glyph('控').0.is_some());
        assert!(chain.resolve_glyph('控').1 <= chain.max_lookups());
        let (missing_font, missing_lookups) = chain.resolve_glyph('\u{1F680}');
        assert!(missing_font.is_none());
        assert_eq!(missing_lookups, chain.max_lookups());

        // Mixed Latin, CJK, symbol, and all-missing text: measure_line == draw_text_line width.
        let samples = ["Hi", "控制", "A控!", "A控\u{1F680}"];
        for sample in samples {
            let (mw, mh) = chain.measure_line(sample);
            let mut buf = [bg; 128 * 32];
            let mut strip = StripBuffer::new(strip_rect, &mut buf).unwrap();
            let drawn = draw_text_line(&chain, &mut strip, 2, 4, sample, fg, None);
            assert_eq!(drawn.width(), mw, "width mismatch for {sample:?}");
            assert_eq!(drawn.height(), mh, "height mismatch for {sample:?}");
        }

        // Clipped draw still reports full logical advance width and respects clip bounds.
        let mut buf = [bg; 128 * 32];
        let clip = IRect::new(4, 6, 20, 10);
        {
            let mut strip = StripBuffer::new(strip_rect, &mut buf).unwrap();
            let mut clipped = ClippedCanvas::new(&mut strip, clip);
            let (mw, _) = chain.measure_line("A控\u{1F680}");
            let r = draw_text_line(&chain, &mut clipped, 2, 4, "A控\u{1F680}", fg, None);
            assert_eq!(r.width(), mw);
        }
        for py in 0..32 {
            for px in 0..128 {
                if !clip.contains(px, py) {
                    assert_eq!(buf[(py * 128 + px) as usize], bg);
                }
            }
        }

        // Bounded capacity check: push_fallback rejects beyond N.
        let mut bounded = FontFallbackChain::<1>::new(&FONT_5X7);
        assert!(bounded.push_fallback(&FONT_CJK_12_1BPP));
        assert!(!bounded.push_fallback(&FONT_CJK_15_4BPP));
        assert_eq!(bounded.max_lookups(), 2);
    }

    #[test]
    fn baseline_align_temperature_and_unit_with_font_swap() {
        let icon_bottom = InlineMetrics::from_graphic(12, BaselineAnchor::Bottom);
        let icon_center = InlineMetrics::from_graphic(12, BaselineAnchor::Center);
        let icon_top = InlineMetrics::from_graphic(12, BaselineAnchor::Top);
        let icon_custom = InlineMetrics::from_graphic(12, BaselineAnchor::Offset(9));
        assert_eq!((icon_bottom.ascent, icon_bottom.descent), (12, 0));
        assert_eq!((icon_center.ascent, icon_center.descent), (6, 6));
        assert_eq!((icon_top.ascent, icon_top.descent), (0, 12));
        assert_eq!((icon_custom.ascent, icon_custom.descent), (9, 3));

        // Temperature value ("23.5") in 20px font + unit ("°C") in 12px font + bottom-anchored icon
        let line_top = 10;
        let value = InlineMetrics::from_font(&crate::FONT_CJK_20_4BPP);
        let unit = InlineMetrics::from_font(&crate::FONT_CJK_12_1BPP);
        let items = [icon_bottom, value, unit];
        let metrics = BaselineLineMetrics::from_slice(&items);
        let baseline = metrics.baseline_y(line_top);

        assert_eq!(metrics.baseline_offset, metrics.max_ascent);
        assert_eq!(metrics.line_height, metrics.max_ascent + metrics.max_descent);
        for item in items {
            let y = metrics.item_y(line_top, item);
            assert_eq!(y + item.ascent, baseline);
            assert_eq!(metrics.top_padding(item), y - line_top);
            assert_eq!(
                metrics.bottom_padding(item),
                (line_top + metrics.line_height) - (y + item.height())
            );
            assert!(y >= line_top, "element top clipped");
            assert!(
                y + item.height() <= line_top + metrics.line_height,
                "element bottom clipped"
            );
        }

        // Swap unit font to 15px and value font to 5x7; recomputed line box must still fit all glyphs.
        let swapped = [
            icon_center,
            InlineMetrics::from_font(&FONT_5X7),
            InlineMetrics::from_font(&FONT_CJK_15_4BPP),
        ];
        let swapped_metrics = BaselineLineMetrics::from_slice(&swapped);
        for item in swapped {
            let y = swapped_metrics.item_y(line_top, item);
            assert!(y >= line_top);
            assert!(y + item.height() <= line_top + swapped_metrics.line_height);
        }

        assert_eq!(
            BaselineLineMetrics::from_slice(&[]),
            BaselineLineMetrics::default()
        );
    }
}

/// Truncation strategy for single-line text exceeding a pixel width budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EllipsisMode {
    /// Keep the leading characters and append an ellipsis (`"Hello Wo..."`).
    #[default]
    End,
    /// Prepend an ellipsis and keep the trailing characters (`"...llo World"`).
    Start,
    /// Keep both leading and trailing characters around an ellipsis (`"Hel...rld"`).
    Middle,
}

/// Zero-heap layout result produced by [`layout_text_ellipsis`].
///
/// All string slices are guaranteed to lie on valid UTF-8 codepoint boundaries and to avoid
/// splitting common Unicode combining marks from their base character. The rendered pixel width
/// satisfies `self.width <= max_width` whenever `max_width >= 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EllipsisLayout<'a> {
    /// Leading slice of the original text.
    pub prefix: &'a str,
    /// Ellipsis marker (`"…"`, `"..."`, or `""` when untruncated or too narrow to fit).
    pub ellipsis: &'a str,
    /// Trailing slice of the original text (non-empty only for [`EllipsisMode::Start`] /
    /// [`EllipsisMode::Middle`]).
    pub suffix: &'a str,
    /// Total measured advance width in physical pixels.
    pub width: i32,
    /// Whether the input text was truncated (including stopping at `'\n'`).
    pub truncated: bool,
}

impl<'a> EllipsisLayout<'a> {
    /// Writes `prefix + ellipsis + suffix` into a stack [`crate::text::FixedText`] buffer.
    pub fn write_to<const N: usize>(&self, out: &mut crate::text::FixedText<N>) {
        out.push_str(self.prefix);
        out.push_str(self.ellipsis);
        out.push_str(self.suffix);
    }

    /// Draws the laid-out slices sequentially at `(x, y)` and returns the bounding rectangle.
    pub fn draw<C: Canvas + ?Sized>(
        &self,
        font: &dyn TextFont,
        canvas: &mut C,
        x: i32,
        y: i32,
        fg: Color,
        bg: Option<Color>,
    ) -> IRect {
        let lh = font.line_height();
        let mut cursor_x = x;
        let mut wrap = DynCanvasWrap(canvas);
        if !self.prefix.is_empty() {
            let r = font.draw_line_dyn(&mut wrap, cursor_x, y, self.prefix, fg, bg);
            cursor_x += r.width();
        }
        if !self.ellipsis.is_empty() {
            let r = font.draw_line_dyn(&mut wrap, cursor_x, y, self.ellipsis, fg, bg);
            cursor_x += r.width();
        }
        if !self.suffix.is_empty() {
            let r = font.draw_line_dyn(&mut wrap, cursor_x, y, self.suffix, fg, bg);
            cursor_x += r.width();
        }
        IRect::new(x, y, (cursor_x - x).max(0), lh)
    }
}

/// Returns `true` for common Unicode combining diacritical marks so truncation does not leave a
/// dangling mark detached from its base character.
#[inline]
pub const fn is_combining_mark(ch: char) -> bool {
    let u = ch as u32;
    (u >= 0x0300 && u <= 0x036F)
        || (u >= 0x1AB0 && u <= 0x1AFF)
        || (u >= 0x1DC0 && u <= 0x1DFF)
        || (u >= 0x20D0 && u <= 0x20FF)
        || (u >= 0xFE20 && u <= 0xFE2F)
}

/// Computes a zero-heap single-line truncation layout fitting within `max_width` pixels.
///
/// Scope:
/// - Single-line: stops at the first `'\n'`.
/// - UTF-8 safe: only cuts on valid `char` boundaries and keeps common combining marks attached
///   to their base character.
/// - Ellipsis glyph fallback: uses `font.ellipsis_str()` (`"\u{2026}"` when present in a
///   [`PackedFont`], otherwise ASCII `"..."`). If even the ellipsis exceeds `max_width`, falls
///   back to hard truncation with `ellipsis: ""`.
pub fn layout_text_ellipsis<'a>(
    font: &dyn TextFont,
    text: &'a str,
    max_width: i32,
    mode: EllipsisMode,
) -> EllipsisLayout<'a> {
    if text.is_empty() {
        return EllipsisLayout {
            prefix: "",
            ellipsis: "",
            suffix: "",
            width: 0,
            truncated: false,
        };
    }
    if max_width <= 0 {
        return EllipsisLayout {
            prefix: "",
            ellipsis: "",
            suffix: "",
            width: 0,
            truncated: true,
        };
    }

    let (line, has_newline) = match text.find('\n') {
        Some(idx) => (&text[..idx], true),
        None => (text, false),
    };

    let (full_w, _) = font.measure_line(line);
    if full_w <= max_width {
        return EllipsisLayout {
            prefix: line,
            ellipsis: "",
            suffix: "",
            width: full_w,
            truncated: has_newline,
        };
    }

    let ellipsis = font.ellipsis_str();
    let (ell_w, _) = font.measure_line(ellipsis);

    // If even the ellipsis does not fit, hard-truncate without an ellipsis marker.
    if ell_w > max_width {
        let (end, w) = fit_prefix_width(font, line, max_width);
        return EllipsisLayout {
            prefix: &line[..end],
            ellipsis: "",
            suffix: "",
            width: w,
            truncated: true,
        };
    }

    let avail = max_width - ell_w;
    match mode {
        EllipsisMode::End => {
            let (end, pw) = fit_prefix_width(font, line, avail);
            EllipsisLayout {
                prefix: &line[..end],
                ellipsis,
                suffix: "",
                width: pw + ell_w,
                truncated: true,
            }
        }
        EllipsisMode::Start => {
            let (start, sw) = fit_suffix_width(font, line, avail);
            EllipsisLayout {
                prefix: "",
                ellipsis,
                suffix: &line[start..],
                width: ell_w + sw,
                truncated: true,
            }
        }
        EllipsisMode::Middle => {
            let half = avail / 2;
            let (mut end, mut pw) = fit_prefix_width(font, line, half);
            let (mut start, mut sw) = fit_suffix_width(font, line, avail - pw);

            // Prevent overlap if prefix and suffix meet.
            if end > start {
                start = end;
                sw = font.measure_line(&line[start..]).0;
            }

            // If suffix left room unused, try extending prefix into the remaining budget.
            let rem = avail - pw - sw;
            if rem > 0 && end < start {
                let (ext_end, ext_pw) = fit_prefix_width(font, &line[..start], pw + rem);
                if ext_end > end {
                    end = ext_end;
                    pw = ext_pw;
                }
            }

            EllipsisLayout {
                prefix: &line[..end],
                ellipsis,
                suffix: &line[start..],
                width: pw + ell_w + sw,
                truncated: true,
            }
        }
    }
}

/// Returns `(byte_end, width)` of the longest prefix of `s` (avoiding dangling combining marks)
/// whose measured width is `<= max_width`.
fn fit_prefix_width(font: &dyn TextFont, s: &str, max_width: i32) -> (usize, i32) {
    if max_width <= 0 || s.is_empty() {
        return (0, 0);
    }
    let mut best_end = 0usize;
    let mut best_w = 0i32;
    let mut cur_w = 0i32;
    let mut iter = s.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        let adv = font.char_advance(ch);
        if cur_w + adv > max_width {
            break;
        }
        cur_w += adv;
        let next_idx = idx + ch.len_utf8();
        let next_is_combining = iter.peek().is_some_and(|&(_, next_ch)| is_combining_mark(next_ch));
        if !next_is_combining {
            best_end = next_idx;
            best_w = cur_w;
        }
    }
    (best_end, best_w)
}

/// Returns `(byte_start, width)` of the longest suffix of `s` (avoiding leading combining marks)
/// whose measured width is `<= max_width`.
fn fit_suffix_width(font: &dyn TextFont, s: &str, max_width: i32) -> (usize, i32) {
    if max_width <= 0 || s.is_empty() {
        return (s.len(), 0);
    }
    let mut best_start = s.len();
    let mut best_w = 0i32;
    let mut cur_w = 0i32;
    for (idx, ch) in s.char_indices().rev() {
        let adv = font.char_advance(ch);
        if cur_w + adv > max_width {
            break;
        }
        cur_w += adv;
        if !is_combining_mark(ch) {
            best_start = idx;
            best_w = cur_w;
        }
    }
    (best_start, best_w)
}

/// Draws a single line of text truncated with [`layout_text_ellipsis`] within `max_width` pixels.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_ellipsis<C: Canvas + ?Sized>(
    font: &dyn TextFont,
    canvas: &mut C,
    x: i32,
    y: i32,
    max_width: i32,
    text: &str,
    mode: EllipsisMode,
    fg: Color,
    bg: Option<Color>,
) -> IRect {
    let layout = layout_text_ellipsis(font, text, max_width, mode);
    layout.draw(font, canvas, x, y, fg, bg)
}


#[cfg(test)]
mod ellipsis_tests {
    use super::*;
    use crate::FONT_CJK_15_4BPP;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    #[test]
    fn ellipsis_fits_and_truncates_modes() {
        // 1. Full text fits without truncation.
        let full = "Hello";
        let (full_w, _) = FONT_5X7.measure_line(full);
        for mode in [EllipsisMode::End, EllipsisMode::Start, EllipsisMode::Middle] {
            let layout = layout_text_ellipsis(&FONT_5X7, full, full_w, mode);
            assert_eq!(layout.prefix, full);
            assert_eq!(layout.ellipsis, "");
            assert_eq!(layout.suffix, "");
            assert_eq!(layout.width, full_w);
            assert!(!layout.truncated);
        }

        // 2. Truncation with Font5x7 falls back to ASCII "...".
        let text = "ABCDEFGHIJ";
        let max_w = 6 * 6; // 36 px -> 6 ASCII chars
        let end = layout_text_ellipsis(&FONT_5X7, text, max_w, EllipsisMode::End);
        assert!(end.truncated);
        assert_eq!(end.ellipsis, "...");
        assert_eq!(end.prefix, "ABC");
        assert_eq!(end.suffix, "");
        assert!(end.width <= max_w);

        let start = layout_text_ellipsis(&FONT_5X7, text, max_w, EllipsisMode::Start);
        assert!(start.truncated);
        assert_eq!(start.ellipsis, "...");
        assert_eq!(start.prefix, "");
        assert_eq!(start.suffix, "HIJ");
        assert!(start.width <= max_w);

        let mid = layout_text_ellipsis(&FONT_5X7, text, max_w, EllipsisMode::Middle);
        assert!(mid.truncated);
        assert_eq!(mid.ellipsis, "...");
        assert_eq!(mid.prefix, "A");
        assert_eq!(mid.suffix, "IJ");
        assert!(mid.width <= max_w);
    }

    #[test]
    fn ellipsis_cjk_mixed_path_and_narrow_widths() {
        let mixed = "设置 Wi-Fi 网络连接";
        let max_w = 96;
        for mode in [EllipsisMode::End, EllipsisMode::Start, EllipsisMode::Middle] {
            let layout = layout_text_ellipsis(&FONT_CJK_15_4BPP, mixed, max_w, mode);
            assert!(layout.truncated);
            assert!(layout.width <= max_w, "mode={mode:?} width={} > {max_w}", layout.width);
            assert!(mixed.starts_with(layout.prefix));
            assert!(mixed.ends_with(layout.suffix));
        }

        // Path tail preserved in Start and Middle modes.
        let path = "/home/user/projects/mio/main.rs";
        let path_w = 18 * 6;
        let start = layout_text_ellipsis(&FONT_5X7, path, path_w, EllipsisMode::Start);
        assert!(start.truncated);
        assert!(start.suffix.ends_with("main.rs"));
        assert!(start.width <= path_w);

        let mid = layout_text_ellipsis(&FONT_5X7, path, path_w, EllipsisMode::Middle);
        assert!(mid.truncated);
        assert!(mid.prefix.starts_with("/home"));
        assert!(mid.suffix.ends_with("main.rs"));
        assert!(mid.width <= path_w);

        // Extreme narrow widths never panic or exceed max_width.
        for narrow in [-5, 0, 1, 5, 12, 17] {
            let l = layout_text_ellipsis(&FONT_5X7, "Hello", narrow, EllipsisMode::End);
            assert!(l.width <= narrow.max(0));
            assert!(l.truncated);
        }

        // Empty text.
        let empty = layout_text_ellipsis(&FONT_5X7, "", 0, EllipsisMode::End);
        assert_eq!(empty.width, 0);
        assert!(!empty.truncated);
    }

    #[test]
    fn ellipsis_combining_marks_and_draw_bounds() {
        let combined = "e\u{0301}x\u{0301}yz";
        let (char_w, _) = FONT_5X7.measure_line("a");
        // Allow enough room for "..." + 2 advances: must not leave a dangling combining mark.
        let end = layout_text_ellipsis(&FONT_5X7, combined, char_w * 5, EllipsisMode::End);
        assert!(end.width <= char_w * 5);
        assert!(!end.prefix.ends_with('\u{0301}') || end.prefix.is_empty());

        let start = layout_text_ellipsis(&FONT_5X7, combined, char_w * 5, EllipsisMode::Start);
        assert!(start.width <= char_w * 5);
        if let Some(first) = start.suffix.chars().next() {
            assert!(!is_combining_mark(first));
        }

        // Verify draw_text_ellipsis never reports width > max_width.
        let mut buf = [Rgb565(0); 80 * 24];
        let mut strip = StripBuffer::new(IRect::new(0, 0, 80, 24), &mut buf).unwrap();
        let rect = draw_text_ellipsis(
            &FONT_CJK_15_4BPP,
            &mut strip,
            0,
            0,
            60,
            "设置 Wi-Fi 网络连接",
            EllipsisMode::Middle,
            Color::rgb(255, 255, 255),
            None,
        );
        assert!(rect.width() <= 60, "drawn width {} > 60", rect.width());
    }

    #[test]
    fn zero_width_break_hints_keep_wide_line_width_and_wrap_cleanly() {
        let hinted = "ab\u{00AD}cd\u{200B}ef";
        let plain = "abcdef";

        // Wide line matches text with hints stripped on both Font5x7 and PackedFont.
        assert_eq!(
            FONT_5X7.measure_line(hinted),
            FONT_5X7.measure_line(plain)
        );
        assert_eq!(
            FONT_CJK_15_4BPP.measure_line(hinted),
            FONT_CJK_15_4BPP.measure_line(plain)
        );
        assert_eq!(
            measure_text_wrapped(&FONT_5X7, hinted, 200),
            measure_text_wrapped(&FONT_5X7, plain, 200)
        );

        // Narrow line breaks at soft hyphen with trailing_hyphen = true.
        let mut it = WrappedLineIter::new(&FONT_5X7, "foo\u{00AD}bar", 24);
        assert_eq!(
            it.next_line(),
            Some(WrappedLine {
                text: "foo",
                trailing_hyphen: true
            })
        );
        assert_eq!(
            it.next_line(),
            Some(WrappedLine {
                text: "bar",
                trailing_hyphen: false
            })
        );
        assert_eq!(it.next_line(), None);

        // Measure includes hyphen width only when soft hyphen break is selected.
        let (w_wrapped, h_wrapped) = measure_text_wrapped(&FONT_5X7, "foo\u{00AD}bar", 24);
        assert_eq!(h_wrapped, 2 * TextFont::line_height(&FONT_5X7));
        let (foo_w, _) = FONT_5X7.measure_line("foo");
        assert_eq!(w_wrapped, foo_w + FONT_5X7.char_advance('-'));

        // Zero-width space breaks without trailing hyphen.
        let mut it_zwsp = WrappedLineIter::new(&FONT_5X7, "foo\u{200B}bar", 24);
        assert_eq!(
            it_zwsp.next_line(),
            Some(WrappedLine {
                text: "foo",
                trailing_hyphen: false
            })
        );
        assert_eq!(
            it_zwsp.next_line(),
            Some(WrappedLine {
                text: "bar",
                trailing_hyphen: false
            })
        );
        assert_eq!(it_zwsp.next_line(), None);

        // Consecutive hints, leading/trailing hints still make forward progress.
        let edge = "\u{200B}\u{00AD}ab\u{200B}\u{00AD}cd\u{00AD}\u{200B}";
        let mut edge_it = WrappedLineIter::new(&FONT_5X7, edge, 18);
        let first = edge_it.next_line().unwrap();
        assert_eq!(first.text, "\u{200B}\u{00AD}ab\u{200B}");
        assert!(first.trailing_hyphen);
        let second = edge_it.next_line().unwrap();
        assert_eq!(second.text, "cd\u{00AD}\u{200B}");
        assert!(!second.trailing_hyphen);
        assert_eq!(edge_it.next_line(), None);
        assert_eq!(
            FONT_5X7.measure_line(first.text),
            FONT_5X7.measure_line("ab")
        );
        assert_eq!(
            FONT_5X7.measure_line(second.text),
            FONT_5X7.measure_line("cd")
        );

        // Font without a hyphen glyph (advance 0) still wraps and terminates.
        struct NoHyphenFont;
        impl TextFont for NoHyphenFont {
            fn line_height(&self) -> i32 {
                8
            }
            fn ascent(&self) -> i32 {
                7
            }
            fn char_advance(&self, ch: char) -> i32 {
                if ch == '-' || is_zero_width_break_hint(ch) {
                    0
                } else {
                    6
                }
            }
            fn draw_line_dyn(
                &self,
                _canvas: &mut dyn Canvas,
                x: i32,
                y: i32,
                text: &str,
                _fg: Color,
                _bg: Option<Color>,
            ) -> IRect {
                let (w, h) = self.measure_line(text);
                IRect::new(x, y, w, h)
            }
        }
        let mut nh_it = WrappedLineIter::new(&NoHyphenFont, "ab\u{00AD}cd", 18);
        assert_eq!(
            nh_it.next_line(),
            Some(WrappedLine {
                text: "ab",
                trailing_hyphen: true
            })
        );
        assert_eq!(
            nh_it.next_line(),
            Some(WrappedLine {
                text: "cd",
                trailing_hyphen: false
            })
        );
        assert_eq!(nh_it.next_line(), None);
        assert_eq!(measure_text_wrapped(&NoHyphenFont, "ab\u{00AD}cd", 18), (12, 16));
    }
}
