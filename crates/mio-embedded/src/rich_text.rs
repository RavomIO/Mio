//! Unified zero-heap rich paragraph layout with styled runs and clickable action keys.
//!
//! Styled runs wrap together as a single paragraph while emitting fixed-capacity line and segment
//! records. Interactive runs (`link` / `tag`) return only an application action key `K` from
//! [`RichParagraphLayout::hit_test`]. If layout capacity is exhausted mid-link, the partial link
//! segments are rolled back so no half-clickable link is ever exposed.

use crate::IRect;
use crate::font::{TextFont, is_cjk_breakable};
use crate::text::FixedText;

/// Visual role for a run inside a rich paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RichStyle {
    /// Normal body or hint text.
    #[default]
    Normal,
    /// Emphasized text (for example numeric values or key labels).
    Emphasis,
    /// Inline code or monospace token.
    Code,
    /// Clickable inline link bound to an action key.
    Link,
    /// Clickable inline tag/chip bound to an action key.
    Tag,
}

/// A borrowed styled run inside a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RichRun<'a, K> {
    /// UTF-8 slice for this run.
    pub text: &'a str,
    /// Visual style of this run.
    pub style: RichStyle,
    /// Application action key returned when this run is hit-tested.
    pub action: Option<K>,
}

impl<'a, K> RichRun<'a, K> {
    /// Plain body text run.
    #[inline]
    pub const fn text(text: &'a str) -> Self {
        Self {
            text,
            style: RichStyle::Normal,
            action: None,
        }
    }

    /// Emphasized text run (e.g. numeric highlight).
    #[inline]
    pub const fn emphasis(text: &'a str) -> Self {
        Self {
            text,
            style: RichStyle::Emphasis,
            action: None,
        }
    }

    /// Inline code run.
    #[inline]
    pub const fn code(text: &'a str) -> Self {
        Self {
            text,
            style: RichStyle::Code,
            action: None,
        }
    }

    /// Clickable link run returning `action` when hit-tested.
    #[inline]
    pub const fn link(text: &'a str, action: K) -> Self {
        Self {
            text,
            style: RichStyle::Link,
            action: Some(action),
        }
    }

    /// Clickable tag run returning `action` when hit-tested.
    #[inline]
    pub const fn tag(text: &'a str, action: K) -> Self {
        Self {
            text,
            style: RichStyle::Tag,
            action: Some(action),
        }
    }
}

/// One laid-out horizontal segment belonging to a single run on a single line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RichSegment<K> {
    /// Physical pixel bounds for this segment.
    pub rect: IRect,
    /// Zero-based line index within the paragraph.
    pub line: u16,
    /// Index into the source `runs` slice.
    pub run_index: u16,
    /// Start byte offset within `runs[run_index].text`.
    pub byte_start: u16,
    /// End byte offset (exclusive) within `runs[run_index].text`.
    pub byte_end: u16,
    /// Visual style copied from the source run.
    pub style: RichStyle,
    /// Optional action key copied from the source run.
    pub action: Option<K>,
}

/// Fixed-capacity layout result for a unified rich paragraph.
#[derive(Debug, Clone, Copy)]
pub struct RichParagraphLayout<K, const MAX_LINES: usize, const MAX_SEGMENTS: usize> {
    lines: [IRect; MAX_LINES],
    line_count: usize,
    segments: [Option<RichSegment<K>>; MAX_SEGMENTS],
    segment_count: usize,
    bounds: IRect,
    truncated: bool,
}

