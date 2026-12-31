//! `#![no_std]` zero-heap 1bpp click/hit masks for irregular icon buttons.
//!
//! Inspired by Godot's `TextureButton` click mask: after a fast rectangular coarse
//! check against the button bounds, pointer coordinates are mapped (with scaling
//! and optional horizontal/vertical flips) into a packed 1bpp bitmap where `1`
//! means clickable and `0` means pass-through.
//!
//! Keyboard focus navigation never samples the mask.

use crate::IRect;

/// Packed 1bpp row-major hit mask (MSB-first within each byte, padded per row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitMask<'a> {
    width: u16,
    height: u16,
    bits: &'a [u8],
}

/// Computes the number of bytes required for a `width x height` 1bpp row-major mask.
#[inline]
pub const fn mask_bytes_for(width: u16, height: u16) -> usize {
    let row_stride = (width as usize).div_ceil(8);
    row_stride * height as usize
}

impl<'a> HitMask<'a> {
    /// Creates a new `HitMask` if dimensions are non-zero and `bits` covers every row.
    #[inline]
    pub const fn new(width: u16, height: u16, bits: &'a [u8]) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let required = mask_bytes_for(width, height);
        if bits.len() < required {
            return None;
        }
        Some(Self {
            width,
            height,
            bits,
        })
    }

    /// Mask width in pixels.
    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Mask height in pixels.
    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Bytes per row (`width.div_ceil(8)`).
    #[inline]
    pub const fn row_stride(&self) -> usize {
        (self.width as usize).div_ceil(8)
    }

    /// Total backing slice length in bytes.
    #[inline]
    pub const fn byte_len(&self) -> usize {
        self.bits.len()
    }

    /// Samples a single mask pixel at local coordinates `(x, y)`.
    #[inline]
    pub const fn hit_local(&self, x: u16, y: u16) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let stride = self.row_stride();
        let byte_idx = y as usize * stride + (x as usize / 8);
        let bit_mask = 0x80u8 >> (x & 7);
        (self.bits[byte_idx] & bit_mask) != 0
    }

    /// Coarse-culls `(px, py)` against `bounds`, then maps and samples the mask.
    ///
    /// Supports arbitrary scaling between `bounds` and mask dimensions, as well
    /// as horizontal (`flip_x`) and vertical (`flip_y`) flipping.
    pub fn hit_rect(&self, bounds: IRect, px: i32, py: i32, flip_x: bool, flip_y: bool) -> bool {
        if bounds.is_empty() || px < bounds.x0 || px >= bounds.x1 || py < bounds.y0 || py >= bounds.y1
        {
            return false;
        }
        let bw = bounds.width() as u64;
        let bh = bounds.height() as u64;
        let dx = (px - bounds.x0) as u64;
        let dy = (py - bounds.y0) as u64;

        let mut mx = ((dx * self.width as u64) / bw) as u16;
        let mut my = ((dy * self.height as u64) / bh) as u16;
        if mx >= self.width {
            mx = self.width - 1;
        }
        if my >= self.height {
            my = self.height - 1;
        }
        if flip_x {
            mx = self.width - 1 - mx;
        }
        if flip_y {
            my = self.height - 1 - my;
        }
        self.hit_local(mx, my)
    }
}

/// Hit-testing policy defining priority between 1bpp masks and expanded touch targets (#56).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HitPolicy {
    /// Standard rectangular bounds check.
    #[default]
    RectOnly,
    /// Coarse rectangular check followed by 1bpp mask sampling (falls back to rect if mask is `None`).
    MaskOnly,
    /// Expanded outer touch zone (#56) takes priority for near-miss taps outside `bounds`,
    /// while interior coordinates still respect the 1bpp mask cutouts.
    MaskWithExpandedTouch { expand_px: i32 },
}

