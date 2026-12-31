//! Separated measure, place, and paint phase invalidation.
//!
//! Moving an element without changing its width or font size only invalidates
//! the `PLACE` and `PAINT` phases, avoiding redundant re-measurement (such as
//! paragraph line-wrapping) while keeping hit-test bounds, clip rectangles, and
//! previous-position erase damage in sync.

use crate::IRect;

const PHASE_MEASURE: u8 = 1 << 0;
const PHASE_PLACE: u8 = 1 << 1;
const PHASE_PAINT: u8 = 1 << 2;

/// Dirty phase flags for a layout node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PhaseFlags(u8);

impl PhaseFlags {
    /// No phases are dirty.
    pub const NONE: Self = Self(0);
    /// All phases (`MEASURE`, `PLACE`, `PAINT`) are dirty.
    pub const ALL: Self = Self(PHASE_MEASURE | PHASE_PLACE | PHASE_PAINT);

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn needs_measure(self) -> bool {
        (self.0 & PHASE_MEASURE) != 0
    }

    #[inline]
    pub const fn needs_place(self) -> bool {
        (self.0 & PHASE_PLACE) != 0
    }

    #[inline]
    pub const fn needs_paint(self) -> bool {
        (self.0 & PHASE_PAINT) != 0
    }

    /// Invalidates measurement, which cascades to placement and painting.
    #[inline]
    pub fn mark_measure(&mut self) {
        self.0 |= PHASE_MEASURE | PHASE_PLACE | PHASE_PAINT;
    }

    /// Invalidates placement and painting without triggering re-measurement.
    #[inline]
    pub fn mark_place(&mut self) {
        self.0 |= PHASE_PLACE | PHASE_PAINT;
    }

    /// Invalidates painting only.
    #[inline]
    pub fn mark_paint(&mut self) {
        self.0 |= PHASE_PAINT;
    }

    /// Clears all dirty phase flags.
    #[inline]
    pub fn clear(&mut self) {
        self.0 = 0;
    }
}

/// Cached input constraints that affect a node's measured size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MeasureConstraints {
    pub max_width: i32,
    pub font_size: u16,
}

/// Output dimensions produced by the measure phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MeasuredSize {
    pub width: i32,
    pub height: i32,
    pub line_count: usize,
}

/// Cumulative counters for measure, place, and paint passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PhaseStats {
    pub measure_count: usize,
    pub place_count: usize,
    pub paint_count: usize,
}

/// Damage produced when flushing a frame for a [`PhaseNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PhaseDamage {
    /// Previous bounds to erase when the node moved or resized.
    pub erase: Option<IRect>,
    /// Current bounds to paint when `PAINT` ran.
    pub paint: Option<IRect>,
}

/// Layout node with independent measure, place, and paint invalidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseNode {
    constraints: MeasureConstraints,
    cached_constraints: Option<MeasureConstraints>,
    measured: MeasuredSize,
    origin_x: i32,
    origin_y: i32,
    hit_rect: IRect,
    clip_rect: IRect,
    prev_rect: Option<IRect>,
    dirty: PhaseFlags,
}

impl PhaseNode {
    /// Creates a new node at `(x, y)` with initial measurement constraints.
    /// All phases start dirty so the first frame measures, places, and paints.
    pub const fn new(x: i32, y: i32, max_width: i32, font_size: u16) -> Self {
        Self {
            constraints: MeasureConstraints {
                max_width,
                font_size,
            },
            cached_constraints: None,
            measured: MeasuredSize {
                width: 0,
                height: 0,
                line_count: 0,
            },
            origin_x: x,
            origin_y: y,
            hit_rect: IRect::EMPTY,
            clip_rect: IRect::EMPTY,
            prev_rect: None,
            dirty: PhaseFlags::ALL,
        }
    }

    /// Moves the node to `(x, y)`.
    ///
    /// Only invalidates `PLACE` and `PAINT`; cached measurement is preserved.
    pub fn set_position(&mut self, x: i32, y: i32) {
        if self.origin_x == x && self.origin_y == y {
            return;
        }
        if self.prev_rect.is_none() && !self.hit_rect.is_empty() {
            self.prev_rect = Some(self.hit_rect);
        }
        self.origin_x = x;
        self.origin_y = y;
        self.dirty.mark_place();
    }

    /// Updates the available parent width. Invalidates `MEASURE` when changed.
    pub fn set_max_width(&mut self, max_width: i32) {
        if self.constraints.max_width == max_width {
            return;
        }
        if self.prev_rect.is_none() && !self.hit_rect.is_empty() {
            self.prev_rect = Some(self.hit_rect);
        }
        self.constraints.max_width = max_width;
        self.dirty.mark_measure();
    }

    /// Updates the font size. Invalidates `MEASURE` when changed.
    pub fn set_font_size(&mut self, font_size: u16) {
        if self.constraints.font_size == font_size {
            return;
        }
        if self.prev_rect.is_none() && !self.hit_rect.is_empty() {
            self.prev_rect = Some(self.hit_rect);
        }
        self.constraints.font_size = font_size;
        self.dirty.mark_measure();
    }

    /// Invalidates painting without re-measuring or re-placing.
    pub fn mark_paint(&mut self) {
        self.dirty.mark_paint();
    }

    /// Current dirty flags.
    #[inline]
    pub const fn dirty(&self) -> PhaseFlags {
        self.dirty
    }

    /// Current top-left origin.
    #[inline]
    pub const fn origin(&self) -> (i32, i32) {
        (self.origin_x, self.origin_y)
    }

    /// Last measured size.
    #[inline]
    pub const fn measured(&self) -> MeasuredSize {
        self.measured
    }

