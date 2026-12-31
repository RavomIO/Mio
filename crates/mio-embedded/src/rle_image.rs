//! Row-indexed RLE image format for `#![no_std]`, zero-heap partial decoding.
//!
//! Each row has an entry in a `u32` offset table so strip/page renderers can
//! seek directly to the intersecting rows without decoding the full image.
//!
//! # Binary Layout (Little-Endian)
//! - `[0..4]`  Magic: `b"MRLE"`
//! - `[4]`     Version: `1`
//! - `[5]`     Format: `1` = `Rgb565`, `2` = `Rgb565Transparent`
//! - `[6..8]`  Reserved: `0`
//! - `[8..10]` Width: `u16` (`>= 1`)
//! - `[10..12]` Height: `u16` (`>= 1`)
//! - `[12..12 + (height + 1) * 4]` Row payload byte offsets (`u32`, non-decreasing)
//! - `[payload..]` Per-row RLE opcode stream:
//!   - `0x00..=0x3F`: transparent skip `(tag + 1)` pixels (only in `Rgb565Transparent`)
//!   - `0x40..=0x7F`: solid run `(tag - 0x40 + 1)` pixels + 2-byte LE RGB565
//!   - `0x80..=0xBF`: literal run `(tag - 0x80 + 1)` pixels + `2 * len` bytes LE RGB565
//!   - `0xC0..=0xFF`: long solid run `(tag - 0xC0 + 65)` pixels + 2-byte LE RGB565

use crate::pixel::{Pixel, Rgb565};
use crate::surface::Canvas;

const MAGIC: &[u8; 4] = b"MRLE";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 12;

/// Pixel format stored in a row-indexed RLE image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RleFormat {
    /// Opaque RGB565 pixels.
    Rgb565 = 1,
    /// RGB565 pixels with transparent skip runs.
    Rgb565Transparent = 2,
}

/// Errors returned while parsing, encoding, or decoding an [`RleImage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RleError {
    /// Input buffer ended before the expected field or run payload.
    Truncated,
    /// Missing or invalid `b"MRLE"` magic bytes.
    BadMagic,
    /// Unsupported format version.
    UnsupportedVersion(u8),
    /// Unknown pixel format identifier.
    InvalidFormat(u8),
    /// Zero width or height.
    InvalidDimensions,
    /// Row offset table is non-monotonic or exceeds the payload length.
    InvalidRowIndex,
    /// Requested row index is outside `0..height`.
    RowOutOfBounds,
    /// Transparent skip opcode encountered in an opaque image.
    InvalidOpcode(u8),
    /// Decoded row pixel count does not match image width.
    RowLengthMismatch,
    /// Output buffer is too small for the encoded image.
    BufferTooSmall,
}

/// Counters collected during partial RLE decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RleDecodeStats {
    /// Number of rows actually visited/decoded.
    pub rows_decoded: usize,
    /// Number of compressed payload bytes read.
    pub bytes_read: usize,
    /// Number of destination pixels written.
    pub pixels_written: usize,
    /// Number of transparent pixels skipped.
    pub pixels_skipped: usize,
}

/// Borrowed view over a row-indexed RLE image stored in Flash or a slice.
#[derive(Debug, Clone, Copy)]
pub struct RleImage<'a> {
    bytes: &'a [u8],
    width: u16,
    height: u16,
    format: RleFormat,
    payload_offset: usize,
}

impl<'a> RleImage<'a> {
    /// Parses and validates the header and row index table bounds.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, RleError> {
        if bytes.len() < HEADER_LEN {
            return Err(RleError::Truncated);
        }
        if &bytes[0..4] != MAGIC {
            return Err(RleError::BadMagic);
        }
        let version = bytes[4];
        if version != VERSION {
            return Err(RleError::UnsupportedVersion(version));
        }
        let format = match bytes[5] {
            1 => RleFormat::Rgb565,
            2 => RleFormat::Rgb565Transparent,
            other => return Err(RleError::InvalidFormat(other)),
        };
        let width = u16::from_le_bytes([bytes[8], bytes[9]]);
        let height = u16::from_le_bytes([bytes[10], bytes[11]]);
        if width == 0 || height == 0 {
            return Err(RleError::InvalidDimensions);
        }