/// Hit-tests a button at pointer `(px, py)` using `bounds`, an optional `HitMask`, and `policy`.
///
/// Missing `mask` (`None`) preserves the original rectangular hit behavior.
pub fn hit_test_button(
    bounds: IRect,
    mask: Option<HitMask<'_>>,
    policy: HitPolicy,
    px: i32,
    py: i32,
    flip_x: bool,
    flip_y: bool,
) -> bool {
    if bounds.is_empty() {
        return false;
    }
    let in_rect = px >= bounds.x0 && px < bounds.x1 && py >= bounds.y0 && py < bounds.y1;
    match policy {
        HitPolicy::RectOnly => in_rect,
        HitPolicy::MaskOnly => match mask {
            Some(m) => m.hit_rect(bounds, px, py, flip_x, flip_y),
            None => in_rect,
        },
        HitPolicy::MaskWithExpandedTouch { expand_px } => {
            let pad = if expand_px > 0 { expand_px } else { 0 };
            let expanded = IRect::new(
                bounds.x0.saturating_sub(pad),
                bounds.y0.saturating_sub(pad),
                bounds.width().saturating_add(pad.saturating_mul(2)),
                bounds.height().saturating_add(pad.saturating_mul(2)),
            );
            let in_expanded =
                px >= expanded.x0 && px < expanded.x1 && py >= expanded.y0 && py < expanded.y1;
            if !in_expanded {
                return false;
            }
            if !in_rect {
                // Near-miss tap in expanded margin (#56) hits regardless of mask.
                return true;
            }
            match mask {
                Some(m) => m.hit_rect(bounds, px, py, flip_x, flip_y),
                None => true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8x8 ring mask: outer border clickable, 4x4 center hollow.
    const RING_8X8: [u8; 8] = [
        0b1111_1111,
        0b1111_1111,
        0b1100_0011,
        0b1100_0011,
        0b1100_0011,
        0b1100_0011,
        0b1111_1111,
        0b1111_1111,
    ];

    #[test]
    fn ring_center_passthrough_and_edge_clickable() {
        let mask = HitMask::new(8, 8, &RING_8X8).unwrap();
        let bounds = IRect::new(10, 20, 8, 8);

        // Edge hits
        assert!(mask.hit_rect(bounds, 10, 20, false, false));
        assert!(mask.hit_rect(bounds, 17, 27, false, false));
        // Center hole passes through
        assert!(!mask.hit_rect(bounds, 13, 23, false, false));
        assert!(!mask.hit_rect(bounds, 14, 24, false, false));
        // Outside coarse rect
        assert!(!mask.hit_rect(bounds, 9, 20, false, false));
        assert!(!mask.hit_rect(bounds, 18, 20, false, false));
    }

    #[test]
    fn scaling_and_flipping() {
        // 2x2 asymmetric mask: only top-left pixel (0, 0) is set.
        const TL_2X2: [u8; 2] = [0b1000_0000, 0b0000_0000];
        let mask = HitMask::new(2, 2, &TL_2X2).unwrap();
        let bounds = IRect::new(0, 0, 20, 20);

        // Unflipped: top-left quadrant [0..10, 0..10)
        assert!(mask.hit_rect(bounds, 5, 5, false, false));
        assert!(!mask.hit_rect(bounds, 15, 5, false, false));
        assert!(!mask.hit_rect(bounds, 5, 15, false, false));

        // Flip X: top-right quadrant [10..20, 0..10)
        assert!(!mask.hit_rect(bounds, 5, 5, true, false));
        assert!(mask.hit_rect(bounds, 15, 5, true, false));

        // Flip Y: bottom-left quadrant [0..10, 10..20)
        assert!(!mask.hit_rect(bounds, 5, 5, false, true));
        assert!(mask.hit_rect(bounds, 5, 15, false, true));

        // Flip both: bottom-right quadrant [10..20, 10..20)
        assert!(mask.hit_rect(bounds, 15, 15, true, true));
        assert!(!mask.hit_rect(bounds, 5, 5, true, true));
    }

    #[test]
    fn non_byte_aligned_width() {
        // 5x2 mask -> stride = 1 byte per row, bits 7..=3 used.
        // Row 0: pixel 4 set (0b0000_1000)
        // Row 1: pixel 0 set (0b1000_0000)
        const MASK_5X2: [u8; 2] = [0b0000_1000, 0b1000_0000];
        let mask = HitMask::new(5, 2, &MASK_5X2).unwrap();
        assert_eq!(mask.row_stride(), 1);
        assert_eq!(mask_bytes_for(5, 2), 2);
        assert!(mask.hit_local(4, 0));
        assert!(!mask.hit_local(3, 0));
        assert!(mask.hit_local(0, 1));
        assert!(!mask.hit_local(4, 1));
        // Out of bounds
        assert!(!mask.hit_local(5, 0));
    }

    #[test]
    fn missing_mask_and_expanded_touch_policy() {
        let mask = HitMask::new(8, 8, &RING_8X8).unwrap();
        let bounds = IRect::new(10, 10, 8, 8);

        // Missing mask falls back to rectangle hit.
        assert!(hit_test_button(
            bounds,
            None,
            HitPolicy::MaskOnly,
            13,
            13,
            false,
            false
        ));
        assert!(!hit_test_button(
            bounds,
            None,
            HitPolicy::MaskOnly,
            9,
            10,
            false,
            false
        ));

        // Expanded touch: margin outside bounds hits, center hole still passes through.
        let policy = HitPolicy::MaskWithExpandedTouch { expand_px: 4 };
        assert!(hit_test_button(
            bounds,
            Some(mask),
            policy,
            7,
            10,
            false,
            false
        ));
        assert!(!hit_test_button(
            bounds,
            Some(mask),
            policy,
            13,
            13,
            false,
            false
        ));
        assert!(!hit_test_button(
            bounds,
            Some(mask),
            policy,
            5,
            10,
            false,
            false
        ));
    }

    #[test]
    fn mask_size_accounting() {
        assert_eq!(mask_bytes_for(16, 16), 32);
        assert_eq!(mask_bytes_for(24, 24), 72);
        assert_eq!(mask_bytes_for(32, 32), 128);
        // Short buffer rejected.
        assert!(HitMask::new(8, 8, &[0u8; 7]).is_none());
        assert!(HitMask::new(0, 8, &[]).is_none());
    }
}
