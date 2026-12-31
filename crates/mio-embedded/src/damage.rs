//! Fixed-capacity `no_std` damage tracking and strip/page slicers.
//!
//! Supports:
//! - u8g2-style 8-pixel vertical pages (`PageIter`) for 1-bit OLEDs (e.g. 128 bytes for 128x64)
//! - horizontal row strips (`StripIter`) for SPI TFTs (e.g. 4 rows = 2272 bytes for 284x240 RGB565)
//! - direct dirty rectangles for Linux `/dev/fb0`, DRM/KMS, and desktop surfaces

use crate::IRect;

/// Fixed-capacity list of physical-pixel dirty rectangles, with zero heap allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageList<const N: usize> {
    rects: [IRect; N],
    len: usize,
    bounds: Option<IRect>,
}

impl<const N: usize> Default for DamageList<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DamageList<N> {
    /// Creates an empty damage list with no clipping bounds.
    pub const fn new() -> Self {
        Self {
            rects: [IRect::EMPTY; N],
            len: 0,
            bounds: None,
        }
    }

    /// Creates an empty damage list clipped to `bounds`.
    pub const fn with_bounds(bounds: IRect) -> Self {
        Self {
            rects: [IRect::EMPTY; N],
            len: 0,
            bounds: Some(bounds),
        }
    }

    /// Removes all recorded damage rectangles.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Returns `true` if no dirty pixels are recorded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of stored dirty rectangles.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Recorded dirty rectangles.
    #[inline]
    pub fn as_slice(&self) -> &[IRect] {
        &self.rects[..self.len]
    }

    /// Bounding box covering all recorded dirty rectangles.
    pub fn union_bounds(&self) -> Option<IRect> {
        let mut iter = self.as_slice().iter().copied();
        let first = iter.next()?;
        Some(iter.fold(first, IRect::union))
    }

    /// Records a dirty rectangle.
    ///
    /// Empty rectangles (and those outside `bounds`) are ignored. If the new rectangle
    /// overlaps or touches an existing one, they are merged. If the list is full, it
    /// collapses into a single bounding rectangle so no damaged pixel is ever lost.
    pub fn push(&mut self, rect: IRect) {
        if N == 0 {
            return;
        }
        let mut r = match self.bounds {
            Some(b) => rect.intersect(b),
            None => rect,
        };
        if r.is_empty() {
            return;
        }

        // Iteratively absorb any existing rectangles that overlap or touch `r`.
        let mut i = 0;
        while i < self.len {
            if self.rects[i].intersects_or_touches(r) {
                r = r.union(self.rects[i]);
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                // Restart scan because the expanded `r` may now touch earlier entries.
                i = 0;
            } else {
                i += 1;
            }
        }

        if self.len < N {
            self.rects[self.len] = r;
            self.len += 1;
        } else {
            // Capacity exhausted: collapse all entries + `r` into one bounding box.
            let mut merged = r;
            for existing in &self.rects[..self.len] {
                merged = merged.union(*existing);
            }
            self.rects[0] = merged;
            self.len = 1;
        }
    }

    /// Records dirty rectangles for an appearing, moving, resizing, or disappearing
    /// hollow marquee stroke.
    ///
    /// Conservatively falls back to invalidating the full `old_outer` and/or `new_outer`
    /// rectangles whenever `fill_changed`, `has_shadow`, or `ambiguous_outset` is set.
    pub fn push_stroke_damage(&mut self, spec: StrokeDamageSpec) {
        let fallback = spec.fill_changed
            || spec.has_shadow
            || spec.ambiguous_outset
            || spec.stroke_px <= 0;
        for outer in [spec.old_outer, spec.new_outer].into_iter().flatten() {
            if fallback {
                self.push(outer);
            } else {
                for edge in hollow_rect_edges(outer, spec.stroke_px) {
                    self.push(edge);
                }
            }
        }
    }
}

/// Parameters describing a hollow marquee stroke transition for damage tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrokeDamageSpec {
    /// Previous outer bounds (`None` when first appearing).
    pub old_outer: Option<IRect>,
    /// New outer bounds (`None` when disappearing).
    pub new_outer: Option<IRect>,
    /// Inward stroke width in physical pixels.
    pub stroke_px: i32,
    /// If `true`, fall back to full rectangle invalidation.
    pub fill_changed: bool,
    /// If `true`, fall back to full rectangle invalidation.
    pub has_shadow: bool,
    /// If `true` (e.g. unknown outset/AA bleed), fall back to full rectangle invalidation.
    pub ambiguous_outset: bool,
}

