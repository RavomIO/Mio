//! `#![no_std]` zero-heap entry point for pre-shaped glyph sequences.
//!
//! Complex text shaping (ligatures, combining marks, reordering) stays offline on the host tool.
//! The MCU only consumes glyph indices into a [`PackedFont`], Q16.16 fixed-point offsets, and
//! advances, with explicit format and font-resource version checks.

use crate::IRect;
use crate::font::{PackedFont, TextFont};
use crate::motion::Q16_ONE;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Wire/schema version supported by [`ShapedGlyphRun`].
pub const SHAPED_RUN_VERSION: u16 = 1;

/// Single pre-shaped glyph positioned relative to the current pen cursor.
///
/// All offsets and advances use signed Q16.16 fixed-point pixels (`Q16_ONE == 1 px`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedGlyph {
    /// Index into [`PackedFont::glyphs`] (not a Unicode codepoint).
    pub glyph_id: u16,
    /// Horizontal offset from the current pen cursor in Q16.16 pixels.
    pub x_offset: i32,
    /// Vertical offset from the line top in Q16.16 pixels.
    pub y_offset: i32,
    /// Horizontal pen advance after this glyph in Q16.16 pixels.
    pub x_advance: i32,
    /// Vertical pen advance after this glyph in Q16.16 pixels.
    pub y_advance: i32,
}

impl ShapedGlyph {
    /// Creates a pre-shaped glyph with integer pixel offsets and advances converted to Q16.16.
    #[inline]
    pub const fn from_px(
        glyph_id: u16,
        x_offset_px: i32,
        y_offset_px: i32,
        x_advance_px: i32,
        y_advance_px: i32,
    ) -> Self {
        Self {
            glyph_id,
            x_offset: x_offset_px << 16,
            y_offset: y_offset_px << 16,
            x_advance: x_advance_px << 16,
            y_advance: y_advance_px << 16,
        }
    }
}

/// Errors returned when validating a [`ShapedGlyphRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapedRunError {
    /// [`ShapedGlyphRun::format_version`] does not match [`SHAPED_RUN_VERSION`].
    UnsupportedFormatVersion { found: u16, expected: u16 },
    /// [`ShapedGlyphRun::font_version`] does not match the caller's target font resource version.
    FontVersionMismatch { found: u32, expected: u32 },
    /// Declared glyph count does not match the available slice length.
    CorruptLength { declared: usize, available: usize },
    /// Glyph index is outside [`PackedFont::glyphs`] when strict validation is requested.
    UnknownGlyph { glyph_id: u16, glyph_count: usize },
}

/// Pre-shaped glyph sequence produced offline for zero-heap MCU rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedGlyphRun<'a> {
    /// Run schema version (must equal [`SHAPED_RUN_VERSION`]).
    pub format_version: u16,
    /// Resource version of the target [`PackedFont`] this run was shaped against.
    pub font_version: u32,
    /// Declared glyph count (verified against `glyphs.len()`).
    pub declared_len: usize,
    /// Pre-shaped glyphs in visual order.
    pub glyphs: &'a [ShapedGlyph],
}

impl<'a> ShapedGlyphRun<'a> {
    /// Creates a valid run header matching [`SHAPED_RUN_VERSION`] and `glyphs.len()`.
    #[inline]
    pub const fn new(font_version: u32, glyphs: &'a [ShapedGlyph]) -> Self {
        Self {
            format_version: SHAPED_RUN_VERSION,
            font_version,
            declared_len: glyphs.len(),
            glyphs,
        }
    }

    /// Validates format version, target font version, and declared slice length.
    pub fn validate(&self, expected_font_version: u32) -> Result<(), ShapedRunError> {
        if self.format_version != SHAPED_RUN_VERSION {
            return Err(ShapedRunError::UnsupportedFormatVersion {
                found: self.format_version,
                expected: SHAPED_RUN_VERSION,
            });
        }
        if self.font_version != expected_font_version {
            return Err(ShapedRunError::FontVersionMismatch {
                found: self.font_version,
                expected: expected_font_version,
            });
        }
        if self.declared_len != self.glyphs.len() {
            return Err(ShapedRunError::CorruptLength {
                declared: self.declared_len,
                available: self.glyphs.len(),
            });
        }
        Ok(())
    }

    /// Validates the run header and rejects any `glyph_id` outside `font.glyphs`.
    pub fn validate_strict(
        &self,
        font: &PackedFont,
        expected_font_version: u32,
    ) -> Result<(), ShapedRunError> {
        self.validate(expected_font_version)?;
        let glyph_count = font.glyphs.len();
        for g in self.glyphs {
            if (g.glyph_id as usize) >= glyph_count {
                return Err(ShapedRunError::UnknownGlyph {
                    glyph_id: g.glyph_id,
                    glyph_count,
                });
            }
        }
        Ok(())
    }
}

