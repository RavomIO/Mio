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

/// Checked premultiplied-alpha sRGB color (`r <= a`, `g <= a`, `b <= a`).
///
/// Used as an explicit input contract for image compositing paths so callers
/// cannot accidentally mix straight-alpha [`Color`] and premultiplied pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PremultipliedColor {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl PremultipliedColor {
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// Creates a premultiplied color if and only if `r <= a`, `g <= a`, and `b <= a`.
    #[inline]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Option<Self> {
        if r <= a && g <= a && b <= a {
            Some(Self { r, g, b, a })
        } else {
            None
        }
    }

    /// Converts a straight-alpha [`Color`] into a premultiplied color using integer rounding.
    #[inline]
    pub const fn from_straight(color: Color) -> Self {
        if color.a == 0 {
            return Self::TRANSPARENT;
        }
        if color.a == 255 {
            return Self {
                r: color.r,
                g: color.g,
                b: color.b,
                a: 255,
            };
        }
        let a = color.a as u32;
        Self {
            r: ((color.r as u32 * a + 127) / 255) as u8,
            g: ((color.g as u32 * a + 127) / 255) as u8,
            b: ((color.b as u32 * a + 127) / 255) as u8,
            a: color.a,
        }
    }

    /// Explicitly unpremultiplies back into a straight-alpha [`Color`].
    ///
    /// Returns [`Color::TRANSPARENT`] when `a == 0`.
    #[inline]
    pub const fn to_straight(self) -> Color {
        if self.a == 0 {
            return Color::TRANSPARENT;
        }
        if self.a == 255 {
            return Color::rgba(self.r, self.g, self.b, 255);
        }
        let a = self.a as u32;
        let half = a / 2;
        Color::rgba(
            unpremul_channel(self.r, a, half),
            unpremul_channel(self.g, a, half),
            unpremul_channel(self.b, a, half),
            self.a,
        )
    }

    #[inline]
    pub const fn r(self) -> u8 {
        self.r
    }

    #[inline]
    pub const fn g(self) -> u8 {
        self.g
    }

    #[inline]
    pub const fn b(self) -> u8 {
        self.b
    }

    #[inline]
    pub const fn a(self) -> u8 {
        self.a
    }

    /// Composites a premultiplied source pixel over an opaque `bg` color.
    ///
    /// Computes `src + bg * (1 - src.a)` with integer rounding and saturates to `255`.
    #[inline]
    pub const fn blend_over(bg: Color, src: Self) -> Color {
        if src.a == 0 {
            return Color::rgba(bg.r, bg.g, bg.b, 255);
        }
        if src.a == 255 {
            return Color::rgba(src.r, src.g, src.b, 255);
        }
        let inv = (255 - src.a) as u32;
        Color::rgba(
            blend_premul_channel(bg.r, src.r, inv),
            blend_premul_channel(bg.g, src.g, inv),
            blend_premul_channel(bg.b, src.b, inv),
            255,
        )
    }
}

#[inline]
const fn unpremul_channel(c: u8, a: u32, half: u32) -> u8 {
    let v = (c as u32 * 255 + half) / a;
    if v > 255 { 255 } else { v as u8 }
}

#[inline]
const fn blend_premul_channel(bg_c: u8, src_c: u8, inv: u32) -> u8 {
    let v = src_c as u32 + (bg_c as u32 * inv + 127) / 255;
    if v > 255 { 255 } else { v as u8 }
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
    fn premultiplied_contract_rejects_invalid_channels() {
        assert_eq!(PremultipliedColor::new(0, 0, 0, 0), Some(PremultipliedColor::TRANSPARENT));
        assert_eq!(PremultipliedColor::new(1, 0, 0, 0), None);
        assert_eq!(PremultipliedColor::new(0, 129, 0, 128), None);
        assert_eq!(PremultipliedColor::new(0, 0, 200, 199), None);
        let p = PremultipliedColor::new(128, 64, 0, 128).unwrap();
        assert_eq!((p.r(), p.g(), p.b(), p.a()), (128, 64, 0, 128));
    }

    #[test]
    fn premultiplied_blend_matches_f64_reference() {
        let bgs = [
            Color::rgb(0, 0, 0),
            Color::rgb(255, 255, 255),
            Color::rgb(40, 120, 200),
        ];
        let alphas = [0u8, 1, 2, 3, 16, 64, 127, 128, 254, 255];
        let fgs = [
            (255u8, 0u8, 0u8),
            (255, 255, 255),
            (17, 240, 83),
            (0, 0, 0),
        ];

        for &bg in &bgs {
            for &(r, g, b) in &fgs {
                for &a in &alphas {
                    let src = PremultipliedColor::from_straight(Color::rgba(r, g, b, a));
                    let got = PremultipliedColor::blend_over(bg, src);
                    assert_eq!(got.a, 255);

                    let af = a as f64 / 255.0;
                    let ref_ch = |bc: u8, fc: u8| -> u8 {
                        ((fc as f64 * af + bc as f64 * (1.0 - af)).round()).clamp(0.0, 255.0) as u8
                    };
                    let exp_r = ref_ch(bg.r, r);
                    let exp_g = ref_ch(bg.g, g);
                    let exp_b = ref_ch(bg.b, b);
                    assert!(
                        got.r.abs_diff(exp_r) <= 1
                            && got.g.abs_diff(exp_g) <= 1
                            && got.b.abs_diff(exp_b) <= 1,
                        "mismatch for bg={bg:?} fg=({r},{g},{b},{a}): got={got:?} exp=({exp_r},{exp_g},{exp_b})"
                    );
                }
            }
        }
    }

    #[test]
    fn premultiplied_detects_double_premul_dark_fringe_and_rgb565_error() {
        let straight = Color::rgba(255, 255, 255, 128);
        let once = PremultipliedColor::from_straight(straight);
        let wrong_twice = PremultipliedColor::from_straight(Color::rgba(
            once.r(),
            once.g(),
            once.b(),
            once.a(),
        ));
        let bg = Color::BLACK;
        let correct = PremultipliedColor::blend_over(bg, once);
        let darkened = PremultipliedColor::blend_over(bg, wrong_twice);
        // Double premultiplication cuts brightness roughly in half (128 -> ~64).
        assert!(correct.r.saturating_sub(darkened.r) >= 60);

        // Verify roundtrip unpremultiply for opaque and transparent.
        assert_eq!(PremultipliedColor::TRANSPARENT.to_straight(), Color::TRANSPARENT);
        assert_eq!(
            PremultipliedColor::from_straight(Color::rgb(12, 34, 56)).to_straight(),
            Color::rgb(12, 34, 56)
        );

        // Check RGB565 quantization error bound (<= 7 for R/B, <= 3 for G).
        let q565 = correct.to_rgb565().to_color();
        assert!(correct.r.abs_diff(q565.r) <= 7);
        assert!(correct.g.abs_diff(q565.g) <= 3);
        assert!(correct.b.abs_diff(q565.b) <= 7);
    }
}
