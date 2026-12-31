//! Integer aspect-ratio container layout and inverse coordinate mapping.
//!
//! Inspired by Godot's `AspectRatioContainer`, scoped to any sub-container
//! rectangle (`IRect`) with zero heap allocation and pure integer math.

use crate::IRect;

/// How source content is fitted into the available container rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AspectFitMode {
    /// Fit the entire source inside the container (may leave letterbox/pillarbox margins).
    #[default]
    Contain,
    /// Fill the entire container while preserving aspect ratio (may crop source edges).
    Cover,
}

/// Alignment along one axis when content size differs from container size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AspectAlign {
    /// Align to the leading edge (left or top).
    Start,
    /// Center within the container (or center the crop region in [`AspectFitMode::Cover`]).
    #[default]
    Center,
    /// Align to the trailing edge (right or bottom).
    End,
}

/// Aspect-ratio fitting configuration for a source of size `(src_w, src_h)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AspectBox {
    /// Source width in integer units (must be `> 0` for non-empty layout).
    pub src_w: u32,
    /// Source height in integer units (must be `> 0` for non-empty layout).
    pub src_h: u32,
    /// Fit mode (`Contain` or `Cover`).
    pub mode: AspectFitMode,
    /// Horizontal alignment.
    pub align_x: AspectAlign,
    /// Vertical alignment.
    pub align_y: AspectAlign,
}

impl AspectBox {
    /// Creates a centered `AspectBox` for the given source dimensions and fit mode.
    #[inline]
    pub const fn new(src_w: u32, src_h: u32, mode: AspectFitMode) -> Self {
        Self {
            src_w,
            src_h,
            mode,
            align_x: AspectAlign::Center,
            align_y: AspectAlign::Center,
        }
    }

    /// Sets horizontal and vertical alignment.
    #[inline]
    pub const fn with_align(mut self, align_x: AspectAlign, align_y: AspectAlign) -> Self {
        self.align_x = align_x;
        self.align_y = align_y;
        self
    }

    /// Computes the fitted layout inside `container` using pure integer arithmetic.
    ///
    /// Calling this repeatedly with the same `container` is deterministic and
    /// produces zero 1-pixel drift.
    pub const fn layout(&self, container: IRect) -> AspectLayout {
        if container.is_empty() || self.src_w == 0 || self.src_h == 0 {
            return AspectLayout {
                container,
                content: IRect::EMPTY,
                visible: IRect::EMPTY,
                src_w: self.src_w,
                src_h: self.src_h,
                mode: self.mode,
            };
        }

        let cw = container.width() as i64;
        let ch = container.height() as i64;
        let sw = self.src_w as i64;
        let sh = self.src_h as i64;

        // Cross-multiply to compare sw/sh vs cw/ch without floating-point error.
        let src_wider = sw * ch >= sh * cw;

        let (fit_w, fit_h) = match self.mode {
            AspectFitMode::Contain => {
                if src_wider {
                    let h = (cw * sh) / sw;
                    (cw, if h < 1 { 1 } else { h })
                } else {
                    let w = (ch * sw) / sh;
                    (if w < 1 { 1 } else { w }, ch)
                }
            }
            AspectFitMode::Cover => {
                if src_wider {
                    let w = (ch * sw) / sh;
                    (if w < cw { cw } else { w }, ch)
                } else {
                    let h = (cw * sh) / sw;
                    (cw, if h < ch { ch } else { h })
                }
            }
        };

        let x0 = align_offset(container.x0, cw, fit_w, self.align_x);
        let y0 = align_offset(container.y0, ch, fit_h, self.align_y);
        let content = IRect::new(x0, y0, fit_w as i32, fit_h as i32);
        let visible = container.intersect(content);

        AspectLayout {
            container,
            content,
            visible,
            src_w: self.src_w,
            src_h: self.src_h,
            mode: self.mode,
        }
    }
}

