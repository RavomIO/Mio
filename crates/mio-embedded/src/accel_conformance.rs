//! Reusable, `#![no_std]`, zero-heap conformance test suite for [`HwAccel2d`] implementations.
//!
//! Compares any third-party [`HwAccel2d`] backend against [`ChromArt2dSim`] using fixed-seed
//! pseudo-random inputs, multiple buffer strides, and sentinel pixels to catch both pixel
//! mismatches and out-of-bounds writes outside the target rectangle.

use crate::IRect;
use crate::accel::{ChromArt2dSim, HwAccel2d};
use crate::pixel::{Color, Pixel};

const MAX_STRIDE: usize = 24;
const MAX_ROWS: usize = 16;
const TAIL_SENTINEL: usize = 16;
const BUF_LEN: usize = MAX_STRIDE * MAX_ROWS + TAIL_SENTINEL;
const SRC_LEN: usize = 16 * 16;
const MASK_LEN: usize = 16 * 16;

/// Hardware 2D operation being verified by the conformance suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelOp {
    FillRect,
    CopyBlit,
    BlendAlphaMask4,
    BlendAlphaMask8,
}

/// Details of the first mismatch or out-of-bounds write detected by [`run_hw_accel_conformance`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelConformanceFailure<P: Pixel> {
    /// Operation that failed.
    pub op: AccelOp,
    /// Zero-based test case index within the suite.
    pub case_index: usize,
    /// Row stride (in pixels) of the destination buffer.
    pub stride: usize,
    /// Column coordinate (`0..stride`) of the first differing pixel, or linear tail offset.
    pub x: usize,
    /// Row coordinate (`0..rows`) of the first differing pixel, or `rows` for tail sentinel.
    pub y: usize,
    /// Expected pixel value from the software reference backend.
    pub expected: P,
    /// Actual pixel value produced by the backend under test.
    pub actual: P,
    /// `true` when the backend modified a pixel outside the operation's target/clip rectangle.
    pub out_of_bounds_write: bool,
}

/// Summary returned when a backend passes every conformance check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AccelConformanceReport {
    /// Number of test cases executed.
    pub cases_run: usize,
    /// Deterministic PRNG seed used for the run.
    pub seed: u64,
}

#[derive(Clone, Copy)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn next_color(&mut self) -> Color {
        let v = self.next_u64();
        Color::rgb((v & 0xff) as u8, ((v >> 8) & 0xff) as u8, ((v >> 16) & 0xff) as u8)
    }
}

fn check_buffers<P: Pixel>(
    op: AccelOp,
    case_index: usize,
    stride: usize,
    rows: usize,
    allowed_rect: IRect,
    expected_buf: &[P],
    actual_buf: &[P],
) -> Result<(), AccelConformanceFailure<P>> {
    let active_len = stride * rows;
    for y in 0..rows {
        for x in 0..stride {
            let idx = y * stride + x;
            let expected = expected_buf[idx];
            let actual = actual_buf[idx];
            if actual != expected {
                let inside = x as i32 >= allowed_rect.x0
                    && x as i32 <= allowed_rect.x1.saturating_sub(1)
                    && y as i32 >= allowed_rect.y0
                    && y as i32 <= allowed_rect.y1.saturating_sub(1);
                return Err(AccelConformanceFailure {
                    op,
                    case_index,
                    stride,
                    x,
                    y,
                    expected,
                    actual,
                    out_of_bounds_write: !inside,
                });
            }
        }
    }
    for (i, (&expected, &actual)) in expected_buf[active_len..active_len + TAIL_SENTINEL]
        .iter()
        .zip(actual_buf[active_len..active_len + TAIL_SENTINEL].iter())
        .enumerate()
    {
        if actual != expected {
            return Err(AccelConformanceFailure {
                op,
                case_index,
                stride,
                x: i,
                y: rows,
                expected,
                actual,
                out_of_bounds_write: true,
            });
        }
    }
    Ok(())
}