/// Decomposes a hollow rectangle with an inward stroke of `stroke_px` into up to
/// four non-overlapping edge bands (`[top, bottom, left, right]`).
///
/// - If `outer` is empty or `stroke_px <= 0`, returns four empty rectangles.
/// - If the stroke covers the entire box (`stroke_px * 2 >= min(w, h)`), returns
///   `[outer, EMPTY, EMPTY, EMPTY]`.
pub fn hollow_rect_edges(outer: IRect, stroke_px: i32) -> [IRect; 4] {
    if outer.is_empty() || stroke_px <= 0 {
        return [IRect::EMPTY; 4];
    }
    let s = stroke_px;
    if s.saturating_mul(2) >= outer.width() || s.saturating_mul(2) >= outer.height() {
        return [outer, IRect::EMPTY, IRect::EMPTY, IRect::EMPTY];
    }
    let top = IRect {
        x0: outer.x0,
        y0: outer.y0,
        x1: outer.x1,
        y1: outer.y0 + s,
    };
    let bottom = IRect {
        x0: outer.x0,
        y0: outer.y1 - s,
        x1: outer.x1,
        y1: outer.y1,
    };
    let left = IRect {
        x0: outer.x0,
        y0: outer.y0 + s,
        x1: outer.x0 + s,
        y1: outer.y1 - s,
    };
    let right = IRect {
        x0: outer.x1 - s,
        y0: outer.y0 + s,
        x1: outer.x1,
        y1: outer.y1 - s,
    };
    [top, bottom, left, right]
}

/// Splits an `IRect` into horizontal strips that fit inside a fixed pixel buffer.
#[derive(Debug, Clone, Copy)]
pub struct StripIter {
    x0: i32,
    x1: i32,
    next_y: i32,
    y1: i32,
    max_rows: i32,
}

impl StripIter {
    /// Creates a strip iterator with at most `max_rows` rows per strip.
    pub fn by_rows(rect: IRect, max_rows: u32) -> Self {
        if rect.is_empty() || max_rows == 0 {
            return Self {
                x0: 0,
                x1: 0,
                next_y: 0,
                y1: 0,
                max_rows: 1,
            };
        }
        let max_rows = max_rows.min(i32::MAX as u32) as i32;
        Self {
            x0: rect.x0,
            x1: rect.x1,
            next_y: rect.y0,
            y1: rect.y1,
            max_rows,
        }
    }

    /// Creates a strip iterator sized so each strip has at most `max_pixels` pixels.
    ///
    /// If `rect.width() > max_pixels`, returns an empty iterator (the caller's buffer
    /// cannot hold even a single scanline of `rect`).
    pub fn by_pixel_budget(rect: IRect, max_pixels: usize) -> Self {
        let w = rect.width() as usize;
        if rect.is_empty() || w == 0 || max_pixels < w {
            return Self::by_rows(IRect::EMPTY, 1);
        }
        let rows = (max_pixels / w).min(u32::MAX as usize) as u32;
        Self::by_rows(rect, rows)
    }
}

impl Iterator for StripIter {
    type Item = IRect;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_y >= self.y1 || self.x0 >= self.x1 {
            return None;
        }
        let y0 = self.next_y;
        let y1 = y0.saturating_add(self.max_rows).min(self.y1);
        self.next_y = y1;
        Some(IRect {
            x0: self.x0,
            y0,
            x1: self.x1,
            y1,
        })
    }
}

/// A single u8g2/SSD1306 8-pixel-tall horizontal page slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MonoPage {
    /// Page index (`y0 / 8`).
    pub page: u8,
    /// Physical pixel bounds of this page slice (`y0 = page * 8`, `y1 <= y0 + 8`).
    pub rect: IRect,
}

/// Splits an `IRect` into 8-pixel-aligned vertical-byte pages (u8g2 / SSD1306 format).
///
/// Each yielded page covers `x0..x1` and `(page * 8)..min((page + 1) * 8, screen_height)`.
#[derive(Debug, Clone, Copy)]
pub struct PageIter {
    x0: i32,
    x1: i32,
    next_page: i32,
    end_page: i32,
    screen_height: i32,
}