/// Result of laying out an [`AspectBox`] inside a container rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AspectLayout {
    /// Available container bounds.
    pub container: IRect,
    /// Full scaled content bounds (may extend outside `container` in [`AspectFitMode::Cover`]).
    pub content: IRect,
    /// Clipped visible content bounds (`container.intersect(content)`).
    pub visible: IRect,
    /// Source width in integer units.
    pub src_w: u32,
    /// Source height in integer units.
    pub src_h: u32,
    /// Fit mode used to compute this layout.
    pub mode: AspectFitMode,
}

impl AspectLayout {
    /// Returns `true` when the layout has no visible area or zero source dimensions.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.visible.is_empty() || self.content.is_empty() || self.src_w == 0 || self.src_h == 0
    }

    /// Maps a point `(x, y)` in container/screen coordinates back to source coordinates.
    ///
    /// Returns `None` if the point lies outside the visible content area (including
    /// letterbox/pillarbox margins in [`AspectFitMode::Contain`]).
    pub const fn map_to_source(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        if self.is_empty() || !self.visible.contains(x, y) {
            return None;
        }
        let cw = self.content.width() as i64;
        let ch = self.content.height() as i64;
        let dx = (x - self.content.x0) as i64;
        let dy = (y - self.content.y0) as i64;

        let sx = (dx * self.src_w as i64) / cw;
        let sy = (dy * self.src_h as i64) / ch;

        let max_x = self.src_w as i64 - 1;
        let max_y = self.src_h as i64 - 1;
        let sx = if sx < 0 {
            0
        } else if sx > max_x {
            max_x
        } else {
            sx
        };
        let sy = if sy < 0 {
            0
        } else if sy > max_y {
            max_y
        } else {
            sy
        };

        Some((sx as i32, sy as i32))
    }

    /// Maps a source coordinate `(sx, sy)` into container/screen coordinates.
    ///
    /// Returns `None` if `(sx, sy)` is out of source bounds or cropped outside `visible`.
    pub const fn map_to_container(&self, sx: i32, sy: i32) -> Option<(i32, i32)> {
        if self.is_empty() || sx < 0 || sy < 0 || sx >= self.src_w as i32 || sy >= self.src_h as i32 {
            return None;
        }
        let cw = self.content.width() as i64;
        let ch = self.content.height() as i64;
        let cx = self
            .content
            .x0
            .saturating_add(((sx as i64 * cw) / self.src_w as i64) as i32);
        let cy = self
            .content
            .y0
            .saturating_add(((sy as i64 * ch) / self.src_h as i64) as i32);

        if self.visible.contains(cx, cy) {
            Some((cx, cy))
        } else {
            None
        }
    }
}