        let index_entries = (height as usize)
            .checked_add(1)
            .ok_or(RleError::InvalidDimensions)?;
        let index_bytes = index_entries
            .checked_mul(4)
            .ok_or(RleError::InvalidDimensions)?;
        let payload_offset = HEADER_LEN
            .checked_add(index_bytes)
            .ok_or(RleError::Truncated)?;
        if bytes.len() < payload_offset {
            return Err(RleError::Truncated);
        }

        Ok(Self {
            bytes,
            width,
            height,
            format,
            payload_offset,
        })
    }

    /// Image width in pixels.
    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Image height in pixels.
    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Pixel format.
    #[inline]
    pub const fn format(&self) -> RleFormat {
        self.format
    }

    /// Returns the total encoded byte size.
    #[inline]
    pub const fn encoded_len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns the compressed payload slice for row `y`.
    pub fn row_slice(&self, y: u16) -> Result<&'a [u8], RleError> {
        if y >= self.height {
            return Err(RleError::RowOutOfBounds);
        }
        let start = self.read_offset(y as usize)? as usize;
        let end = self.read_offset(y as usize + 1)? as usize;
        let payload = &self.bytes[self.payload_offset..];
        if start > end || end > payload.len() {
            return Err(RleError::InvalidRowIndex);
        }
        Ok(&payload[start..end])
    }

    #[inline]
    fn read_offset(&self, index: usize) -> Result<u32, RleError> {
        let pos = HEADER_LEN
            .checked_add(index.checked_mul(4).ok_or(RleError::InvalidRowIndex)?)
            .ok_or(RleError::InvalidRowIndex)?;
        let slice = self
            .bytes
            .get(pos..pos + 4)
            .ok_or(RleError::InvalidRowIndex)?;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    /// Decodes a horizontal slice of row `y` into `dst`, starting at source column `x_start`.
    ///
    /// Transparent pixels leave the corresponding element in `dst` untouched.
    pub fn decode_row_into_slice(
        &self,
        y: u16,
        x_start: u16,
        dst: &mut [Rgb565],
    ) -> Result<RleDecodeStats, RleError> {
        let row = self.row_slice(y)?;
        let mut stats = RleDecodeStats {
            rows_decoded: 1,
            bytes_read: row.len(),
            pixels_written: 0,
            pixels_skipped: 0,
        };
        let x0 = x_start as usize;
        let x1 = x0.saturating_add(dst.len()).min(self.width as usize);

        self.decode_row_inner(row, |col, color| {
            if let Some(color) = color {
                if col >= x0 && col < x1 {
                    dst[col - x0] = color;
                    stats.pixels_written += 1;
                }
            } else if col >= x0 && col < x1 {
                stats.pixels_skipped += 1;
            }
        })?;
        Ok(stats)
    }

    /// Blits the image directly onto `canvas` at `(dst_x, dst_y)`, decoding only
    /// the rows that intersect `canvas.clip_rect()`.
    pub fn blit_to_canvas<C: Canvas>(
        &self,
        canvas: &mut C,
        dst_x: i32,
        dst_y: i32,
    ) -> Result<RleDecodeStats, RleError> {
        let bounds = canvas.clip_rect();
        let img_w = self.width as i32;
        let img_h = self.height as i32;

        let clip_x0 = dst_x.max(bounds.x0);
        let clip_y0 = dst_y.max(bounds.y0);
        let clip_x1 = dst_x.saturating_add(img_w).min(bounds.x1);
        let clip_y1 = dst_y.saturating_add(img_h).min(bounds.y1);

        if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return Ok(RleDecodeStats::default());
        }

        let src_x0 = (clip_x0 - dst_x) as usize;
        let src_x1 = (clip_x1 - dst_x) as usize;
        let src_y0 = (clip_y0 - dst_y) as u16;
        let src_y1 = (clip_y1 - dst_y) as u16;

        let mut stats = RleDecodeStats::default();
        for sy in src_y0..src_y1 {
            let row = self.row_slice(sy)?;
            stats.rows_decoded += 1;
            stats.bytes_read += row.len();
            let target_y = dst_y + sy as i32;

            self.decode_row_inner(row, |col, color| {
                if col >= src_x0 && col < src_x1 {
                    if let Some(color) = color {
                        canvas.set_pixel(dst_x + col as i32, target_y, color.to_color());
                        stats.pixels_written += 1;
                    } else {
                        stats.pixels_skipped += 1;
                    }
                }
            })?;
        }

        Ok(stats)
    }

    fn decode_row_inner<F>(&self, row: &[u8], mut emit: F) -> Result<(), RleError>
    where
        F: FnMut(usize, Option<Rgb565>),
    {
        let mut cursor = 0usize;
        let mut col = 0usize;
        let width = self.width as usize;

        while cursor < row.len() {
            let tag = row[cursor];
            cursor += 1;

            match tag {
                0x00..=0x3F => {
                    if self.format != RleFormat::Rgb565Transparent {
                        return Err(RleError::InvalidOpcode(tag));
                    }
                    let count = tag as usize + 1;
                    if col + count > width {
                        return Err(RleError::RowLengthMismatch);
                    }
                    for i in 0..count {
                        emit(col + i, None);
                    }
                    col += count;
                }
                0x40..=0x7F => {
                    let count = (tag - 0x40) as usize + 1;
                    let raw = row.get(cursor..cursor + 2).ok_or(RleError::Truncated)?;
                    cursor += 2;
                    let color = Rgb565(u16::from_le_bytes([raw[0], raw[1]]));
                    if col + count > width {
                        return Err(RleError::RowLengthMismatch);
                    }
                    for i in 0..count {
                        emit(col + i, Some(color));
                    }
                    col += count;
                }
                0x80..=0xBF => {
                    let count = (tag - 0x80) as usize + 1;
                    let byte_len = count.checked_mul(2).ok_or(RleError::Truncated)?;
                    let raw = row.get(cursor..cursor + byte_len).ok_or(RleError::Truncated)?;
                    cursor += byte_len;
                    if col + count > width {
                        return Err(RleError::RowLengthMismatch);
                    }
                    for i in 0..count {
                        let color = Rgb565(u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]));
                        emit(col + i, Some(color));
                    }
                    col += count;
                }
                0xC0..=0xFF => {
                    let count = (tag - 0xC0) as usize + 65;
                    let raw = row.get(cursor..cursor + 2).ok_or(RleError::Truncated)?;
                    cursor += 2;
                    let color = Rgb565(u16::from_le_bytes([raw[0], raw[1]]));
                    if col + count > width {
                        return Err(RleError::RowLengthMismatch);
                    }
                    for i in 0..count {
                        emit(col + i, Some(color));
                    }
                    col += count;
                }
            }
        }

        if col != width {
            return Err(RleError::RowLengthMismatch);
        }
        Ok(())
    }
}

