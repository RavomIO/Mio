//! Pixel formats and color conversions for MCU (`Mono1`, `Rgb565`) and MPU/Desktop (`Xrgb8888`).

/// Device-independent sRGB color with alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[inline]
    pub const fn from_hex(hex: u32) -> Self {
        Self::rgb(
            ((hex >> 16) & 0xFF) as u8,
            ((hex >> 8) & 0xFF) as u8,
            (hex & 0xFF) as u8,
        )
    }

    /// Approximate luma (0..=255) using integer arithmetic (BT.601 weights).
    #[inline]
    pub const fn luma(self) -> u8 {
        ((77u32 * self.r as u32 + 150u32 * self.g as u32 + 29u32 * self.b as u32) >> 8) as u8
    }

    #[inline]
    pub const fn to_mono1(self) -> Mono1 {
        Mono1(self.luma() >= 128)
    }

    #[inline]
    pub const fn to_rgb565(self) -> Rgb565 {
        let r = ((self.r as u16) >> 3) << 11;
        let g = ((self.g as u16) >> 2) << 5;
        let b = (self.b as u16) >> 3;
        Rgb565(r | g | b)
    }

    /// Quantizes `self` to [`Rgb565`] using 4x4 Bayer ordered dithering in screen-space `(x, y)`.
    ///
    /// Intended for gradients and soft shadows; solid colors should continue to use
    /// [`Self::to_rgb565`] to avoid unnecessary pattern noise or re-dithering.
    /// Using absolute screen coordinates guarantees bit-identical output across strip
    /// boundaries and partial-refresh dirty rectangles.
    #[inline]
    pub const fn to_rgb565_dithered(self, x: i32, y: i32) -> Rgb565 {
        const BAYER_4X4: [[u8; 4]; 4] = [
            [0, 8, 2, 10],
            [12, 4, 14, 6],
            [3, 11, 1, 9],
            [15, 7, 13, 5],
        ];
        let t = BAYER_4X4[(y & 3) as usize][(x & 3) as usize];
        // 5-bit channels (R, B) drop 3 LSBs (0..=7); 6-bit G drops 2 LSBs (0..=3).
        let d_rb = t >> 1;
        let d_g = t >> 2;
        let r = if self.r == 0 || self.r == 255 {
            self.r
        } else {
            self.r.saturating_add(d_rb)
        };
        let g = if self.g == 0 || self.g == 255 {
            self.g
        } else {
            self.g.saturating_add(d_g)
        };
        let b = if self.b == 0 || self.b == 255 {
            self.b
        } else {
            self.b.saturating_add(d_rb)
        };
        Rgb565((((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3))
    }

    /// Optional pre-quantization dither helper for RGB565 gradients/shadows.
    #[inline]
    pub const fn to_rgb565_with_dither(self, x: i32, y: i32, dither: bool) -> Rgb565 {
        if dither {
            self.to_rgb565_dithered(x, y)
        } else {
            self.to_rgb565()
        }
    }

    #[inline]
    pub const fn to_xrgb8888(self) -> Xrgb8888 {
        Xrgb8888(((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32))
    }

    /// Q8 progress (`0..=256`, saturated at `256`). Pure integer rounding to nearest.
    #[inline]
    pub const fn lerp_q8(self, other: Self, progress: u16) -> Self {
        let t = if progress > 256 { 256 } else { progress as i32 };
        let r = (self.r as i32 + (((other.r as i32 - self.r as i32) * t + 128) >> 8)) as u8;
        let g = (self.g as i32 + (((other.g as i32 - self.g as i32) * t + 128) >> 8)) as u8;
        let b = (self.b as i32 + (((other.b as i32 - self.b as i32) * t + 128) >> 8)) as u8;
        let a = (self.a as i32 + (((other.a as i32 - self.a as i32) * t + 128) >> 8)) as u8;
        Self::rgba(r, g, b, a)
    }

    /// Q16 progress, saturated at 65536. Round ties toward the larger channel.
    #[inline]
    pub fn lerp_q16(self, other: Self, progress: u32) -> Self {
        let t = progress.min(65536) as i32;
        let channel = |a: u8, b: u8| (a as i32 + (((b as i32 - a as i32) * t + 32768) >> 16)) as u8;
        Self::rgba(
            channel(self.r, other.r),
            channel(self.g, other.g),
            channel(self.b, other.b),
            channel(self.a, other.a),
        )
    }

    /// Linearly interpolates between `self` and `other` by `t` (`0.0..=1.0`).
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        #[cfg(any(
            all(target_arch = "riscv32", not(target_feature = "f")),
            all(target_arch = "arm", not(target_feature = "vfp2"))
        ))]
        {
            let t_q16 = crate::motion::f32_to_q16_clamped(t, 0, crate::motion::Q16_ONE_I32) as u32;
            self.lerp_q16(other, t_q16)
        }
        #[cfg(not(any(
            all(target_arch = "riscv32", not(target_feature = "f")),
            all(target_arch = "arm", not(target_feature = "vfp2"))
        )))]
        {
            let t = t.clamp(0.0, 1.0);
            let lerp_u8 = |a: u8, b: u8| -> u8 {
                let af = a as f32;
                let bf = b as f32;
                (af + (bf - af) * t + 0.5) as u8
            };
            Self {
                r: lerp_u8(self.r, other.r),
                g: lerp_u8(self.g, other.g),
                b: lerp_u8(self.b, other.b),
                a: lerp_u8(self.a, other.a),
            }
        }
    }

    /// Fast integer alpha blend of `fg` (`alpha` in `0..=255`) over `bg` (`0` floating-point ops).
    #[inline]
    pub const fn blend_over(bg: Self, fg: Self, alpha: u8) -> Self {
        if alpha == 0 {
            return bg;
        }
        if alpha == 255 {
            return fg;
        }
        let a = alpha as u32 + 1;
        let inv = 257 - a;
        Self {
            r: ((bg.r as u32 * inv + fg.r as u32 * a) >> 8) as u8,
            g: ((bg.g as u32 * inv + fg.g as u32 * a) >> 8) as u8,
            b: ((bg.b as u32 * inv + fg.b as u32 * a) >> 8) as u8,
            a: 255,
        }
    }
}

