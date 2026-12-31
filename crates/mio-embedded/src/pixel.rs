//! Pixel formats and color conversions for MCU (`Mono1`, `Rgb565`) and MPU/Desktop (`Xrgb8888`).

/// Exact sRGB -> linear EOTF lookup table quantized to `0..=65535` (512 bytes in `.rodata`).
const SRGB_TO_LINEAR_U16: [u16; 256] = [
    0, 20, 40, 60, 80, 99, 119, 139, 159, 179, 199, 219, 241, 264, 288, 313,
    340, 367, 396, 427, 458, 491, 526, 562, 599, 637, 677, 718, 761, 805, 851, 898,
    947, 997, 1048, 1101, 1156, 1212, 1270, 1330, 1391, 1453, 1517, 1583, 1651, 1720, 1790, 1863,
    1937, 2013, 2090, 2170, 2250, 2333, 2418, 2504, 2592, 2681, 2773, 2866, 2961, 3058, 3157, 3258,
    3360, 3464, 3570, 3678, 3788, 3900, 4014, 4129, 4247, 4366, 4488, 4611, 4736, 4864, 4993, 5124,
    5257, 5392, 5530, 5669, 5810, 5953, 6099, 6246, 6395, 6547, 6700, 6856, 7014, 7174, 7335, 7500,
    7666, 7834, 8004, 8177, 8352, 8528, 8708, 8889, 9072, 9258, 9445, 9635, 9828, 10022, 10219, 10417,
    10619, 10822, 11028, 11235, 11446, 11658, 11873, 12090, 12309, 12530, 12754, 12980, 13209, 13440, 13673, 13909,
    14146, 14387, 14629, 14874, 15122, 15371, 15623, 15878, 16135, 16394, 16656, 16920, 17187, 17456, 17727, 18001,
    18277, 18556, 18837, 19121, 19407, 19696, 19987, 20281, 20577, 20876, 21177, 21481, 21787, 22096, 22407, 22721,
    23038, 23357, 23678, 24002, 24329, 24658, 24990, 25325, 25662, 26001, 26344, 26688, 27036, 27386, 27739, 28094,
    28452, 28813, 29176, 29542, 29911, 30282, 30656, 31033, 31412, 31794, 32179, 32567, 32957, 33350, 33745, 34143,
    34544, 34948, 35355, 35764, 36176, 36591, 37008, 37429, 37852, 38278, 38706, 39138, 39572, 40009, 40449, 40891,
    41337, 41785, 42236, 42690, 43147, 43606, 44069, 44534, 45002, 45473, 45947, 46423, 46903, 47385, 47871, 48359,
    48850, 49344, 49841, 50341, 50844, 51349, 51858, 52369, 52884, 53401, 53921, 54445, 54971, 55500, 56032, 56567,
    57105, 57646, 58190, 58737, 59287, 59840, 60396, 60955, 61517, 62082, 62650, 63221, 63795, 64372, 64952, 65535,
];

/// Exact linear -> sRGB OETF lookup table indexed by `lin >> 8` (257 bytes in `.rodata`).
const LINEAR_TO_SRGB_U8: [u8; 257] = [
    0, 13, 22, 28, 34, 38, 42, 46, 49, 53, 56, 58, 61, 64, 66, 68,
    71, 73, 75, 77, 79, 81, 83, 85, 86, 88, 90, 91, 93, 95, 96, 98,
    99, 101, 102, 103, 105, 106, 107, 109, 110, 111, 113, 114, 115, 116, 118, 119,
    120, 121, 122, 123, 124, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136,
    137, 138, 139, 140, 141, 142, 143, 144, 145, 145, 146, 147, 148, 149, 150, 151,
    152, 153, 153, 154, 155, 156, 157, 158, 158, 159, 160, 161, 162, 162, 163, 164,
    165, 166, 166, 167, 168, 169, 169, 170, 171, 172, 172, 173, 174, 174, 175, 176,
    177, 177, 178, 179, 179, 180, 181, 181, 182, 183, 184, 184, 185, 186, 186, 187,
    188, 188, 189, 189, 190, 191, 191, 192, 193, 193, 194, 195, 195, 196, 196, 197,
    198, 198, 199, 199, 200, 201, 201, 202, 202, 203, 204, 204, 205, 205, 206, 207,
    207, 208, 208, 209, 209, 210, 211, 211, 212, 212, 213, 213, 214, 214, 215, 216,
    216, 217, 217, 218, 218, 219, 219, 220, 220, 221, 221, 222, 223, 223, 224, 224,
    225, 225, 226, 226, 227, 227, 228, 228, 229, 229, 230, 230, 231, 231, 232, 232,
    233, 233, 234, 234, 235, 235, 236, 236, 237, 237, 238, 238, 239, 239, 239, 240,
    240, 241, 241, 242, 242, 243, 243, 244, 244, 245, 245, 246, 246, 246, 247, 247,
    248, 248, 249, 249, 250, 250, 251, 251, 251, 252, 252, 253, 253, 254, 254, 255,
    255,
];

#[inline]
const fn linear_u16_to_srgb_u8(lin: u16) -> u8 {
    let idx = (lin >> 8) as usize;
    let frac = (lin & 0xFF) as u32;
    let lo = LINEAR_TO_SRGB_U8[idx] as u32;
    let hi = LINEAR_TO_SRGB_U8[idx + 1] as u32;
    ((lo * (256 - frac) + hi * frac + 128) >> 8) as u8
}

