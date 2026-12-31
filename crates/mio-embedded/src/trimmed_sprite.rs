//! Trimmed sprite metadata and logical anchor recovery.
//!
//! Inspired by Godot's `AtlasTexture` margin concept, this module separates a
//! sprite's packed atlas region (with transparent borders trimmed away) from
//! its original logical dimensions and origin offset. Fully transparent frames
//! produce empty regions so they do not waste atlas space.

use crate::IRect;

/// Computed opaque bounding box inside a frame before packing into an atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TrimBounds {
    /// Original logical width before trimming.
    pub orig_w: u16,
    /// Original logical height before trimming.
    pub orig_h: u16,
    /// Left offset (margin) of the trimmed content in the original frame.
    pub offset_x: u16,
    /// Top offset (margin) of the trimmed content in the original frame.
    pub offset_y: u16,
    /// Trimmed content width (`0` for a fully transparent frame).
    pub trim_w: u16,
    /// Trimmed content height (`0` for a fully transparent frame).
    pub trim_h: u16,
}

impl TrimBounds {
    /// Creates an empty (fully transparent) trim result with the given logical size.
    #[inline]
    pub const fn empty(orig_w: u16, orig_h: u16) -> Self {
        Self {
            orig_w,
            orig_h,
            offset_x: 0,
            offset_y: 0,
            trim_w: 0,
            trim_h: 0,
        }
    }

    /// Computes tight trim bounds from an 8-bit alpha buffer in row-major order.
    ///
    /// Pixels with `alpha > alpha_threshold` are considered visible. If no pixel
    /// is visible, returns an empty `TrimBounds` (`trim_w == 0 && trim_h == 0`).
    pub fn from_alpha(alpha: &[u8], width: u16, height: u16, alpha_threshold: u8) -> Self {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || alpha.len() < w.saturating_mul(h) {
            return Self::empty(width, height);
        }

        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut found = false;

        for y in 0..h {
            let row = &alpha[y * w..(y + 1) * w];
            for (x, &a) in row.iter().enumerate() {
                if a > alpha_threshold {
                    if !found {
                        min_x = x;
                        min_y = y;
                        max_x = x;
                        max_y = y;
                        found = true;
                    } else {
                        if x < min_x {
                            min_x = x;
                        }
                        if x > max_x {
                            max_x = x;
                        }
                        if y < min_y {
                            min_y = y;
                        }
                        if y > max_y {
                            max_y = y;
                        }
                    }
                }
            }
        }

        if !found {
            return Self::empty(width, height);
        }

        Self {
            orig_w: width,
            orig_h: height,
            offset_x: min_x as u16,
            offset_y: min_y as u16,
            trim_w: (max_x - min_x + 1) as u16,
            trim_h: (max_y - min_y + 1) as u16,
        }
    }

    /// Returns `true` if the frame is fully transparent and has no packed tile.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.trim_w == 0 || self.trim_h == 0
    }

    /// Right margin trimmed from the original frame.
    #[inline]
    pub const fn margin_right(self) -> u16 {
        if self.is_empty() {
            self.orig_w
        } else {
            self.orig_w
                .saturating_sub(self.offset_x.saturating_add(self.trim_w))
        }
    }

    /// Bottom margin trimmed from the original frame.
    #[inline]
    pub const fn margin_bottom(self) -> u16 {
        if self.is_empty() {
            self.orig_h
        } else {
            self.orig_h
                .saturating_sub(self.offset_y.saturating_add(self.trim_h))
        }
    }

    /// Number of pixels saved by trimming this frame.
    #[inline]
    pub const fn saved_pixels(self) -> u32 {
        let orig = (self.orig_w as u32) * (self.orig_h as u32);
        let trimmed = (self.trim_w as u32) * (self.trim_h as u32);
        orig.saturating_sub(trimmed)
    }
}

/// Summary statistics for a batch of trimmed sprite frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TrimStats {
    pub total_frames: u32,
    pub empty_frames: u32,
    pub original_pixels: u32,
    pub trimmed_pixels: u32,
    pub metadata_bytes: u32,
}

impl TrimStats {
    /// Accumulates a single trimmed sprite entry into the stats.
    pub fn record(&mut self, sprite: TrimmedSprite) {
        self.total_frames = self.total_frames.saturating_add(1);
        if sprite.is_empty() {
            self.empty_frames = self.empty_frames.saturating_add(1);
        }
        self.original_pixels = self
            .original_pixels
            .saturating_add((sprite.orig_w as u32) * (sprite.orig_h as u32));
        self.trimmed_pixels = self
            .trimmed_pixels
            .saturating_add((sprite.trim_w as u32) * (sprite.trim_h as u32));
        self.metadata_bytes = self
            .metadata_bytes
            .saturating_add(core::mem::size_of::<TrimmedSprite>() as u32);
    }