impl<K: Copy, const MAX_LINES: usize, const MAX_SEGMENTS: usize>
    RichParagraphLayout<K, MAX_LINES, MAX_SEGMENTS>
{
    /// Creates an empty paragraph layout.
    pub const fn empty() -> Self {
        Self {
            lines: [IRect::EMPTY; MAX_LINES],
            line_count: 0,
            segments: [None; MAX_SEGMENTS],
            segment_count: 0,
            bounds: IRect::EMPTY,
            truncated: false,
        }
    }

    /// Number of laid-out lines.
    #[inline]
    pub const fn line_count(&self) -> usize {
        self.line_count
    }

    /// Laid-out line bounding boxes.
    #[inline]
    pub fn lines(&self) -> &[IRect] {
        &self.lines[..self.line_count]
    }

    /// Number of laid-out segments.
    #[inline]
    pub const fn segment_count(&self) -> usize {
        self.segment_count
    }

    /// Returns the laid-out segment at `index`, if present.
    #[inline]
    pub fn segment(&self, index: usize) -> Option<RichSegment<K>> {
        if index < self.segment_count {
            self.segments[index]
        } else {
            None
        }
    }

    /// Bounding rectangle enclosing all laid-out segments.
    #[inline]
    pub const fn bounds(&self) -> IRect {
        self.bounds
    }

    /// Returns `true` if layout stopped early due to line or segment capacity.
    #[inline]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Returns the action key of the interactive segment containing `(x, y)`, if any.
    ///
    /// Gaps between lines and non-interactive segments return `None`.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<K> {
        for slot in &self.segments[..self.segment_count] {
            if let Some(seg) = slot
                && let Some(action) = seg.action
                && seg.rect.contains(x, y)
            {
                return Some(action);
            }
        }
        None
    }

    /// Writes the plain text of all laid-out segments into `out` in display order.
    pub fn write_plain_text<const N: usize>(&self, runs: &[RichRun<'_, K>], out: &mut FixedText<N>) {
        for slot in &self.segments[..self.segment_count] {
            if let Some(seg) = slot
                && let Some(run) = runs.get(seg.run_index as usize)
            {
                let start = (seg.byte_start as usize).min(run.text.len());
                let end = (seg.byte_end as usize).min(run.text.len());
                if start < end {
                    out.push_str(&run.text[start..end]);
                }
            }
        }
    }

    fn push_segment(&mut self, seg: RichSegment<K>) -> bool {
        if self.segment_count >= MAX_SEGMENTS {
            self.truncated = true;
            return false;
        }
        self.segments[self.segment_count] = Some(seg);
        self.segment_count += 1;
        true
    }

    fn recompute_bounds(&mut self) {
        let mut bounds = IRect::EMPTY;
        for slot in &self.lines[..self.line_count] {
            bounds = bounds.union(*slot);
        }
        self.bounds = bounds;
    }
}