/// 1-bit monochrome pixel for u8g2-class OLED/LCD panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Mono1(pub bool);

impl Mono1 {
    pub const OFF: Self = Self(false);
    pub const ON: Self = Self(true);
}

/// 16-bit RGB565 pixel for SPI TFT MCUs (e.g. ST7789) and low-memory Linux MPUs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[repr(transparent)]
pub struct Rgb565(pub u16);

impl Rgb565 {
    pub const BLACK: Self = Self(0x0000);
    pub const WHITE: Self = Self(0xFFFF);

    #[inline]
    pub const fn to_be_bytes(self) -> [u8; 2] {
        self.0.to_be_bytes()
    }

    #[inline]
    pub const fn to_le_bytes(self) -> [u8; 2] {
        self.0.to_le_bytes()
    }
}

/// 32-bit XRGB8888 pixel (`0x00RRGGBB`) for Linux `/dev/fb0`, DRM/KMS, and desktop `softbuffer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[repr(transparent)]
pub struct Xrgb8888(pub u32);

impl Xrgb8888 {
    pub const BLACK: Self = Self(0x0000_0000);
    pub const WHITE: Self = Self(0x00FF_FFFF);
}

/// Target pixel type supported by generic CPU strip buffers.
pub trait Pixel: Copy + Eq + Default {
    fn from_color(color: Color) -> Self;
    fn to_color(self) -> Color;

    #[inline]
    fn blend_mask(&mut self, fg: Color, alpha: u8) {
        match alpha {
            0 => (),
            255 => *self = Self::from_color(fg),
            _ => *self = Self::from_color(Color::blend_over(self.to_color(), fg, alpha)),
        }
    }
}

impl Pixel for Mono1 {
    #[inline]
    fn from_color(color: Color) -> Self {
        color.to_mono1()
    }

    #[inline]
    fn to_color(self) -> Color {
        if self.0 { Color::WHITE } else { Color::BLACK }
    }
}

impl Pixel for Rgb565 {
    #[inline]
    fn blend_mask(&mut self, fg: Color, alpha: u8) {
        match alpha {
            0 => return,
            255 => {
                *self = fg.to_rgb565();
                return;
            }
            _ => (),
        }
        // Expand R/B in separate 16-bit lanes. The maximum weighted sum
        // is 255 * 257, so neither lane carries into the other.
        let p = self.0 as u32;
        let rb = ((p & 0xf800) << 8) | ((p & 31) << 3);
        let rb = rb | ((rb >> 5) & 0x0007_0007);
        let g = (p >> 3) & 0xfc;
        let a = alpha as u32 + 1;
        let rb = rb * (257 - a) + ((fg.r as u32) << 16 | fg.b as u32) * a;
        let g = (g | (g >> 6)) * (257 - a) + fg.g as u32 * a;
        self.0 = (((rb >> 16) & 0xf800) | ((g >> 5) & 0x7e0) | ((rb >> 11) & 31)) as u16;
    }

    #[inline]
    fn from_color(color: Color) -> Self {
        color.to_rgb565()
    }

    #[inline]
    fn to_color(self) -> Color {
        let r5 = ((self.0 >> 11) & 0x1F) as u8;
        let g6 = ((self.0 >> 5) & 0x3F) as u8;
        let b5 = (self.0 & 0x1F) as u8;
        Color::rgb(
            (r5 << 3) | (r5 >> 2),
            (g6 << 2) | (g6 >> 4),
            (b5 << 3) | (b5 >> 2),
        )
    }
}