    /// Total pixels saved across all recorded frames.
    #[inline]
    pub const fn saved_pixels(self) -> u32 {
        self.original_pixels.saturating_sub(self.trimmed_pixels)
    }
}

/// Atlas manifest entry for a sprite frame whose transparent edges were trimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TrimmedSprite {
    /// X coordinate of the trimmed tile inside the atlas texture.
    pub atlas_x: u16,
    /// Y coordinate of the trimmed tile inside the atlas texture.
    pub atlas_y: u16,
    /// Width of the trimmed tile in the atlas (`0` if empty).
    pub trim_w: u16,
    /// Height of the trimmed tile in the atlas (`0` if empty).
    pub trim_h: u16,
    /// Original logical width before trimming.
    pub orig_w: u16,
    /// Original logical height before trimming.
    pub orig_h: u16,
    /// Horizontal offset from the original frame's left edge to the trimmed tile.
    pub offset_x: u16,
    /// Vertical offset from the original frame's top edge to the trimmed tile.
    pub offset_y: u16,
}

impl TrimmedSprite {
    /// Creates a manifest entry for a packed trimmed region.
    #[inline]
    pub const fn new(atlas_x: u16, atlas_y: u16, bounds: TrimBounds) -> Self {
        Self {
            atlas_x,
            atlas_y,
            trim_w: bounds.trim_w,
            trim_h: bounds.trim_h,
            orig_w: bounds.orig_w,
            orig_h: bounds.orig_h,
            offset_x: bounds.offset_x,
            offset_y: bounds.offset_y,
        }
    }

    /// Creates an empty manifest entry for a fully transparent frame.
    ///
    /// It reserves no atlas tile (`trim_w == 0`, `trim_h == 0`) while keeping
    /// the original logical dimensions for layout and hit-testing.
    #[inline]
    pub const fn empty(orig_w: u16, orig_h: u16) -> Self {
        Self {
            atlas_x: 0,
            atlas_y: 0,
            trim_w: 0,
            trim_h: 0,
            orig_w,
            orig_h,
            offset_x: 0,
            offset_y: 0,
        }
    }