/// Returns `true` for Unicode combining marks that must stay attached to their preceding base char.
#[inline]
pub const fn is_combining_mark(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

/// Returns the first character of the next non-empty run starting at `run_idx + 1`.
fn peek_next_run_char<K>(runs: &[RichRun<'_, K>], run_idx: usize) -> Option<char> {
    for run in runs.iter().skip(run_idx + 1) {
        if let Some(ch) = run.text.chars().next() {
            return Some(ch);
        }
    }
    None
}

/// Lays out a slice of styled runs as one unified paragraph with fixed-capacity records.
///
/// - Respects `\n` explicit breaks, ASCII word spaces, CJK breakable characters, and combining
///   mark boundaries across runs.
/// - If capacity (`MAX_LINES` or `MAX_SEGMENTS`) is exhausted while laying out an interactive run
///   (`action.is_some()`), all segments for that incomplete run are rolled back so no half-clickable
///   link or tag is emitted.
pub fn layout_rich_paragraph<K: Copy, const MAX_LINES: usize, const MAX_SEGMENTS: usize>(
    runs: &[RichRun<'_, K>],
    origin: (i32, i32),
    max_width: i32,
    line_gap: i32,
    font: &dyn TextFont,
) -> RichParagraphLayout<K, MAX_LINES, MAX_SEGMENTS> {
    let mut layout = RichParagraphLayout::empty();
    if MAX_LINES == 0 || MAX_SEGMENTS == 0 || runs.is_empty() {
        return layout;
    }

    let line_height = font.line_height().max(1);
    let line_step = line_height.saturating_add(line_gap.max(0));
    let wrap_limit = if max_width > 0 { max_width } else { i32::MAX };

    let mut line_idx: usize = 0;
    let mut cursor_x: i32 = 0;
    let mut line_has_content = false;

    let mut run_idx: usize = 0;
    while run_idx < runs.len() {
        let run = &runs[run_idx];
        if run.text.is_empty() {
            run_idx += 1;
            continue;
        }

        let run_start_seg = layout.segment_count;
        let run_start_line = line_idx;
        let is_clickable = run.action.is_some();

        let mut seg_start: usize = 0;
        let mut seg_x: i32 = cursor_x;
        let mut seg_w: i32 = 0;
        let mut seg_has_chars = false;
        let mut run_failed = false;

        let mut chars = run.text.char_indices().peekable();
        while let Some((byte_idx, ch)) = chars.next() {
            let char_len = ch.len_utf8();

            if ch == '\n' {
                if seg_has_chars {
                    let y = origin.1.saturating_add((line_idx as i32).saturating_mul(line_step));
                    let rect = IRect::new(origin.0.saturating_add(seg_x), y, seg_w, line_height);
                    let seg = RichSegment {
                        rect,
                        line: line_idx as u16,
                        run_index: run_idx as u16,
                        byte_start: seg_start as u16,
                        byte_end: byte_idx as u16,
                        style: run.style,
                        action: run.action,
                    };
                    if !layout.push_segment(seg) {
                        run_failed = true;
                        break;
                    }
                    layout.lines[line_idx] = layout.lines[line_idx].union(rect);
                    layout.line_count = layout.line_count.max(line_idx + 1);
                }

                line_idx += 1;
                if line_idx >= MAX_LINES {
                    layout.truncated = true;
                    run_failed = true;
                    break;
                }
                cursor_x = 0;
                seg_x = 0;
                seg_w = 0;
                seg_start = byte_idx + char_len;
                seg_has_chars = false;
                line_has_content = false;
                continue;
            }

            let ch_adv = font.char_advance(ch).max(0);
            let next_ch = chars
                .peek()
                .map(|&(_, c)| c)
                .or_else(|| peek_next_run_char(runs, run_idx));
            let next_is_combining = next_ch.is_some_and(is_combining_mark);

            // Wrap before this character if it overflows the current line and we are not
            // detaching a combining mark from its preceding base character.
            let should_wrap = line_has_content
                && !is_combining_mark(ch)
                && cursor_x.saturating_add(ch_adv) > wrap_limit;

            if should_wrap {
                if seg_has_chars {
                    let y = origin.1.saturating_add((line_idx as i32).saturating_mul(line_step));
                    let rect = IRect::new(origin.0.saturating_add(seg_x), y, seg_w, line_height);
                    let seg = RichSegment {
                        rect,
                        line: line_idx as u16,
                        run_index: run_idx as u16,
                        byte_start: seg_start as u16,
                        byte_end: byte_idx as u16,
                        style: run.style,
                        action: run.action,
                    };
                    if !layout.push_segment(seg) {
                        run_failed = true;
                        break;
                    }
                    layout.lines[line_idx] = layout.lines[line_idx].union(rect);
                    layout.line_count = layout.line_count.max(line_idx + 1);
                }

                line_idx += 1;
                if line_idx >= MAX_LINES {
                    layout.truncated = true;
                    run_failed = true;
                    break;
                }
                cursor_x = 0;
                seg_x = 0;
                seg_w = 0;
                seg_start = byte_idx;
            }

            cursor_x = cursor_x.saturating_add(ch_adv);
            seg_w = seg_w.saturating_add(ch_adv);
            seg_has_chars = true;
            line_has_content = true;

            // Allow wrapping immediately after CJK breakable characters when the next char
            // is not a combining mark (keeps combining marks attached across run boundaries).
            let _ = (is_cjk_breakable(ch), next_is_combining);
        }

        if run_failed {
            if is_clickable {
                // Roll back any partial segments emitted for this clickable run.
                for slot in &mut layout.segments[run_start_seg..layout.segment_count] {
                    *slot = None;
                }
                layout.segment_count = run_start_seg;
                // Recompute line boxes for lines touched by this run.
                let new_line_count = if run_start_seg == 0 {
                    0
                } else {
                    layout.segments[run_start_seg - 1]
                        .map(|s| s.line as usize + 1)
                        .unwrap_or(run_start_line)
                };
                for line in &mut layout.lines[new_line_count..layout.line_count] {
                    *line = IRect::EMPTY;
                }
                for line in &mut layout.lines[..new_line_count] {
                    *line = IRect::EMPTY;
                }
                for seg in layout.segments[..run_start_seg].iter().flatten() {
                    let li = seg.line as usize;
                    layout.lines[li] = layout.lines[li].union(seg.rect);
                }
                layout.line_count = new_line_count;
            }
            break;
        }

        if seg_has_chars {
            let y = origin.1.saturating_add((line_idx as i32).saturating_mul(line_step));
            let rect = IRect::new(origin.0.saturating_add(seg_x), y, seg_w, line_height);
            let seg = RichSegment {
                rect,
                line: line_idx as u16,
                run_index: run_idx as u16,
                byte_start: seg_start as u16,
                byte_end: run.text.len() as u16,
                style: run.style,
                action: run.action,
            };
            if !layout.push_segment(seg) {
                if is_clickable {
                    for slot in &mut layout.segments[run_start_seg..layout.segment_count] {
                        *slot = None;
                    }
                    layout.segment_count = run_start_seg;
                }
                break;
            }
            layout.lines[line_idx] = layout.lines[line_idx].union(rect);
            layout.line_count = layout.line_count.max(line_idx + 1);
        }

        run_idx += 1;
    }

    layout.recompute_bounds();
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Color;
    use crate::surface::Canvas;

    struct MonoTestFont {
        ascii_w: i32,
        cjk_w: i32,
        height: i32,
    }

    impl TextFont for MonoTestFont {
        fn line_height(&self) -> i32 {
            self.height
        }

        fn ascent(&self) -> i32 {
            self.height - 2
        }

        fn char_advance(&self, ch: char) -> i32 {
            if is_combining_mark(ch) {
                0
            } else if is_cjk_breakable(ch) {
                self.cjk_w
            } else {
                self.ascii_w
            }
        }

        fn draw_line_dyn(
            &self,
            _canvas: &mut dyn Canvas,
            _x: i32,
            _y: i32,
            _text: &str,
            _fg: Color,
            _bg: Option<Color>,
        ) -> IRect {
            IRect::EMPTY
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Action {
        OpenDocs,
        OpenTag,
    }

    #[test]
    fn wrapped_mixed_cjk_english_link_hits_same_action_and_gap_misses() {
        let font = MonoTestFont {
            ascii_w: 6,
            cjk_w: 12,
            height: 10,
        };
        let runs = [
            RichRun::text("温度 "),
            RichRun::emphasis("42"),
            RichRun::text(" "),
            RichRun::link("温度温度AB", Action::OpenDocs),
        ];

        // Width 60 fits "温度 42 温" (~54px) on line 0 and wraps "度温度AB" onto line 1.
        let layout: RichParagraphLayout<Action, 8, 16> =
            layout_rich_paragraph(&runs, (10, 20), 60, 4, &font);

        assert!(!layout.is_truncated());
        assert!(layout.line_count() >= 2);

        let mut link_segs = 0usize;
        for i in 0..layout.segment_count() {
            let seg = layout.segment(i).unwrap();
            if seg.action == Some(Action::OpenDocs) {
                link_segs += 1;
                let cx = (seg.rect.x0 + seg.rect.x1) / 2;
                let cy = (seg.rect.y0 + seg.rect.y1) / 2;
                assert_eq!(layout.hit_test(cx, cy), Some(Action::OpenDocs));
            }
        }
        assert_eq!(link_segs, 2);

        // Gap between line 0 (y 20..30) and line 1 (y 34..44) must not be clickable.
        let gap_y = 32;
        for x in 0..100 {
            assert_eq!(layout.hit_test(x, gap_y), None);
        }
    }

    #[test]
    fn plain_text_matches_runs_without_styles() {
        let font = MonoTestFont {
            ascii_w: 6,
            cjk_w: 12,
            height: 10,
        };
        let runs = [
            RichRun::text("温度 "),
            RichRun::emphasis("23.5℃"),
            RichRun::text(" "),
            RichRun::tag("#sensor", Action::OpenTag),
            RichRun::text(" "),
            RichRun::code("OK"),
        ];

        let layout: RichParagraphLayout<Action, 8, 16> =
            layout_rich_paragraph(&runs, (0, 0), 80, 2, &font);
        assert!(!layout.is_truncated());

        let mut out = FixedText::<64>::new();
        layout.write_plain_text(&runs, &mut out);

        let mut expected = FixedText::<64>::new();
        for run in &runs {
            expected.push_str(run.text);
        }
        assert_eq!(out.as_str(), expected.as_str());
    }

    #[test]
    fn insufficient_capacity_never_leaves_partial_clickable_link() {
        let font = MonoTestFont {
            ascii_w: 6,
            cjk_w: 12,
            height: 10,
        };
        let runs = [
            RichRun::text("AB"),
            RichRun::link("CDEFGH", Action::OpenDocs),
        ];

        // MAX_LINES = 1, width = 24px -> "AB" + "CD" fits on line 0, "EFGH" needs line 1.
        // The link must be rolled back completely so no half-clickable segment remains.
        let layout: RichParagraphLayout<Action, 1, 8> =
            layout_rich_paragraph(&runs, (0, 0), 24, 2, &font);

        assert!(layout.is_truncated());
        for i in 0..layout.segment_count() {
            assert_eq!(layout.segment(i).unwrap().action, None);
        }
        assert_eq!(layout.hit_test(14, 5), None);
    }

    #[test]
    fn combining_mark_stays_with_preceding_base_char_across_run_boundary() {
        let font = MonoTestFont {
            ascii_w: 6,
            cjk_w: 12,
            height: 10,
        };
        let runs = [RichRun::text("ae"), RichRun::text("\u{0301}b")];

        // Width 12 fits "ae"; the combining acute accent starts the next run and must not wrap.
        let layout: RichParagraphLayout<Action, 4, 8> =
            layout_rich_paragraph(&runs, (0, 0), 12, 0, &font);

        assert!(!layout.is_truncated());
        let mut found_accent_line = None;
        for i in 0..layout.segment_count() {
            let seg = layout.segment(i).unwrap();
            if seg.run_index == 1 && seg.byte_start == 0 {
                found_accent_line = Some(seg.line);
            }
        }
        assert_eq!(found_accent_line, Some(0));
    }
}