#[inline]
const fn align_offset(
    container_start: i32,
    container_len: i64,
    content_len: i64,
    align: AspectAlign,
) -> i32 {
    let slack = container_len - content_len;
    let delta = match align {
        AspectAlign::Start => 0,
        AspectAlign::Center => slack / 2,
        AspectAlign::End => slack,
    };
    container_start.saturating_add(delta as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_dimensions_return_empty() {
        let container = IRect::new(10, 20, 100, 50);
        let empty = IRect::new(10, 20, 0, 50);

        for (sw, sh, c) in [
            (0, 100, container),
            (100, 0, container),
            (0, 0, container),
            (16, 9, empty),
            (16, 9, IRect::EMPTY),
        ] {
            for mode in [AspectFitMode::Contain, AspectFitMode::Cover] {
                let layout = AspectBox::new(sw, sh, mode).layout(c);
                assert!(layout.is_empty());
                assert_eq!(layout.visible, IRect::EMPTY);
                assert_eq!(layout.map_to_source(10, 20), None);
                assert_eq!(layout.map_to_container(0, 0), None);
            }
        }
    }

    #[test]
    fn contain_letterbox_margins_do_not_hit() {
        let container = IRect::new(0, 0, 101, 101);
        let layout = AspectBox::new(200, 100, AspectFitMode::Contain).layout(container);

        assert_eq!(layout.content.width(), 101);
        assert_eq!(layout.content.height(), 50);
        assert_eq!(layout.content.y0, 25);
        assert_eq!(layout.visible, layout.content);

        // Top and bottom letterbox margins must not hit.
        assert_eq!(layout.map_to_source(50, 0), None);
        assert_eq!(layout.map_to_source(50, 24), None);
        assert_eq!(layout.map_to_source(50, 75), None);
        assert_eq!(layout.map_to_source(50, 100), None);

        // Inside content maps back accurately.
        assert_eq!(layout.map_to_source(0, 25), Some((0, 0)));
        assert_eq!(layout.map_to_source(50, 50), Some((99, 50)));
        assert_eq!(layout.map_to_source(100, 74), Some((198, 98)));
    }

    #[test]
    fn cover_crops_and_maps_back_to_source() {
        // Ultra-wide 200x100 source in a 100x100 container -> scaled to 200x100 centered at x0=-50.
        let container = IRect::new(0, 0, 100, 100);
        let layout = AspectBox::new(200, 100, AspectFitMode::Cover).layout(container);

        assert_eq!(layout.content, IRect::new(-50, 0, 200, 100));
        assert_eq!(layout.visible, container);

        // Left/right edges of container map to cropped interior of source [50, 150).
        assert_eq!(layout.map_to_source(0, 0), Some((50, 0)));
        assert_eq!(layout.map_to_source(50, 50), Some((100, 50)));
        assert_eq!(layout.map_to_source(99, 99), Some((149, 99)));

        // Cropped source coordinates are hidden; visible ones map back.
        assert_eq!(layout.map_to_container(10, 50), None);
        assert_eq!(layout.map_to_container(190, 50), None);
        assert_eq!(layout.map_to_container(50, 0), Some((0, 0)));
        assert_eq!(layout.map_to_container(100, 50), Some((50, 50)));
    }

    #[test]
    fn portrait_and_ultrawide_odd_dimensions() {
        // Portrait source in wide container (pillarbox).
        let wide = IRect::new(10, 5, 101, 51);
        let portrait_contain = AspectBox::new(9, 16, AspectFitMode::Contain).layout(wide);
        assert_eq!(portrait_contain.content.height(), 51);
        assert!(portrait_contain.content.x0 > wide.x0);
        assert_eq!(portrait_contain.map_to_source(wide.x0, wide.y0), None);
        assert!(
            portrait_contain
                .map_to_source(portrait_contain.content.x0, wide.y0)
                .is_some()
        );

        // Ultra-wide source in tall portrait container.
        let tall = IRect::new(0, 0, 51, 101);
        let ultrawide_contain = AspectBox::new(32, 9, AspectFitMode::Contain).layout(tall);
        assert_eq!(ultrawide_contain.content.width(), 51);
        assert!(ultrawide_contain.content.y0 > 0);
        assert_eq!(ultrawide_contain.map_to_source(25, 0), None);

        let ultrawide_cover = AspectBox::new(32, 9, AspectFitMode::Cover).layout(tall);
        assert_eq!(ultrawide_cover.visible, tall);
        assert!(ultrawide_cover.content.width() > tall.width());
        assert!(ultrawide_cover.map_to_source(0, 0).is_some());
    }

    #[test]
    fn alignment_and_no_drift_on_repeated_layout() {
        let container = IRect::new(10, 20, 101, 61);
        let start = AspectBox::new(100, 50, AspectFitMode::Contain)
            .with_align(AspectAlign::Start, AspectAlign::Start);
        let end = AspectBox::new(100, 50, AspectFitMode::Contain)
            .with_align(AspectAlign::End, AspectAlign::End);

        let l_start = start.layout(container);
        let l_end = end.layout(container);
        assert_eq!(l_start.content.x0, container.x0);
        assert_eq!(l_start.content.y0, container.y0);
        assert_eq!(l_end.content.x1, container.x1);
        assert_eq!(l_end.content.y1, container.y1);

        // Repeated layout must never drift by a pixel.
        let first = AspectBox::new(133, 77, AspectFitMode::Contain).layout(container);
        for _ in 0..16 {
            let next = AspectBox::new(133, 77, AspectFitMode::Contain).layout(container);
            assert_eq!(next, first);
        }
    }
}