impl Pixel for Xrgb8888 {
    #[inline]
    fn from_color(color: Color) -> Self {
        color.to_xrgb8888()
    }

    #[inline]
    fn to_color(self) -> Color {
        Color::rgb(
            ((self.0 >> 16) & 0xFF) as u8,
            ((self.0 >> 8) & 0xFF) as u8,
            (self.0 & 0xFF) as u8,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_q8_and_q16_match_f32_reference_within_one_lsb() {
        let a = Color::rgba(17, 240, 83, 64);
        let b = Color::rgba(229, 19, 250, 255);
        assert_eq!(a.lerp_q8(b, 0), a);
        assert_eq!(a.lerp_q8(b, 256), b);
        assert_eq!(a.lerp_q8(b, 500), b);

        for step in 0..=256u16 {
            let t = step as f32 / 256.0;
            let q8 = a.lerp_q8(b, step);
            let q16 = a.lerp_q16(b, (step as u32) << 8);
            let f = a.lerp(b, t);
            assert_eq!(q8, q16, "q8 and aligned q16 must match exactly at step {step}");
            assert!(q8.r.abs_diff(f.r) <= 1);
            assert!(q8.g.abs_diff(f.g) <= 1);
            assert!(q8.b.abs_diff(f.b) <= 1);
            assert!(q8.a.abs_diff(f.a) <= 1);
        }
    }

    #[test]
    fn rgb565_dither_preserves_solid_endpoints() {
        let endpoints = [
            (Color::BLACK, Rgb565::BLACK),
            (Color::WHITE, Rgb565::WHITE),
            (Color::rgb(255, 0, 0), Color::rgb(255, 0, 0).to_rgb565()),
            (Color::rgb(0, 255, 0), Color::rgb(0, 255, 0).to_rgb565()),
            (Color::rgb(0, 0, 255), Color::rgb(0, 0, 255).to_rgb565()),
        ];
        for (color, expected) in endpoints {
            for y in -4..8 {
                for x in -4..8 {
                    assert_eq!(color.to_rgb565_dithered(x, y), expected);
                }
            }
        }
    }

    #[test]
    fn rgb565_dither_reduces_dark_gradient_error_and_banding() {
        // Dark grayscale ramp 0..=63 across 64 columns and 4 rows (one full Bayer tile).
        let mut plain_err = 0i64;
        let mut dither_err = 0i64;
        for y in 0..4 {
            for x in 0..64 {
                let v = x as u8;
                let c = Color::rgb(v, v, v);
                let plain = c.to_rgb565().to_color();
                let dither = c.to_rgb565_dithered(x, y).to_color();
                plain_err += (plain.g as i64 - v as i64).abs();
                dither_err += (dither.g as i64 - v as i64).abs();
            }
        }
        assert!(
            dither_err <= plain_err,
            "expected dither error ({dither_err}) <= plain truncation error ({plain_err})"
        );
        // A single mid-quantization dark gray (e.g. 4) should dither between 0 and >=1 step in G.
        let sample = Color::rgb(4, 2, 4);
        let mut saw_zero = false;
        let mut saw_nonzero = false;
        for y in 0..4 {
            for x in 0..4 {
                if sample.to_rgb565_dithered(x, y) == Rgb565::BLACK {
                    saw_zero = true;
                } else {
                    saw_nonzero = true;
                }
            }
        }
        assert!(saw_zero && saw_nonzero);
    }

    #[test]
    fn rgb565_dither_is_strip_and_dirty_rect_consistent() {
        let height = 24;
        let strip_h = 7; // intentionally not a multiple of 4
        let mut full = [[Rgb565::BLACK; 32]; 24];
        for (y, row) in full.iter_mut().enumerate() {
            for (x, px) in row.iter_mut().enumerate() {
                let c = Color::rgb((x * 8) as u8, (y * 10) as u8, ((x + y) * 4) as u8);
                *px = c.to_rgb565_dithered(x as i32, y as i32);
            }
        }
        let mut strip_y = 0;
        while strip_y < height {
            let end_y = (strip_y + strip_h).min(height);
            for (y, row) in full.iter().enumerate().take(end_y).skip(strip_y) {
                for (x, &expected) in row.iter().enumerate() {
                    let c = Color::rgb((x * 8) as u8, (y * 10) as u8, ((x + y) * 4) as u8);
                    assert_eq!(c.to_rgb565_dithered(x as i32, y as i32), expected);
                }
            }
            strip_y = end_y;
        }
        // Negative coordinates wrap identically modulo 4.
        let c = Color::rgb(19, 23, 29);
        assert_eq!(c.to_rgb565_dithered(-1, -1), c.to_rgb565_dithered(3, 3));
        assert_eq!(c.to_rgb565_with_dither(1, 2, false), c.to_rgb565());
    }
}