/// Encodes an RGB565 image (optionally with per-pixel transparency) into a
/// caller-provided byte buffer without heap allocation.
///
/// `pixels` must have length `width * height`. When `format` is
/// [`RleFormat::Rgb565Transparent`], `transparent_mask` must also have length
/// `width * height` (`true` = transparent pixel).
pub fn encode_rgb565(
    width: u16,
    height: u16,
    format: RleFormat,
    pixels: &[Rgb565],
    transparent_mask: Option<&[bool]>,
    out: &mut [u8],
) -> Result<usize, RleError> {
    if width == 0 || height == 0 {
        return Err(RleError::InvalidDimensions);
    }
    let total = (width as usize)
        .checked_mul(height as usize)
        .ok_or(RleError::InvalidDimensions)?;
    if pixels.len() != total {
        return Err(RleError::RowLengthMismatch);
    }
    let mask = match format {
        RleFormat::Rgb565 => None,
        RleFormat::Rgb565Transparent => {
            let m = transparent_mask.ok_or(RleError::RowLengthMismatch)?;
            if m.len() != total {
                return Err(RleError::RowLengthMismatch);
            }
            Some(m)
        }
    };

    let index_bytes = (height as usize + 1) * 4;
    let payload_offset = HEADER_LEN + index_bytes;
    if out.len() < payload_offset {
        return Err(RleError::BufferTooSmall);
    }

    out[0..4].copy_from_slice(MAGIC);
    out[4] = VERSION;
    out[5] = format as u8;
    out[6..8].copy_from_slice(&0u16.to_le_bytes());
    out[8..10].copy_from_slice(&width.to_le_bytes());
    out[10..12].copy_from_slice(&height.to_le_bytes());

    let mut pos = payload_offset;
    for y in 0..height as usize {
        let rel = (pos - payload_offset) as u32;
        let idx_pos = HEADER_LEN + y * 4;
        out[idx_pos..idx_pos + 4].copy_from_slice(&rel.to_le_bytes());

        let row_start = y * width as usize;
        let row_pixels = &pixels[row_start..row_start + width as usize];
        let row_mask = mask.map(|m| &m[row_start..row_start + width as usize]);

        let mut x = 0usize;
        while x < width as usize {
            if let Some(m) = row_mask
                && m[x]
            {
                let mut run = 1usize;
                while x + run < width as usize && run < 64 && m[x + run] {
                    run += 1;
                }
                if pos >= out.len() {
                    return Err(RleError::BufferTooSmall);
                }
                out[pos] = (run - 1) as u8;
                pos += 1;
                x += run;
                continue;
            }

            let color = row_pixels[x];
            let mut run = 1usize;
            while x + run < width as usize && run < 128 {
                if let Some(m) = row_mask
                    && m[x + run]
                {
                    break;
                }
                if row_pixels[x + run] != color {
                    break;
                }
                run += 1;
            }

            if run >= 2 {
                if pos + 3 > out.len() {
                    return Err(RleError::BufferTooSmall);
                }
                if run <= 64 {
                    out[pos] = 0x40 + (run - 1) as u8;
                } else {
                    out[pos] = 0xC0 + (run - 65) as u8;
                }
                out[pos + 1..pos + 3].copy_from_slice(&color.0.to_le_bytes());
                pos += 3;
                x += run;
            } else {
                // Collect literal run up to 64 pixels until a repeat or transparent pixel.
                let lit_start = x;
                x += 1;
                while x < width as usize && (x - lit_start) < 64 {
                    if let Some(m) = row_mask
                        && m[x]
                    {
                        break;
                    }
                    if x + 1 < width as usize
                        && row_mask.map(|m| !m[x + 1]).unwrap_or(true)
                        && row_pixels[x] == row_pixels[x + 1]
                    {
                        break;
                    }
                    x += 1;
                }
                let lit_len = x - lit_start;
                let need = 1 + lit_len * 2;
                if pos + need > out.len() {
                    return Err(RleError::BufferTooSmall);
                }
                out[pos] = 0x80 + (lit_len - 1) as u8;
                pos += 1;
                for p in &row_pixels[lit_start..x] {
                    out[pos..pos + 2].copy_from_slice(&p.0.to_le_bytes());
                    pos += 2;
                }
            }
        }
    }

    let final_rel = (pos - payload_offset) as u32;
    let final_idx_pos = HEADER_LEN + height as usize * 4;
    out[final_idx_pos..final_idx_pos + 4].copy_from_slice(&final_rel.to_le_bytes());

    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::StripBuffer;
    use crate::IRect;

    #[test]
    fn round_trip_solid_noise_and_transparent() {
        const W: usize = 32;
        const H: usize = 16;
        let raw_bytes = W * H * 2;
        let mut buf = [0u8; 4096];

        // 1. Solid image
        let solid = [Rgb565(0x1234); W * H];
        let solid_len = encode_rgb565(W as u16, H as u16, RleFormat::Rgb565, &solid, None, &mut buf).unwrap();
        let solid_img = RleImage::parse(&buf[..solid_len]).unwrap();
        let mut row_out = [Rgb565(0); W];
        for y in 0..H {
            solid_img.decode_row_into_slice(y as u16, 0, &mut row_out).unwrap();
            assert!(row_out.iter().all(|&p| p == Rgb565(0x1234)));
        }
        assert!(solid_len < raw_bytes / 4, "solid_len={solid_len}, raw={raw_bytes}");

        // 2. Noise image (no repeating neighbors)
        let mut noise = [Rgb565(0); W * H];
        for (i, p) in noise.iter_mut().enumerate() {
            *p = Rgb565(((i * 7919) & 0xFFFF) as u16);
        }
        let noise_len = encode_rgb565(W as u16, H as u16, RleFormat::Rgb565, &noise, None, &mut buf).unwrap();
        let noise_img = RleImage::parse(&buf[..noise_len]).unwrap();
        for y in 0..H {
            noise_img.decode_row_into_slice(y as u16, 0, &mut row_out).unwrap();
            assert_eq!(&row_out[..], &noise[y * W..(y + 1) * W]);
        }
        // Noise should still decode accurately (with modest header/index overhead)
        assert!(noise_len > raw_bytes);

        // 3. Transparent image
        let mut mask = [true; W * H];
        let mut pixels = [Rgb565(0); W * H];
        for y in 4..12 {
            for x in 8..24 {
                mask[y * W + x] = false;
                pixels[y * W + x] = Rgb565(0xF800);
            }
        }
        let trans_len = encode_rgb565(
            W as u16,
            H as u16,
            RleFormat::Rgb565Transparent,
            &pixels,
            Some(&mask),
            &mut buf,
        )
        .unwrap();
        let trans_img = RleImage::parse(&buf[..trans_len]).unwrap();
        assert!(trans_len < raw_bytes / 4, "trans_len={trans_len}, raw={raw_bytes}");

        let mut dst = [Rgb565(0x07E0); W];
        let stats = trans_img.decode_row_into_slice(6, 0, &mut dst).unwrap();
        assert_eq!(stats.pixels_written, 16);
        assert_eq!(stats.pixels_skipped, 16);
        assert_eq!(dst[0], Rgb565(0x07E0));
        assert_eq!(dst[8], Rgb565(0xF800));
    }

    #[test]
    fn partial_strip_blit_only_visits_intersecting_rows() {
        const W: usize = 16;
        const H: usize = 16;
        let mut pixels = [Rgb565(0); W * H];
        for y in 0..H {
            for x in 0..W {
                pixels[y * W + x] = Rgb565(((y << 8) | x) as u16);
            }
        }
        let mut buf = [0u8; 2048];
        let len = encode_rgb565(W as u16, H as u16, RleFormat::Rgb565, &pixels, None, &mut buf).unwrap();
        let img = RleImage::parse(&buf[..len]).unwrap();

        let mut storage = [Rgb565(0); W * 4];
        let mut strip = StripBuffer::new(IRect::new(0, 5, W as i32, 4), &mut storage).unwrap();
        let stats = img.blit_to_canvas(&mut strip, 0, 0).unwrap();

        assert_eq!(stats.rows_decoded, 4);
        assert_eq!(stats.pixels_written, W * 4);
        assert_eq!(strip.pixels()[3], Rgb565::from_color(Rgb565((5 << 8) | 3).to_color()));
        assert_eq!(strip.pixels()[3 * W + 12], Rgb565::from_color(Rgb565((8 << 8) | 12).to_color()));
    }

    #[test]
    fn truncated_and_out_of_bounds_return_errors() {
        assert_eq!(RleImage::parse(&[0u8; 4]).unwrap_err(), RleError::Truncated);
        let mut bad_magic = [0u8; 16];
        bad_magic[0..4].copy_from_slice(b"XXXX");
        assert_eq!(RleImage::parse(&bad_magic).unwrap_err(), RleError::BadMagic);

        let pixels = [Rgb565(0x1111); 8];
        let mut buf = [0u8; 128];
        let len = encode_rgb565(4, 2, RleFormat::Rgb565, &pixels, None, &mut buf).unwrap();
        let img = RleImage::parse(&buf[..len]).unwrap();
        assert_eq!(img.row_slice(2).unwrap_err(), RleError::RowOutOfBounds);

        // Truncate inside payload
        let trunc = RleImage::parse(&buf[..len - 1]).unwrap();
        assert_eq!(trunc.row_slice(1).unwrap_err(), RleError::InvalidRowIndex);

        // Corrupt opcode in opaque image (transparent skip tag 0x00)
        let mut corrupt = buf;
        let payload_start = HEADER_LEN + 3 * 4;
        corrupt[payload_start] = 0x00;
        let corrupt_img = RleImage::parse(&corrupt[..len]).unwrap();
        let mut row = [Rgb565(0); 4];
        assert_eq!(
            corrupt_img.decode_row_into_slice(0, 0, &mut row).unwrap_err(),
            RleError::InvalidOpcode(0x00)
        );
    }
}