#[inline]
const fn lerp_premul_linear_ch_q8(
    c0: u8,
    a0: u64,
    c1: u8,
    a1: u64,
    a_out: u8,
    t: u64,
    inv: u64,
) -> u8 {
    let l0 = SRGB_TO_LINEAR_U16[c0 as usize] as u64 * a0;
    let l1 = SRGB_TO_LINEAR_U16[c1 as usize] as u64 * a1;
    let pm = (l0 * inv + l1 * t + 128) >> 8;
    let lin = pm / (a_out as u64);
    let clamped = if lin > 65535 { 65535 } else { lin as u16 };
    linear_u16_to_srgb_u8(clamped)
}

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

    /// Premultiplied linear-light sRGB interpolation with Q8 progress (`0..=256`).
    ///
    /// Eliminates dark midpoints on complementary gradients and prevents transparent
    /// stops from bleeding unrelated RGB into gradient edges. Uses 769 bytes of static
    /// `.rodata` LUTs with zero heap allocation and zero floating-point operations.
    #[inline]
    pub const fn lerp_premul_linear_q8(self, other: Self, progress: u16) -> Self {
        if progress == 0 {
            return self;
        }
        if progress >= 256 {
            return other;
        }
        let t = progress as u64;
        let inv = 256 - t;

        let a0 = self.a as u64;
        let a1 = other.a as u64;
        let a_out = ((a0 * inv + a1 * t + 128) >> 8) as u8;
        if a_out == 0 {
            return Self::TRANSPARENT;
        }

        Self::rgba(
            lerp_premul_linear_ch_q8(self.r, a0, other.r, a1, a_out, t, inv),
            lerp_premul_linear_ch_q8(self.g, a0, other.g, a1, a_out, t, inv),
            lerp_premul_linear_ch_q8(self.b, a0, other.b, a1, a_out, t, inv),
            a_out,
        )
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

    fn ref_premul_linear_f64(a: Color, b: Color, t: f64) -> Color {
        let s2l = |c: u8| -> f64 {
            let x = c as f64 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        let l2s = |l: f64| -> u8 {
            let x = l.clamp(0.0, 1.0);
            let s = if x <= 0.0031308 {
                x * 12.92
            } else {
                1.055 * x.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0 + 0.5) as u8
        };
        let a0 = a.a as f64 / 255.0;
        let a1 = b.a as f64 / 255.0;
        let ao = a0 * (1.0 - t) + a1 * t;
        if ao <= 0.0 {
            return Color::TRANSPARENT;
        }
        let ch = |c0: u8, c1: u8| -> u8 {
            let pm = s2l(c0) * a0 * (1.0 - t) + s2l(c1) * a1 * t;
            l2s(pm / ao)
        };
        Color::rgba(
            ch(a.r, b.r),
            ch(a.g, b.g),
            ch(a.b, b.b),
            (ao * 255.0 + 0.5) as u8,
        )
    }

    #[test]
    fn premul_linear_gradient_endpoints_halo_and_accuracy() {
        // 1. Transparent red -> opaque blue: red channel must stay 0 across the whole ramp.
        let trans_red = Color::rgba(255, 0, 0, 0);
        let solid_blue = Color::rgba(0, 0, 255, 255);
        assert_eq!(trans_red.lerp_premul_linear_q8(solid_blue, 0), trans_red);
        assert_eq!(trans_red.lerp_premul_linear_q8(solid_blue, 256), solid_blue);
        assert_eq!(trans_red.lerp_premul_linear_q8(solid_blue, 500), solid_blue);

        let mut max_err_tb = 0u8;
        for step in 1..=256u16 {
            let got = trans_red.lerp_premul_linear_q8(solid_blue, step);
            let exp = ref_premul_linear_f64(trans_red, solid_blue, step as f64 / 256.0);
            assert_eq!(got.r, 0, "transparent red must not bleed red at step {step}");
            max_err_tb = max_err_tb
                .max(got.r.abs_diff(exp.r))
                .max(got.g.abs_diff(exp.g))
                .max(got.b.abs_diff(exp.b))
                .max(got.a.abs_diff(exp.a));
        }
        assert!(max_err_tb <= 1, "transparent-red->blue max error too high: {max_err_tb}");

        // 2. Complementary gradient (red -> cyan): midpoint brighter in linear space than sRGB.
        let red = Color::rgb(255, 0, 0);
        let cyan = Color::rgb(0, 255, 255);
        let mid_lin = red.lerp_premul_linear_q8(cyan, 128);
        let mid_srgb = red.lerp_q8(cyan, 128);
        assert!(mid_lin.r > mid_srgb.r && mid_lin.g > mid_srgb.g && mid_lin.b > mid_srgb.b);

        let mut max_err_comp = 0u8;
        for step in 0..=256u16 {
            let got = red.lerp_premul_linear_q8(cyan, step);
            let exp = ref_premul_linear_f64(red, cyan, step as f64 / 256.0);
            max_err_comp = max_err_comp
                .max(got.r.abs_diff(exp.r))
                .max(got.g.abs_diff(exp.g))
                .max(got.b.abs_diff(exp.b))
                .max(got.a.abs_diff(exp.a));
        }
        assert!(max_err_comp <= 1, "complementary max error too high: {max_err_comp}");

        // 3. Cross-strip consistency: pure function of (start, end, step).
        let strip_a = (0..128u16).map(|x| trans_red.lerp_premul_linear_q8(solid_blue, x));
        let strip_b = (0..128u16).map(|x| trans_red.lerp_premul_linear_q8(solid_blue, x));
        assert!(strip_a.eq(strip_b));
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