impl PageIter {
    /// Creates a page iterator for `rect` clamped to `x >= 0` and `0..screen_height`.
    pub fn new(rect: IRect, screen_height: i32) -> Self {
        let clamped = rect.intersect(IRect {
            x0: 0,
            y0: 0,
            x1: rect.x1.max(0),
            y1: screen_height.max(0),
        });
        if clamped.is_empty() {
            return Self {
                x0: 0,
                x1: 0,
                next_page: 0,
                end_page: 0,
                screen_height: 0,
            };
        }
        let first_page = clamped.y0 / 8;
        let last_page_excl = (clamped.y1 + 7) / 8;
        Self {
            x0: clamped.x0,
            x1: clamped.x1,
            next_page: first_page,
            end_page: last_page_excl.min(256),
            screen_height,
        }
    }
}

impl Iterator for PageIter {
    type Item = MonoPage;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_page >= self.end_page || self.x0 >= self.x1 {
            return None;
        }
        let page = self.next_page;
        self.next_page += 1;
        let y0 = page * 8;
        let y1 = (y0 + 8).min(self.screen_height);
        Some(MonoPage {
            page: page as u8,
            rect: IRect {
                x0: self.x0,
                y0,
                x1: self.x1,
                y1,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_area(r: IRect) -> i64 {
        i64::from(r.width()) * i64::from(r.height())
    }

    #[test]
    fn hollow_rect_first_paint_200x100_stroke_2() {
        let outer = IRect::new(10, 20, 200, 100);
        let edges = hollow_rect_edges(outer, 2);
        let ideal_area: i64 = edges.iter().copied().map(rect_area).sum();
        let inner = IRect::new(12, 22, 196, 96);
        assert_eq!(ideal_area, rect_area(outer) - rect_area(inner));
        assert_eq!(ideal_area, 1184);

        // Verify the four bands are pairwise disjoint.
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert!(edges[i].intersect(edges[j]).is_empty());
            }
        }
    }

    #[test]
    fn stroke_damage_move_resize_tiny_and_clip() {
        // 1px move
        let old_r = IRect::new(10, 20, 200, 100);
        let new_r = IRect::new(11, 20, 200, 100);
        let mut dl_move = DamageList::<8>::new();
        dl_move.push_stroke_damage(StrokeDamageSpec {
            old_outer: Some(old_r),
            new_outer: Some(new_r),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        let moved_merged: i64 = dl_move.as_slice().iter().copied().map(rect_area).sum();
        let moved_windows = dl_move.len();
        assert!(moved_windows >= 1);
        assert_eq!(moved_merged, rect_area(old_r.union(new_r)));

        // Resize
        let resized = IRect::new(10, 20, 220, 110);
        let mut dl_resize = DamageList::<8>::new();
        dl_resize.push_stroke_damage(StrokeDamageSpec {
            old_outer: Some(old_r),
            new_outer: Some(resized),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        let resize_merged: i64 = dl_resize.as_slice().iter().copied().map(rect_area).sum();
        assert!(!dl_resize.is_empty());
        assert_eq!(resize_merged, rect_area(old_r.union(resized)));

        // Tiny box: stroke covers entire box
        let tiny = IRect::new(5, 5, 3, 3);
        let tiny_edges = hollow_rect_edges(tiny, 2);
        assert_eq!(tiny_edges, [tiny, IRect::EMPTY, IRect::EMPTY, IRect::EMPTY]);
        assert_eq!(rect_area(tiny_edges[0]), 9);

        // Off-screen clipping
        let screen = IRect::new(0, 0, 100, 60);
        let partial = IRect::new(-10, -10, 60, 40);
        let mut dl_clip = DamageList::<8>::with_bounds(screen);
        dl_clip.push_stroke_damage(StrokeDamageSpec {
            old_outer: None,
            new_outer: Some(partial),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        for r in dl_clip.as_slice() {
            assert!(r.x0 >= 0 && r.y0 >= 0 && r.x1 <= 100 && r.y1 <= 60);
        }
        let clip_area: i64 = dl_clip.as_slice().iter().copied().map(rect_area).sum();
        assert!(clip_area > 0 && clip_area <= rect_area(partial.intersect(screen)));
    }

    #[test]
    fn stroke_damage_conservative_fallback() {
        let outer = IRect::new(10, 20, 200, 100);
        for spec in [
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: true,
                has_shadow: false,
                ambiguous_outset: false,
            },
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: false,
                has_shadow: true,
                ambiguous_outset: false,
            },
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: false,
                has_shadow: false,
                ambiguous_outset: true,
            },
        ] {
            let mut dl = DamageList::<8>::new();
            dl.push_stroke_damage(spec);
            assert_eq!(dl.as_slice(), &[outer]);
        }
    }
}