    /// Current hit-test rectangle, updated by the place phase.
    #[inline]
    pub const fn hit_rect(&self) -> IRect {
        self.hit_rect
    }

    /// Current clip rectangle (`hit_rect` intersected with `parent_clip`).
    #[inline]
    pub const fn clip_rect(&self) -> IRect {
        self.clip_rect
    }

    /// Returns whether `(px, py)` hits this node's current placed bounds.
    #[inline]
    pub const fn hit_test(&self, px: i32, py: i32) -> bool {
        self.hit_rect.contains(px, py)
    }

    /// Executes any dirty phases in order (`MEASURE` -> `PLACE` -> `PAINT`).
    ///
    /// `measure_fn` is only called when `MEASURE` is dirty or cached
    /// constraints differ from the current constraints.
    pub fn run_frame<F>(
        &mut self,
        parent_clip: IRect,
        mut measure_fn: F,
        stats: &mut PhaseStats,
    ) -> PhaseDamage
    where
        F: FnMut(MeasureConstraints) -> MeasuredSize,
    {
        if self.dirty.needs_measure() || self.cached_constraints != Some(self.constraints) {
            self.measured = measure_fn(self.constraints);
            self.cached_constraints = Some(self.constraints);
            stats.measure_count += 1;
            self.dirty.mark_place();
        }

        if self.dirty.needs_place() {
            let new_rect = IRect::new(
                self.origin_x,
                self.origin_y,
                self.measured.width,
                self.measured.height,
            );
            self.hit_rect = new_rect;
            self.clip_rect = new_rect.intersect(parent_clip);
            stats.place_count += 1;
            self.dirty.mark_paint();
        }

        let paint = if self.dirty.needs_paint() {
            stats.paint_count += 1;
            Some(self.hit_rect)
        } else {
            None
        };

        let erase = self.prev_rect.take().filter(|old| *old != self.hit_rect);
        self.dirty.clear();
        PhaseDamage { erase, paint }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::{FONT_5X7, TextFont, WrappedLineIter};

    const PARAGRAPH: &str = "Mio separates measure, place, and paint phases so moving a panel with a long paragraph does not re-wrap text on every frame.";

    fn measure_paragraph(c: MeasureConstraints) -> MeasuredSize {
        let font = &FONT_5X7;
        let max_w = c.max_width.max(1);
        let scale = (c.font_size / 8).max(1) as i32;
        let effective_w = (max_w / scale).max(1);
        let mut line_count = 0usize;
        let mut widest = 0i32;
        for line in WrappedLineIter::new(font, PARAGRAPH, effective_w) {
            line_count += 1;
            let w = font.measure_line(line).0.saturating_mul(scale);
            if w > widest {
                widest = w;
            }
        }
        let line_h = font.line_height().saturating_mul(scale).max(1);
        MeasuredSize {
            width: widest.min(c.max_width.max(0)),
            height: line_h * line_count as i32,
            line_count,
        }
    }

    #[test]
    fn move_100_times_skips_measure_and_updates_hit_clip_damage() {
        let viewport = IRect::new(0, 0, 320, 240);
        let mut node = PhaseNode::new(10, 20, 120, 8);
        let mut stats = PhaseStats::default();

        // Initial frame measures, places, and paints.
        let initial = node.run_frame(viewport, measure_paragraph, &mut stats);
        assert_eq!(stats.measure_count, 1);
        assert_eq!(stats.place_count, 1);
        assert_eq!(stats.paint_count, 1);
        assert_eq!(initial.erase, None);
        assert!(initial.paint.is_some());
        assert!(node.measured().line_count > 1);

        // Move 100 times: only place and paint should run; old rect is erased and hit/clip move.
        for i in 1..=100 {
            let old_rect = node.hit_rect();
            let new_x = 10 + i * 2;
            let new_y = 20 + i;
            node.set_position(new_x, new_y);
            assert!(!node.dirty().needs_measure());
            assert!(node.dirty().needs_place());

            let dmg = node.run_frame(viewport, measure_paragraph, &mut stats);
            assert_eq!(dmg.erase, Some(old_rect));
            assert_eq!(dmg.paint, Some(node.hit_rect()));
            assert_eq!(node.clip_rect(), node.hit_rect().intersect(viewport));

            // New origin is hittable; old origin is no longer inside if shifted past it.
            assert!(node.hit_test(new_x, new_y));
            if old_rect.x0 < node.hit_rect().x0 {
                assert!(!node.hit_test(old_rect.x0, old_rect.y0));
            }
        }

        assert_eq!(stats.measure_count, 1);
        assert_eq!(stats.place_count, 101);
        assert_eq!(stats.paint_count, 101);
    }

    #[test]
    fn width_and_font_size_changes_trigger_remeasure() {
        let viewport = IRect::new(0, 0, 320, 240);
        let mut node = PhaseNode::new(0, 0, 120, 8);
        let mut stats = PhaseStats::default();

        node.run_frame(viewport, measure_paragraph, &mut stats);
        let lines_wide = node.measured().line_count;
        assert_eq!(stats.measure_count, 1);

        // Narrower width must trigger re-measure and produce more lines.
        node.set_max_width(60);
        assert!(node.dirty().needs_measure());
        node.run_frame(viewport, measure_paragraph, &mut stats);
        assert_eq!(stats.measure_count, 2);
        assert!(node.measured().line_count > lines_wide);

        // Font size change must trigger re-measure.
        node.set_font_size(16);
        assert!(node.dirty().needs_measure());
        node.run_frame(viewport, measure_paragraph, &mut stats);
        assert_eq!(stats.measure_count, 3);
    }
}