#[inline]
const fn q16_to_px_round(q: i32) -> i32 {
    let v = q as i64;
    if v >= 0 {
        ((v + (Q16_ONE as i64) / 2) >> 16) as i32
    } else {
        -((-v + (Q16_ONE as i64) / 2) >> 16) as i32
    }
}

/// Measures a validated [`ShapedGlyphRun`], returning `(width, line_height)` in physical pixels.
pub fn measure_shaped_run(
    font: &PackedFont,
    run: &ShapedGlyphRun<'_>,
    expected_font_version: u32,
) -> Result<(i32, i32), ShapedRunError> {
    run.validate(expected_font_version)?;
    let mut pen_x_q16 = 0i32;
    let mut max_x_q16 = 0i32;
    for g in run.glyphs {
        pen_x_q16 = pen_x_q16.saturating_add(g.x_advance);
        if pen_x_q16 > max_x_q16 {
            max_x_q16 = pen_x_q16;
        }
    }
    Ok((q16_to_px_round(max_x_q16), font.line_height()))
}

/// Renders a validated [`ShapedGlyphRun`] onto `canvas` at baseline top-left `(x, y)`.
///
/// Unknown `glyph_id` entries are replaced with a compact placeholder box so malformed glyph
/// references never panic or read out of bounds. Call [`ShapedGlyphRun::validate_strict`] first
/// if unknown glyphs should be rejected instead of replaced.
pub fn draw_shaped_run<C: Canvas + ?Sized>(
    font: &PackedFont,
    canvas: &mut C,
    pos: (i32, i32),
    run: &ShapedGlyphRun<'_>,
    expected_font_version: u32,
    fg: Color,
    bg: Option<Color>,
) -> Result<IRect, ShapedRunError> {
    let (x, y) = pos;
    let (tw, lh) = measure_shaped_run(font, run, expected_font_version)?;
    if let Some(bg_c) = bg {
        canvas.fill_rect(IRect::new(x, y, tw, lh), bg_c);
    }

    let clip = canvas.clip_rect();
    let mut pen_x_q16 = 0i32;
    let mut pen_y_q16 = 0i32;

    for g in run.glyphs {
        let px_x = x.saturating_add(q16_to_px_round(pen_x_q16.saturating_add(g.x_offset)));
        let px_y = y.saturating_add(q16_to_px_round(pen_y_q16.saturating_add(g.y_offset)));

        if let Some(glyph) = font.glyphs.get(g.glyph_id as usize) {
            let gx = px_x.saturating_add(glyph.offset_x as i32);
            let gy = px_y.saturating_add(glyph.offset_y as i32);
            let gw = glyph.width as usize;
            let gh = glyph.height as usize;
            if gw > 0
                && gh > 0
                && gx + (gw as i32) > clip.x0
                && gx < clip.x1
                && gy + (gh as i32) > clip.y0
                && gy < clip.y1
            {
                let total_bits = gw * gh * (font.bpp as usize);
                let byte_len = total_bits.div_ceil(8);
                let start = glyph.data_offset as usize;
                if let Some(slice) = font.data.get(start..start + byte_len) {
                    canvas.blend_alpha_mask((gx, gy), gw, gh, font.bpp, slice, fg);
                }
            }
        } else {
            let box_sz = (lh - 2).max(6);
            canvas.stroke_rect(IRect::new(px_x + 1, px_y + 1, box_sz - 2, box_sz), 1, fg);
        }

        pen_x_q16 = pen_x_q16.saturating_add(g.x_advance);
        pen_y_q16 = pen_y_q16.saturating_add(g.y_advance);
    }

    Ok(IRect::new(x, y, tw, lh))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::PackedGlyph;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    // Minimal 1-bpp synthetic font with 3 glyphs:
    // 0: 'a' (3x3 solid bar bottom)
    // 1: 'ﬁ' ligature (5x3 wide block)
    // 2: combining mark '́' (3x1 acute bar, zero advance)
    static TEST_GLYPHS: [PackedGlyph; 3] = [
        PackedGlyph {
            ch: 'a',
            advance_x: 4,
            offset_x: 0,
            offset_y: 2,
            width: 3,
            height: 3,
            data_offset: 0,
        },
        PackedGlyph {
            ch: '\u{FB01}',
            advance_x: 6,
            offset_x: 0,
            offset_y: 1,
            width: 5,
            height: 3,
            data_offset: 2,
        },
        PackedGlyph {
            ch: '\u{0301}',
            advance_x: 0,
            offset_x: 0,
            offset_y: 0,
            width: 3,
            height: 1,
            data_offset: 4,
        },
    ];

    // 1-bpp MSB-first packed masks:
    // glyph 0 (9 bits -> 2 bytes): 111_101_111_0000000 = 0xFE, 0x80
    // glyph 1 (15 bits -> 2 bytes): 11111_10001_11111_0 = 0xFC, 0x7E
    // glyph 2 (3 bits -> 1 byte): 111_00000 = 0xE0
    static TEST_DATA: [u8; 5] = [0xFE, 0x80, 0xFC, 0x7E, 0xE0];

    static TEST_FONT: PackedFont = PackedFont {
        line_height: 8,
        ascent: 6,
        bpp: 1,
        glyphs: &TEST_GLYPHS,
        data: &TEST_DATA,
        kern_pairs: &[],
    };

    const FONT_VER: u32 = 0x2026_0101;

    #[test]
    fn ligature_and_combining_mark_layout_matches_reference() {
        // Sequence: ligature 'ﬁ' (id=1, adv=6) + 'a' (id=0, adv=4) + combining acute (id=2, x_off=-4, adv=0)
        let glyphs = [
            ShapedGlyph::from_px(1, 0, 0, 6, 0),
            ShapedGlyph::from_px(0, 0, 0, 4, 0),
            ShapedGlyph::from_px(2, -4, 0, 0, 0),
        ];
        let run = ShapedGlyphRun::new(FONT_VER, &glyphs);
        assert_eq!(run.validate_strict(&TEST_FONT, FONT_VER), Ok(()));
        assert_eq!(measure_shaped_run(&TEST_FONT, &run, FONT_VER), Ok((10, 8)));

        let bg = Rgb565(0);
        let fg = Color::rgb(0xFF, 0xFF, 0xFF);
        let mut buf = [bg; 16 * 8];
        let mut strip = StripBuffer::new(IRect::new(0, 0, 16, 8), &mut buf).unwrap();
        let rect = draw_shaped_run(&TEST_FONT, &mut strip, (1, 0), &run, FONT_VER, fg, None).unwrap();
        assert_eq!(rect, IRect::new(1, 0, 10, 8));

        // Combining mark should sit at x = 1 + (6 + 4 - 4) = 7, y = 0, width = 3.
        assert_ne!(buf[7], bg);
        assert_ne!(buf[8], bg);
        assert_ne!(buf[9], bg);
        assert_eq!(buf[6], bg);
        assert_eq!(buf[10], bg);
    }

    #[test]
    fn rejects_version_mismatch_and_corrupt_length() {
        let glyphs = [ShapedGlyph::from_px(0, 0, 0, 4, 0)];

        let bad_fmt = ShapedGlyphRun {
            format_version: SHAPED_RUN_VERSION + 1,
            font_version: FONT_VER,
            declared_len: 1,
            glyphs: &glyphs,
        };
        assert_eq!(
            bad_fmt.validate(FONT_VER),
            Err(ShapedRunError::UnsupportedFormatVersion {
                found: SHAPED_RUN_VERSION + 1,
                expected: SHAPED_RUN_VERSION,
            })
        );

        let bad_font = ShapedGlyphRun::new(FONT_VER + 1, &glyphs);
        assert_eq!(
            measure_shaped_run(&TEST_FONT, &bad_font, FONT_VER),
            Err(ShapedRunError::FontVersionMismatch {
                found: FONT_VER + 1,
                expected: FONT_VER,
            })
        );

        let corrupt_len = ShapedGlyphRun {
            format_version: SHAPED_RUN_VERSION,
            font_version: FONT_VER,
            declared_len: 4,
            glyphs: &glyphs,
        };
        assert_eq!(
            corrupt_len.validate(FONT_VER),
            Err(ShapedRunError::CorruptLength {
                declared: 4,
                available: 1,
            })
        );
    }

    #[test]
    fn unknown_glyph_rejected_in_strict_and_replaced_when_drawing() {
        let glyphs = [ShapedGlyph::from_px(99, 0, 0, 8, 0)];
        let run = ShapedGlyphRun::new(FONT_VER, &glyphs);

        assert_eq!(
            run.validate_strict(&TEST_FONT, FONT_VER),
            Err(ShapedRunError::UnknownGlyph {
                glyph_id: 99,
                glyph_count: TEST_GLYPHS.len(),
            })
        );

        let bg = Rgb565(0);
        let fg = Color::rgb(0xFF, 0xFF, 0xFF);
        let mut buf = [bg; 16 * 8];
        let mut strip = StripBuffer::new(IRect::new(0, 0, 16, 8), &mut buf).unwrap();
        let rect = draw_shaped_run(&TEST_FONT, &mut strip, (0, 0), &run, FONT_VER, fg, None).unwrap();
        assert_eq!(rect, IRect::new(0, 0, 8, 8));
        assert!(buf.iter().any(|&p| p != bg), "expected placeholder box pixels");
    }
}