/// Runs the reusable conformance suite against `accel` using deterministic `seed`.
///
/// If an operation returns `false` (declining acceleration / requesting CPU fallback), it is
/// treated as valid and skipped for pixel comparison. Whenever an operation returns `true`, its
/// output buffer (including surrounding sentinel pixels) is compared bit-for-bit against
/// [`ChromArt2dSim`].
pub fn run_hw_accel_conformance<P, A>(
    accel: &mut A,
    seed: u64,
) -> Result<AccelConformanceReport, AccelConformanceFailure<P>>
where
    P: Pixel,
    A: HwAccel2d<P>,
{
    let mut rng = SplitMix64(seed);
    let mut ref_accel = ChromArt2dSim::new(0);
    let sentinel = P::from_color(Color::rgb(0xff, 0x00, 0xff));
    let mut ref_buf = [sentinel; BUF_LEN];
    let mut hw_buf = [sentinel; BUF_LEN];
    let mut src_buf = [sentinel; SRC_LEN];
    let mut mask_buf = [0u8; MASK_LEN];

    let strides: [usize; 3] = [12, 16, 20];
    let rows_list: [usize; 3] = [8, 12, 14];
    let mut case_index = 0usize;

    // 1. FillRect across multiple strides and coordinates.
    for (si, &stride) in strides.iter().enumerate() {
        let rows = rows_list[si];
        let active_len = stride * rows;
        let total_len = active_len + TAIL_SENTINEL;
        for _ in 0..3 {
            let x0 = rng.next_usize(stride.saturating_sub(2)) as i32;
            let y0 = rng.next_usize(rows.saturating_sub(2)) as i32;
            let w = (1 + rng.next_usize((stride as i32 - x0 - 1).max(1) as usize)) as i32;
            let h = (1 + rng.next_usize((rows as i32 - y0 - 1).max(1) as usize)) as i32;
            let rect = IRect::new(x0, y0, w, h);
            let color = rng.next_color();

            ref_buf[..total_len].fill(sentinel);
            hw_buf[..total_len].fill(sentinel);

            let _ = ref_accel.hw_fill_rect(&mut ref_buf[..total_len], stride, rect, color);
            if accel.hw_fill_rect(&mut hw_buf[..total_len], stride, rect, color) {
                check_buffers(
                    AccelOp::FillRect,
                    case_index,
                    stride,
                    rows,
                    rect,
                    &ref_buf[..total_len],
                    &hw_buf[..total_len],
                )?;
            }
            case_index += 1;
        }
    }

    // 2. CopyBlit with non-trivial source stride and sub-rect.
    for p in src_buf.iter_mut() {
        *p = P::from_color(rng.next_color());
    }
    for (si, &stride) in strides.iter().enumerate() {
        let rows = rows_list[si];
        let active_len = stride * rows;
        let total_len = active_len + TAIL_SENTINEL;
        let src_stride = 12usize;
        for _ in 0..2 {
            let sx = rng.next_usize(4) as i32;
            let sy = rng.next_usize(4) as i32;
            let w = (2 + rng.next_usize(5)) as i32;
            let h = (2 + rng.next_usize(4)) as i32;
            let dx = rng.next_usize(stride.saturating_sub(w as usize + 1).max(1)) as i32;
            let dy = rng.next_usize(rows.saturating_sub(h as usize + 1).max(1)) as i32;
            let src_rect = IRect::new(sx, sy, w, h);
            let allowed = IRect::new(dx, dy, w, h);

            ref_buf[..total_len].fill(sentinel);
            hw_buf[..total_len].fill(sentinel);

            let _ = ref_accel.hw_copy_blit(
                &mut ref_buf[..total_len],
                stride,
                (dx, dy),
                &src_buf,
                src_stride,
                src_rect,
            );
            if accel.hw_copy_blit(
                &mut hw_buf[..total_len],
                stride,
                (dx, dy),
                &src_buf,
                src_stride,
                src_rect,
            ) {
                check_buffers(
                    AccelOp::CopyBlit,
                    case_index,
                    stride,
                    rows,
                    allowed,
                    &ref_buf[..total_len],
                    &hw_buf[..total_len],
                )?;
            }
            case_index += 1;
        }
    }

    // 3. Alpha mask blend (4-bpp and 8-bpp) with clipping.
    for b in mask_buf.iter_mut() {
        *b = (rng.next_u64() & 0xff) as u8;
    }
    for &bpp in &[4u8, 8u8] {
        let op = if bpp == 4 {
            AccelOp::BlendAlphaMask4
        } else {
            AccelOp::BlendAlphaMask8
        };
        for (si, &stride) in strides.iter().enumerate() {
            let rows = rows_list[si];
            let active_len = stride * rows;
            let total_len = active_len + TAIL_SENTINEL;
            let width = 6usize;
            let height = 5usize;
            let local_pos = (
                rng.next_usize(stride.saturating_sub(width + 1).max(1)) as i32,
                rng.next_usize(rows.saturating_sub(height + 1).max(1)) as i32,
            );
            let clip_local = IRect::new(
                local_pos.0 + 1,
                local_pos.1,
                (width as i32) - 1,
                (height as i32) - 1,
            );
            let allowed = IRect::new(local_pos.0, local_pos.1, width as i32, height as i32)
                .intersect(clip_local);
            let fg = rng.next_color();

            ref_buf[..total_len].fill(sentinel);
            hw_buf[..total_len].fill(sentinel);

            let _ = ref_accel.hw_blend_alpha_mask(
                &mut ref_buf[..total_len],
                stride,
                clip_local,
                local_pos,
                width,
                height,
                bpp,
                &mask_buf,
                fg,
            );
            if accel.hw_blend_alpha_mask(
                &mut hw_buf[..total_len],
                stride,
                clip_local,
                local_pos,
                width,
                height,
                bpp,
                &mask_buf,
                fg,
            ) {
                check_buffers(
                    op,
                    case_index,
                    stride,
                    rows,
                    allowed,
                    &ref_buf[..total_len],
                    &hw_buf[..total_len],
                )?;
            }
            case_index += 1;
        }
    }

    Ok(AccelConformanceReport { cases_run: case_index, seed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{Rgb565, Xrgb8888};

    struct ShiftedColumnAccel;

    impl<P: Pixel> HwAccel2d<P> for ShiftedColumnAccel {
        fn hw_fill_rect(
            &mut self,
            dst: &mut [P],
            stride: usize,
            local_rect: IRect,
            color: Color,
        ) -> bool {
            let px = P::from_color(color);
            for y in (local_rect.y0 as usize)..(local_rect.y1 as usize) {
                let off = y * stride;
                for x in (local_rect.x0 as usize)..(local_rect.x1 as usize) {
                    dst[off + x + 1] = px;
                }
            }
            true
        }
    }

    struct OobWriteAccel;

    impl<P: Pixel> HwAccel2d<P> for OobWriteAccel {
        fn hw_fill_rect(
            &mut self,
            dst: &mut [P],
            stride: usize,
            local_rect: IRect,
            color: Color,
        ) -> bool {
            let mut sim = ChromArt2dSim::new(0);
            let _ = sim.hw_fill_rect(dst, stride, local_rect, color);
            if let Some(last) = dst.last_mut() {
                *last = P::from_color(Color::rgb(0x12, 0x34, 0x56));
            }
            true
        }
    }

    #[test]
    fn chrom_art_sim_passes_conformance() {
        let mut sim = ChromArt2dSim::new(0);
        let r565: AccelConformanceReport =
            run_hw_accel_conformance::<Rgb565, _>(&mut sim, 0x2026_0089).unwrap();
        assert_eq!(r565.seed, 0x2026_0089);
        assert!(r565.cases_run > 0);

        let r888: AccelConformanceReport =
            run_hw_accel_conformance::<Xrgb8888, _>(&mut sim, 0x2026_0089).unwrap();
        assert_eq!(r888.cases_run, r565.cases_run);
    }

    #[test]
    fn shifted_column_backend_fails_with_details() {
        let mut bad = ShiftedColumnAccel;
        let err = run_hw_accel_conformance::<Rgb565, _>(&mut bad, 0x2026_0089).unwrap_err();
        assert_eq!(err.op, AccelOp::FillRect);
        assert_eq!(err.stride, 12);
        assert_ne!(err.expected, err.actual);
    }

    #[test]
    fn oob_write_backend_is_detected() {
        let mut oob = OobWriteAccel;
        let err = run_hw_accel_conformance::<Rgb565, _>(&mut oob, 0x2026_0089).unwrap_err();
        assert_eq!(err.op, AccelOp::FillRect);
        assert!(err.out_of_bounds_write);
    }
}