    /// Returns `true` if this frame is fully transparent and occupies no tile.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.trim_w == 0 || self.trim_h == 0
    }

    /// Atlas source rectangle for this frame, or `IRect::EMPTY` if fully transparent.
    #[inline]
    pub const fn atlas_rect(self) -> IRect {
        if self.is_empty() {
            IRect::EMPTY
        } else {
            IRect::new(
                self.atlas_x as i32,
                self.atlas_y as i32,
                self.trim_w as i32,
                self.trim_h as i32,
            )
        }
    }

    /// Full logical bounding box (and hit box) when drawn at `(origin_x, origin_y)`.
    #[inline]
    pub const fn logical_rect(self, origin_x: i32, origin_y: i32) -> IRect {
        IRect::new(origin_x, origin_y, self.orig_w as i32, self.orig_h as i32)
    }

    /// Actual trimmed destination rectangle on screen when drawn at `(origin_x, origin_y)`.
    ///
    /// Returns `IRect::EMPTY` for fully transparent frames.
    #[inline]
    pub const fn draw_rect(self, origin_x: i32, origin_y: i32) -> IRect {
        if self.is_empty() {
            IRect::EMPTY
        } else {
            IRect::new(
                origin_x.saturating_add(self.offset_x as i32),
                origin_y.saturating_add(self.offset_y as i32),
                self.trim_w as i32,
                self.trim_h as i32,
            )
        }
    }

    /// Tests whether `(px, py)` falls within the sprite's original logical hit box.
    #[inline]
    pub const fn hit_test(self, origin_x: i32, origin_y: i32, px: i32, py: i32) -> bool {
        let r = self.logical_rect(origin_x, origin_y);
        px >= r.x0 && px < r.x1 && py >= r.y0 && py < r.y1
    }

    /// Returns the pivot offset relative to the trimmed tile's top-left corner.
    ///
    /// Use this when rotating a trimmed sprite so that the rotation center
    /// stays anchored at the original logical pivot `(pivot_x, pivot_y)`
    /// rather than drifting to the center of the trimmed bounding box.
    #[inline]
    pub const fn pivot_in_trimmed(self, pivot_x: i32, pivot_y: i32) -> (i32, i32) {
        (
            pivot_x.saturating_sub(self.offset_x as i32),
            pivot_y.saturating_sub(self.offset_y as i32),
        )
    }

    /// Returns the logical center `(x, y)` when drawn at `(origin_x, origin_y)`.
    #[inline]
    pub const fn logical_center(self, origin_x: i32, origin_y: i32) -> (i32, i32) {
        (
            origin_x.saturating_add((self.orig_w as i32) / 2),
            origin_y.saturating_add((self.orig_h as i32) / 2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blit_untrimmed(dst: &mut [u8], dst_w: usize, src: &[u8], src_w: usize, src_h: usize, ox: usize, oy: usize) {
        for y in 0..src_h {
            for x in 0..src_w {
                let a = src[y * src_w + x];
                if a > 0 {
                    dst[(oy + y) * dst_w + (ox + x)] = a;
                }
            }
        }
    }

    fn blit_trimmed(
        dst: &mut [u8],
        dst_w: usize,
        src: &[u8],
        src_w: usize,
        sprite: TrimmedSprite,
        ox: usize,
        oy: usize,
    ) {
        if sprite.is_empty() {
            return;
        }
        let dx0 = ox + sprite.offset_x as usize;
        let dy0 = oy + sprite.offset_y as usize;
        for y in 0..sprite.trim_h as usize {
            for x in 0..sprite.trim_w as usize {
                let a = src[(sprite.offset_y as usize + y) * src_w + (sprite.offset_x as usize + x)];
                if a > 0 {
                    dst[(dy0 + y) * dst_w + (dx0 + x)] = a;
                }
            }
        }
    }

    #[test]
    fn asymmetric_multiframe_matches_untrimmed() {
        const W: usize = 8;
        const H: usize = 8;

        // Frame 0: asymmetric opaque pixels shifted toward top-left.
        let mut f0 = [0u8; W * H];
        f0[W + 2] = 200;
        f0[W + 3] = 255;
        f0[2 * W + 2] = 180;

        // Frame 1: asymmetric opaque pixels shifted toward bottom-right.
        let mut f1 = [0u8; W * H];
        f1[4 * W + 5] = 255;
        f1[5 * W + 6] = 128;
        f1[6 * W + 6] = 220;

        // Frame 2: fully transparent.
        let f2 = [0u8; W * H];

        let frames = [f0, f1, f2];
        let mut stats = TrimStats::default();

        for (idx, frame) in frames.iter().enumerate() {
            let bounds = TrimBounds::from_alpha(frame, W as u16, H as u16, 0);
            let sprite = if bounds.is_empty() {
                TrimmedSprite::empty(W as u16, H as u16)
            } else {
                TrimmedSprite::new((idx * 8) as u16, 0, bounds)
            };
            stats.record(sprite);

            let mut canvas_untrimmed = [0u8; 16 * 16];
            let mut canvas_trimmed = [0u8; 16 * 16];
            blit_untrimmed(&mut canvas_untrimmed, 16, frame, W, H, 3, 4);
            blit_trimmed(&mut canvas_trimmed, 16, frame, W, sprite, 3, 4);
            assert_eq!(canvas_trimmed, canvas_untrimmed, "frame {idx} mismatch");
        }

        assert_eq!(stats.total_frames, 3);
        assert_eq!(stats.empty_frames, 1);
        assert_eq!(stats.original_pixels, 3 * 64);
        assert_eq!(stats.trimmed_pixels, 4 + 6);
        assert_eq!(stats.saved_pixels(), 182);
        assert_eq!(stats.metadata_bytes, 3 * core::mem::size_of::<TrimmedSprite>() as u32);
    }

    #[test]
    fn empty_frame_occupies_no_tile_and_keeps_hitbox() {
        let sprite = TrimmedSprite::empty(16, 12);
        assert!(sprite.is_empty());
        assert_eq!(sprite.atlas_rect(), IRect::EMPTY);
        assert_eq!(sprite.draw_rect(10, 20), IRect::EMPTY);
        assert_eq!(sprite.logical_rect(10, 20), IRect::new(10, 20, 16, 12));
        assert!(sprite.hit_test(10, 20, 10, 20));
        assert!(sprite.hit_test(10, 20, 25, 31));
        assert!(!sprite.hit_test(10, 20, 26, 31));
    }

    #[test]
    fn rotation_pivot_does_not_drift() {
        let bounds = TrimBounds {
            orig_w: 16,
            orig_h: 16,
            offset_x: 5,
            offset_y: 2,
            trim_w: 4,
            trim_h: 6,
        };
        let sprite = TrimmedSprite::new(0, 0, bounds);
        let (ox, oy) = (10, 20);
        let logical_pivot = (8, 8);
        let (px_in_trimmed, py_in_trimmed) = sprite.pivot_in_trimmed(logical_pivot.0, logical_pivot.1);

        let draw = sprite.draw_rect(ox, oy);
        let world_pivot_from_trimmed = (draw.x0 + px_in_trimmed, draw.y0 + py_in_trimmed);
        let world_pivot_logical = sprite.logical_center(ox, oy);
        assert_eq!(world_pivot_from_trimmed, world_pivot_logical);
    }
}
