//! Hardware 2D GPU / Blitter acceleration (`STM32 DMA2D`, `ESP32-P4 PPA`, `NXP PXP/VGLite`)
//! and asynchronous SPI/LCD DMA ping-pong double-strip pipeline.
//!
//! Zero heap allocation (`#![no_std]`):
//! - [`HwAccel2d`] offloads `fill_rect` (`R2M`), rectangular `copy_blit` (`M2M`), and `4-bpp`/`8-bpp`
//!   anti-aliased CJK glyph blending (`DMA2D CM_A4` / `CM_A8` `M2M_BLEND`) with automatic CPU fallback.
//! - [`AsyncDisplaySink`] + [`render_strips_dma_ping_pong`] overlap CPU rendering of strip `N + 1`
//!   in buffer B while DMA shifts out strip `N` from buffer A (`T_frame = max(T_cpu, T_dma)`).

use crate::IRect;
use crate::damage::{DamageList, StripIter};
use crate::pixel::{Color, Pixel};
use crate::render::FrameStats;
use crate::surface::{Canvas, StripBuffer, unpack_alpha_sample};

/// Hardware offload counters collected during a render pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AccelStats {
    /// Rectangular fills executed by the 2D hardware blitter (`DMA2D R2M`).
    pub hw_fills: u32,
    /// Rectangular pixel copies executed by the 2D hardware blitter (`DMA2D M2M`).
    pub hw_blits: u32,
    /// Anti-aliased (`A4` / `A8`) glyph or mask blends executed by hardware (`DMA2D M2M_BLEND`).
    pub hw_alpha_blends: u32,
    /// Operations handled by the transparent CPU fallback path.
    pub cpu_fallbacks: u32,
}

impl AccelStats {
    #[inline]
    pub fn accumulate(&mut self, other: Self) {
        self.hw_fills += other.hw_fills;
        self.hw_blits += other.hw_blits;
        self.hw_alpha_blends += other.hw_alpha_blends;
        self.cpu_fallbacks += other.cpu_fallbacks;
    }
}

#[inline]
const fn is_aligned(value: usize, align: u16) -> bool {
    let a = if align <= 1 { 1 } else { align as usize };
    value.is_multiple_of(a)
}

/// Hardware backend capability descriptor used to filter unsupported draw parameters
/// before invoking [`HwAccel2d`], routing them straight to the software fallback path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HwAccelCaps {
    /// Whether rectangular fills (`R2M`) are supported.
    pub supports_fill: bool,
    /// Whether rectangular pixel copies (`M2M`) are supported.
    pub supports_blit: bool,
    /// Whether `4-bpp` (`CM_A4`) alpha mask blending is supported.
    pub supports_a4_mask: bool,
    /// Whether `8-bpp` (`CM_A8`) alpha mask blending is supported.
    pub supports_a8_mask: bool,
    /// Whether `4-bpp` (`CM_A4`) masks must have an even pixel width.
    pub require_even_a4_width: bool,
    /// Required horizontal start alignment in pixels (`0` or `1` means unaligned).
    pub x_align: u16,
    /// Required row stride alignment in pixels (`0` or `1` means unaligned).
    pub stride_align: u16,
    /// Maximum supported operation width in pixels.
    pub max_width: u16,
    /// Maximum supported operation height in pixels.
    pub max_height: u16,
    /// Whether alpha masks that extend outside `clip_local` are supported.
    pub supports_clipped_mask: bool,
    /// Minimum rectangle area (in pixels) eligible for hardware fill/blit.
    pub min_hw_area: i32,
}

impl HwAccelCaps {
    /// Unrestricted capability descriptor (accepts all valid operations and formats).
    pub const fn unrestricted() -> Self {
        Self {
            supports_fill: true,
            supports_blit: true,
            supports_a4_mask: true,
            supports_a8_mask: true,
            require_even_a4_width: false,
            x_align: 1,
            stride_align: 1,
            max_width: u16::MAX,
            max_height: u16::MAX,
            supports_clipped_mask: true,
            min_hw_area: 0,
        }
    }

    /// Returns `true` if a fill of `local_rect` into a buffer with `dst_stride` is supported.
    #[inline]
    pub const fn can_fill(&self, dst_stride: usize, local_rect: IRect) -> bool {
        if !self.supports_fill || local_rect.is_empty() || local_rect.x0 < 0 || local_rect.y0 < 0 {
            return false;
        }
        let w = local_rect.width();
        let h = local_rect.height();
        w <= self.max_width as i32
            && h <= self.max_height as i32
            && w.saturating_mul(h) >= self.min_hw_area
            && is_aligned(dst_stride, self.stride_align)
            && is_aligned(local_rect.x0 as usize, self.x_align)
    }

    /// Returns `true` if copying `src_rect` from `src_stride` to `dst_pos` in `dst_stride` is supported.
    #[inline]
    pub const fn can_blit(
        &self,
        dst_stride: usize,
        dst_pos: (i32, i32),
        src_stride: usize,
        src_rect: IRect,
    ) -> bool {
        if !self.supports_blit
            || src_rect.is_empty()
            || dst_pos.0 < 0
            || dst_pos.1 < 0
            || src_rect.x0 < 0
            || src_rect.y0 < 0
        {
            return false;
        }
        let w = src_rect.width();
        let h = src_rect.height();
        w <= self.max_width as i32
            && h <= self.max_height as i32
            && w.saturating_mul(h) >= self.min_hw_area
            && is_aligned(dst_stride, self.stride_align)
            && is_aligned(src_stride, self.stride_align)
            && is_aligned(dst_pos.0 as usize, self.x_align)
            && is_aligned(src_rect.x0 as usize, self.x_align)
    }

    /// Returns `true` if blending a `bpp`-bit alpha mask of `(width, height)` at `local_pos`
    /// clipped to `clip_local` into a buffer with `dst_stride` is supported.
    #[inline]
    pub const fn can_blend_alpha_mask(
        &self,
        dst_stride: usize,
        clip_local: IRect,
        local_pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
    ) -> bool {
        let fmt_ok = (bpp == 4 && self.supports_a4_mask) || (bpp == 8 && self.supports_a8_mask);
        if !fmt_ok || width == 0 || height == 0 {
            return false;
        }
        if width > self.max_width as usize || height > self.max_height as usize {
            return false;
        }
        if bpp == 4 && self.require_even_a4_width && (width & 1) != 0 {
            return false;
        }
        if !is_aligned(dst_stride, self.stride_align) {
            return false;
        }
        if local_pos.0 < 0 {
            if self.x_align > 1 || !self.supports_clipped_mask {
                return false;
            }
        } else if !is_aligned(local_pos.0 as usize, self.x_align) {
            return false;
        }
        if !self.supports_clipped_mask {
            let x1 = (local_pos.0 as i64).saturating_add(width as i64);
            let y1 = (local_pos.1 as i64).saturating_add(height as i64);
            if local_pos.0 < clip_local.x0
                || local_pos.1 < clip_local.y0
                || x1 > clip_local.x1 as i64
                || y1 > clip_local.y1 as i64
            {
                return false;
            }
        }
        true
    }
}

impl Default for HwAccelCaps {
    #[inline]
    fn default() -> Self {
        Self::unrestricted()
    }
}

/// Hardware 2D graphics accelerator interface (STM32 Chrom-ART `DMA2D`, NXP `PXP`, ESP32-P4 `PPA`).
///
/// Each method returns `true` if the hardware engine completed the operation, or `false` to
/// transparently fall back to the CPU implementation on [`StripBuffer`].
pub trait HwAccel2d<P: Pixel> {
    /// Declares backend capability limits so unsupported draw parameters are routed directly
    /// to the software fallback path without calling the hardware methods.
    fn caps(&self) -> HwAccelCaps {
        HwAccelCaps::unrestricted()
    }

    /// Fills `local_rect` (in buffer-local coordinates `[0..stride) × [0..rows)`) with `color`.
    fn hw_fill_rect(
        &mut self,
        dst: &mut [P],
        stride: usize,
        local_rect: IRect,
        color: Color,
    ) -> bool;

    /// Copies `src_rect` from `src` (`src_stride`) to `dst_pos` in `dst` (`dst_stride`).
    fn hw_copy_blit(
        &mut self,
        _dst: &mut [P],
        _dst_stride: usize,
        _dst_pos: (i32, i32),
        _src: &[P],
        _src_stride: usize,
        _src_rect: IRect,
    ) -> bool {
        false
    }

    /// Blends a `4-bpp` (`CM_A4`) or `8-bpp` (`CM_A8`) alpha mask of `fg` onto `dst`.
    ///
    /// `clip_local` is the buffer-local clip rectangle; `local_pos` is the mask's top-left corner
    /// relative to the strip buffer origin `(strip.x0, strip.y0)`.
    #[allow(clippy::too_many_arguments)]
    fn hw_blend_alpha_mask(
        &mut self,
        _dst: &mut [P],
        _dst_stride: usize,
        _clip_local: IRect,
        _local_pos: (i32, i32),
        _width: usize,
        _height: usize,
        _bpp: u8,
        _packed: &[u8],
        _fg: Color,
    ) -> bool {
        false
    }
}

/// Strip canvas backed by a caller-owned `&mut [P]` slice AND a hardware 2D accelerator `A`.
pub struct AcceleratedStripBuffer<'a, P: Pixel, A: HwAccel2d<P>> {
    strip: StripBuffer<'a, P>,
    accel: &'a mut A,
    stats: AccelStats,
}

impl<'a, P: Pixel, A: HwAccel2d<P>> AcceleratedStripBuffer<'a, P, A> {
    /// Binds `rect` to `buf` with hardware 2D accelerator `accel`.
    pub fn new(rect: IRect, buf: &'a mut [P], accel: &'a mut A) -> Option<Self> {
        let strip = StripBuffer::new(rect, buf)?;
        Some(Self {
            strip,
            accel,
            stats: AccelStats::default(),
        })
    }

    #[inline]
    pub fn rect(&self) -> IRect {
        self.strip.rect()
    }

    #[inline]
    pub fn pixels(&self) -> &[P] {
        self.strip.pixels()
    }

    #[inline]
    pub const fn stats(&self) -> AccelStats {
        self.stats
    }

    /// Blits a source sprite/tile (`src`, `src_stride`) onto `dst_screen_pos`, using `DMA2D M2M`
    /// when accepted by [`HwAccel2d::hw_copy_blit`] and CPU fallback otherwise.
    pub fn blit_pixels(&mut self, dst_screen_pos: (i32, i32), src: &[P], src_w: i32, src_h: i32) {
        let dst_rect = IRect::new(dst_screen_pos.0, dst_screen_pos.1, src_w, src_h);
        let strip_r = self.strip.rect();
        let clipped = dst_rect.intersect(strip_r);
        if clipped.is_empty() {
            return;
        }
        let src_sub = IRect::new(
            clipped.x0 - dst_screen_pos.0,
            clipped.y0 - dst_screen_pos.1,
            clipped.width(),
            clipped.height(),
        );
        let local_dst = (clipped.x0 - strip_r.x0, clipped.y0 - strip_r.y0);
        let dst_stride = strip_r.width() as usize;
        if self
            .accel
            .caps()
            .can_blit(dst_stride, local_dst, src_w as usize, src_sub)
            && self.accel.hw_copy_blit(
                self.strip.pixels_mut(),
                dst_stride,
                local_dst,
                src,
                src_w as usize,
                src_sub,
            )
        {
            self.stats.hw_blits += 1;
        } else {
            self.stats.cpu_fallbacks += 1;
            let dst_slice = self.strip.pixels_mut();
            for row in 0..(clipped.height() as usize) {
                let s_off = (src_sub.y0 as usize + row) * (src_w as usize) + (src_sub.x0 as usize);
                let d_off = (local_dst.1 as usize + row) * dst_stride + (local_dst.0 as usize);
                let w = clipped.width() as usize;
                dst_slice[d_off..d_off + w].copy_from_slice(&src[s_off..s_off + w]);
            }
        }
    }
}

impl<P: Pixel, A: HwAccel2d<P>> Canvas for AcceleratedStripBuffer<'_, P, A> {
    #[inline]
    fn clip_rect(&self) -> IRect {
        self.strip.clip_rect()
    }

    fn clear(&mut self, color: Color) {
        let r = self.strip.rect();
        let local = IRect::new(0, 0, r.width(), r.height());
        let stride = r.width() as usize;
        if self.accel.caps().can_fill(stride, local)
            && self
                .accel
                .hw_fill_rect(self.strip.pixels_mut(), stride, local, color)
        {
            self.stats.hw_fills += 1;
        } else {
            self.stats.cpu_fallbacks += 1;
            self.strip.clear(color);
        }
    }

    #[inline]
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        self.strip.set_pixel(x, y, color);
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
        self.strip.blend_pixel(x, y, fg, alpha);
    }

    fn fill_rect(&mut self, rect: IRect, color: Color) {
        let sr = self.strip.rect();
        let clipped = rect.intersect(sr);
        if clipped.is_empty() {
            return;
        }
        let local = IRect::new(
            clipped.x0 - sr.x0,
            clipped.y0 - sr.y0,
            clipped.width(),
            clipped.height(),
        );
        let stride = sr.width() as usize;
        if self.accel.caps().can_fill(stride, local)
            && self
                .accel
                .hw_fill_rect(self.strip.pixels_mut(), stride, local, color)
        {
            self.stats.hw_fills += 1;
        } else {
            self.stats.cpu_fallbacks += 1;
            self.strip.fill_rect(clipped, color);
        }
    }

    fn blend_alpha_mask(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
    ) {
        self.blend_alpha_mask_clipped(pos, width, height, bpp, packed, fg, self.strip.rect());
    }

    fn blend_alpha_mask_clipped(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
        clip: IRect,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let (Ok(w), Ok(h)) = (i32::try_from(width), i32::try_from(height)) else {
            return;
        };
        let sr = self.strip.rect();
        let eff_clip = sr.intersect(clip);
        let target = IRect::new(pos.0, pos.1, w, h).intersect(eff_clip);
        if target.is_empty() {
            return;
        }
        let clip_local = IRect::new(
            eff_clip.x0 - sr.x0,
            eff_clip.y0 - sr.y0,
            eff_clip.width(),
            eff_clip.height(),
        );
        let local_pos = (pos.0 - sr.x0, pos.1 - sr.y0);
        let stride = sr.width() as usize;

        if self.accel.caps().can_blend_alpha_mask(
            stride, clip_local, local_pos, width, height, bpp,
        ) && self.accel.hw_blend_alpha_mask(
            self.strip.pixels_mut(),
            stride,
            clip_local,
            local_pos,
            width,
            height,
            bpp,
            packed,
            fg,
        ) {
            self.stats.hw_alpha_blends += 1;
        } else {
            self.stats.cpu_fallbacks += 1;
            self.strip
                .blend_alpha_mask_clipped(pos, width, height, bpp, packed, fg, eff_clip);
        }
    }
}

/// Reference Chrom-ART `DMA2D` / `PXP` blitter engine supporting `R2M` fill, `M2M` blit, and
/// `CM_A4` (`4-bpp`) / `CM_A8` (`8-bpp`) anti-aliased CJK glyph blending.
///
/// Useful for QEMU bare-metal verification, desktop profiling, and as a register-level template
/// for STM32H7 `DMA2D` (`0x5200_1000`) / ESP32-P4 `PPA`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ChromArt2dSim {
    pub min_hw_area: i32,
}

impl ChromArt2dSim {
    /// Offloads fills/blits with area `>= min_hw_area` pixels (matching real DMA2D setup threshold).
    #[inline]
    pub const fn new(min_hw_area: i32) -> Self {
        Self { min_hw_area }
    }
}

impl<P: Pixel> HwAccel2d<P> for ChromArt2dSim {
    fn caps(&self) -> HwAccelCaps {
        HwAccelCaps {
            min_hw_area: self.min_hw_area,
            ..HwAccelCaps::unrestricted()
        }
    }

    fn hw_fill_rect(
        &mut self,
        dst: &mut [P],
        stride: usize,
        local_rect: IRect,
        color: Color,
    ) -> bool {
        if local_rect.width() * local_rect.height() < self.min_hw_area {
            return false;
        }
        let px = P::from_color(color);
        let x0 = local_rect.x0 as usize;
        let x1 = local_rect.x1 as usize;
        for y in (local_rect.y0 as usize)..(local_rect.y1 as usize) {
            let off = y * stride;
            dst[off + x0..off + x1].fill(px);
        }
        true
    }

    fn hw_copy_blit(
        &mut self,
        dst: &mut [P],
        dst_stride: usize,
        dst_pos: (i32, i32),
        src: &[P],
        src_stride: usize,
        src_rect: IRect,
    ) -> bool {
        if src_rect.is_empty() {
            return false;
        }
        let w = src_rect.width() as usize;
        for r in 0..(src_rect.height() as usize) {
            let s_off = (src_rect.y0 as usize + r) * src_stride + (src_rect.x0 as usize);
            let d_off = (dst_pos.1 as usize + r) * dst_stride + (dst_pos.0 as usize);
            dst[d_off..d_off + w].copy_from_slice(&src[s_off..s_off + w]);
        }
        true
    }

    fn hw_blend_alpha_mask(
        &mut self,
        dst: &mut [P],
        dst_stride: usize,
        clip_local: IRect,
        local_pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
    ) -> bool {
        if bpp != 4 && bpp != 8 {
            return false;
        }
        let mask_rect = IRect::new(local_pos.0, local_pos.1, width as i32, height as i32);
        let vis = mask_rect.intersect(clip_local);
        if vis.is_empty() {
            return true;
        }
        for ly in vis.y0..vis.y1 {
            let m_row = (ly - local_pos.1) as usize;
            let d_row_off = (ly as usize) * dst_stride;
            for lx in vis.x0..vis.x1 {
                let m_col = (lx - local_pos.0) as usize;
                let a = unpack_alpha_sample(packed, m_row * width + m_col, bpp);
                if a == 255 {
                    dst[d_row_off + lx as usize] = P::from_color(fg);
                } else if a > 0 {
                    let bg = dst[d_row_off + lx as usize].to_color();
                    dst[d_row_off + lx as usize] = P::from_color(Color::blend_over(bg, fg, a));
                }
            }
        }
        true
    }
}

/// Non-blocking DMA display sink for ping-pong double-buffered strip streaming (SPI DMA / QSPI / LCD_CAM).
///
/// Safety / Lifetime contract enforced by [`render_strips_dma_ping_pong`]:
/// The slice passed to [`Self::start_dma`] remains untouched and pinned at its stack address until
/// [`Self::wait_dma_idle`] returns `Ok(())`.
pub trait AsyncDisplaySink<P: Pixel> {
    type Error;

    /// Sets the display controller's address window to `rect` and starts an asynchronous DMA
    /// transfer from `pixels` (`rect.width() * rect.height()` elements), returning immediately
    /// while DMA shifts bytes out in the background.
    fn start_dma(&mut self, rect: IRect, pixels: &[P]) -> Result<(), Self::Error>;

    /// Waits until the previously started DMA transfer completes and releases the SPI/LCD bus.
    fn wait_dma_idle(&mut self) -> Result<(), Self::Error>;
}

/// Extended frame statistics returned by [`render_strips_dma_ping_pong`] and [`render_strips_accelerated_dma`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DmaFrameStats {
    /// Base flush count, pixel count, and byte count.
    pub frame: FrameStats,
    /// Number of strips rendered by the CPU *concurrently* while the previous strip was still
    /// transmitting over DMA (`flushes - 1` whenever `flushes >= 2`).
    pub dma_overlapped_strips: u32,
    /// 2D hardware blitter offload counters.
    pub accel: AccelStats,
}

/// Ping-pong double-strip DMA renderer (`buf_a` + `buf_b`):
///
/// 1. Renders strip `0` into `buf_a` and kicks off `sink.start_dma(strip_0, buf_a)`.
/// 2. **While DMA transmits `buf_a` in parallel**, renders strip `1` into `buf_b`, then awaits
///    `sink.wait_dma_idle()` and immediately kicks off `sink.start_dma(strip_1, buf_b)`.
/// 3. Alternates `buf_a` and `buf_b` across all dirty strips and awaits `wait_dma_idle()` once at the end.
pub fn render_strips_dma_ping_pong<const N: usize, P, S, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    buf_a: &mut [P],
    buf_b: &mut [P],
    sink: &mut S,
    mut draw: F,
) -> Result<DmaFrameStats, S::Error>
where
    P: Pixel,
    S: AsyncDisplaySink<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let mut out = DmaFrameStats::default();
    let pixel_bytes = core::mem::size_of::<P>() as u32;
    let budget = buf_a.len().min(buf_b.len());
    if budget == 0 {
        return Ok(out);
    }

    let mut use_b = false;
    let mut dma_in_flight = false;

    for &dirty in damage.as_slice() {
        for strip in StripIter::by_pixel_budget(dirty, budget) {
            let count = (strip.width() as usize) * (strip.height() as usize);
            // Render into the inactive ping-pong buffer WHILE the other buffer is in DMA flight!
            if use_b {
                if let Some(mut canvas) = StripBuffer::new(strip, &mut buf_b[..count]) {
                    canvas.clear(clear_color);
                    draw(&mut canvas);
                }
                if dma_in_flight {
                    out.dma_overlapped_strips += 1;
                    sink.wait_dma_idle()?;
                }
                sink.start_dma(strip, &buf_b[..count])?;
            } else {
                if let Some(mut canvas) = StripBuffer::new(strip, &mut buf_a[..count]) {
                    canvas.clear(clear_color);
                    draw(&mut canvas);
                }
                if dma_in_flight {
                    out.dma_overlapped_strips += 1;
                    sink.wait_dma_idle()?;
                }
                sink.start_dma(strip, &buf_a[..count])?;
            }

            dma_in_flight = true;
            use_b = !use_b;
            out.frame.flushes += 1;
            out.frame.pixels += count as u32;
            out.frame.bytes += (count as u32) * pixel_bytes;
        }
    }

    if dma_in_flight {
        sink.wait_dma_idle()?;
    }

    Ok(out)
}

/// Combined **Hardware 2D Blitter (`DMA2D`/`PXP`/`PPA`) + Ping-Pong SPI/LCD DMA** pipeline!
///
/// Uses `accel` (`HwAccel2d`) to accelerate `fill_rect`, `blit_pixels`, and `4/8-bpp` anti-aliased
/// CJK glyph blending into `buf_a`/`buf_b` while overlapping SPI/LCD DMA transfers via `sink`.
pub fn render_strips_accelerated_dma<const N: usize, P, A, S, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    buf_a: &mut [P],
    buf_b: &mut [P],
    accel: &mut A,
    sink: &mut S,
    mut draw: F,
) -> Result<DmaFrameStats, S::Error>
where
    P: Pixel,
    A: HwAccel2d<P>,
    S: AsyncDisplaySink<P>,
    F: FnMut(&mut AcceleratedStripBuffer<'_, P, A>),
{
    let mut out = DmaFrameStats::default();
    let pixel_bytes = core::mem::size_of::<P>() as u32;
    let budget = buf_a.len().min(buf_b.len());
    if budget == 0 {
        return Ok(out);
    }

    let mut use_b = false;
    let mut dma_in_flight = false;

    for &dirty in damage.as_slice() {
        for strip in StripIter::by_pixel_budget(dirty, budget) {
            let count = (strip.width() as usize) * (strip.height() as usize);
            if use_b {
                if let Some(mut canvas) =
                    AcceleratedStripBuffer::new(strip, &mut buf_b[..count], accel)
                {
                    canvas.clear(clear_color);
                    draw(&mut canvas);
                    out.accel.accumulate(canvas.stats());
                }
                if dma_in_flight {
                    out.dma_overlapped_strips += 1;
                    sink.wait_dma_idle()?;
                }
                sink.start_dma(strip, &buf_b[..count])?;
            } else {
                if let Some(mut canvas) =
                    AcceleratedStripBuffer::new(strip, &mut buf_a[..count], accel)
                {
                    canvas.clear(clear_color);
                    draw(&mut canvas);
                    out.accel.accumulate(canvas.stats());
                }
                if dma_in_flight {
                    out.dma_overlapped_strips += 1;
                    sink.wait_dma_idle()?;
                }
                sink.start_dma(strip, &buf_a[..count])?;
            }

            dma_in_flight = true;
            use_b = !use_b;
            out.frame.flushes += 1;
            out.frame.pixels += count as u32;
            out.frame.bytes += (count as u32) * pixel_bytes;
        }
    }

    if dma_in_flight {
        sink.wait_dma_idle()?;
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgb565;
    use crate::surface::ClippedCanvas;

    #[test]
    fn accelerated_strip_buffer_forwards_clipped_alpha_mask() {
        let mask_4bpp = [0x0f, 0x8c, 0xf4, 0x3a, 0xe7, 0x51, 0x9b, 0x26, 0xdf, 0x40];
        let mask_1bpp = [0b1011_0101, 0b0110_1010, 0b1100_0011];
        let strip_rect = IRect::new(4, 6, 12, 8);
        let sub_clip = IRect::new(6, 7, 7, 5);
        let fg = Color::rgb(0x40, 0xc0, 0xf0);
        let bg = Rgb565(0x2104);

        // 4-bpp hits HW alpha blend with properly clipped local rect.
        let mut hw_buf = [bg; 96];
        let mut ref_buf = [bg; 96];
        let mut accel = ChromArt2dSim::new(0);
        {
            let mut canvas =
                AcceleratedStripBuffer::new(strip_rect, &mut hw_buf, &mut accel).unwrap();
            {
                let mut clipped = ClippedCanvas::new(&mut canvas, sub_clip);
                clipped.blend_alpha_mask((5, 6), 5, 4, 4, &mask_4bpp, fg);
            }
            assert_eq!(canvas.stats().hw_alpha_blends, 1);
            assert_eq!(canvas.stats().cpu_fallbacks, 0);
        }
        {
            let mut strip = StripBuffer::new(strip_rect, &mut ref_buf).unwrap();
            let mut clipped = ClippedCanvas::new(&mut strip, sub_clip);
            clipped.blend_alpha_mask((5, 6), 5, 4, 4, &mask_4bpp, fg);
        }
        assert_eq!(hw_buf, ref_buf);

        // 1-bpp falls back cleanly to StripBuffer::blend_alpha_mask_clipped and matches bit-for-bit.
        let mut hw_1bpp = [bg; 96];
        let mut ref_1bpp = [bg; 96];
        {
            let mut canvas =
                AcceleratedStripBuffer::new(strip_rect, &mut hw_1bpp, &mut accel).unwrap();
            {
                let mut clipped = ClippedCanvas::new(&mut canvas, sub_clip);
                clipped.blend_alpha_mask((5, 6), 5, 4, 1, &mask_1bpp, fg);
            }
            assert_eq!(canvas.stats().hw_alpha_blends, 0);
            assert_eq!(canvas.stats().cpu_fallbacks, 1);
        }
        {
            let mut strip = StripBuffer::new(strip_rect, &mut ref_1bpp).unwrap();
            let mut clipped = ClippedCanvas::new(&mut strip, sub_clip);
            clipped.blend_alpha_mask((5, 6), 5, 4, 1, &mask_1bpp, fg);
        }
        assert_eq!(hw_1bpp, ref_1bpp);
    }

    struct SpyAccel {
        caps: HwAccelCaps,
        inner: ChromArt2dSim,
        fill_calls: u32,
        blit_calls: u32,
        mask_calls: u32,
    }

    impl SpyAccel {
        fn new(caps: HwAccelCaps) -> Self {
            Self {
                caps,
                inner: ChromArt2dSim::new(0),
                fill_calls: 0,
                blit_calls: 0,
                mask_calls: 0,
            }
        }
    }

    impl<P: Pixel> HwAccel2d<P> for SpyAccel {
        fn caps(&self) -> HwAccelCaps {
            self.caps
        }

        fn hw_fill_rect(
            &mut self,
            dst: &mut [P],
            stride: usize,
            local_rect: IRect,
            color: Color,
        ) -> bool {
            self.fill_calls += 1;
            self.inner.hw_fill_rect(dst, stride, local_rect, color)
        }

        fn hw_copy_blit(
            &mut self,
            dst: &mut [P],
            dst_stride: usize,
            dst_pos: (i32, i32),
            src: &[P],
            src_stride: usize,
            src_rect: IRect,
        ) -> bool {
            self.blit_calls += 1;
            self.inner
                .hw_copy_blit(dst, dst_stride, dst_pos, src, src_stride, src_rect)
        }

        fn hw_blend_alpha_mask(
            &mut self,
            dst: &mut [P],
            dst_stride: usize,
            clip_local: IRect,
            local_pos: (i32, i32),
            width: usize,
            height: usize,
            bpp: u8,
            packed: &[u8],
            fg: Color,
        ) -> bool {
            self.mask_calls += 1;
            self.inner.hw_blend_alpha_mask(
                dst, dst_stride, clip_local, local_pos, width, height, bpp, packed, fg,
            )
        }
    }

    #[test]
    fn caps_filter_unsupported_fill_blit_and_mask_without_calling_hw() {
        let bg = Rgb565(0x1082);
        let fg = Color::rgb(0x80, 0x40, 0xf0);
        let mask_4bpp = [0x0f, 0x8c, 0xf4, 0x3a, 0xe7, 0x51, 0x9b, 0x26, 0xdf, 0x40];
        let src_tile = [Rgb565(0xf800); 16];

        // (name, caps, strip_rect, fill_rect, expect_hw_fill)
        let fill_cases = [
            (
                "legal aligned fill",
                HwAccelCaps {
                    x_align: 4,
                    stride_align: 4,
                    max_width: 8,
                    max_height: 8,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                IRect::new(4, 1, 4, 4),
                true,
            ),
            (
                "unaligned x origin",
                HwAccelCaps {
                    x_align: 4,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                IRect::new(3, 1, 4, 4),
                false,
            ),
            (
                "unaligned stride",
                HwAccelCaps {
                    stride_align: 4,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 10, 8),
                IRect::new(0, 0, 4, 4),
                false,
            ),
            (
                "oversized width",
                HwAccelCaps {
                    max_width: 4,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                IRect::new(0, 0, 6, 4),
                false,
            ),
            (
                "fill disabled",
                HwAccelCaps {
                    supports_fill: false,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                IRect::new(0, 0, 4, 4),
                false,
            ),
        ];

        for (name, caps, strip_r, rect, expect_hw) in fill_cases {
            let len = (strip_r.width() * strip_r.height()) as usize;
            let mut hw_buf = [bg; 128];
            let mut ref_buf = [bg; 128];
            let mut spy = SpyAccel::new(caps);
            {
                let mut canvas =
                    AcceleratedStripBuffer::new(strip_r, &mut hw_buf[..len], &mut spy).unwrap();
                canvas.fill_rect(rect, fg);
                assert_eq!(canvas.stats().hw_fills, u32::from(expect_hw), "{name}");
                assert_eq!(
                    canvas.stats().cpu_fallbacks,
                    u32::from(!expect_hw),
                    "{name}"
                );
            }
            assert_eq!(spy.fill_calls, u32::from(expect_hw), "{name}");
            {
                let mut sw = StripBuffer::new(strip_r, &mut ref_buf[..len]).unwrap();
                sw.fill_rect(rect, fg);
            }
            assert_eq!(&hw_buf[..len], &ref_buf[..len], "{name}");
        }

        // (name, caps, strip_r, dst_pos, expect_hw_blit)
        let blit_cases = [
            (
                "legal aligned blit",
                HwAccelCaps {
                    x_align: 2,
                    stride_align: 4,
                    max_width: 4,
                    max_height: 4,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                (2, 2),
                true,
            ),
            (
                "unaligned blit x origin",
                HwAccelCaps {
                    x_align: 4,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                (3, 2),
                false,
            ),
            (
                "oversized blit",
                HwAccelCaps {
                    max_height: 2,
                    ..HwAccelCaps::unrestricted()
                },
                IRect::new(0, 0, 12, 8),
                (0, 0),
                false,
            ),
        ];

        for (name, caps, strip_r, dst_pos, expect_hw) in blit_cases {
            let len = (strip_r.width() * strip_r.height()) as usize;
            let mut hw_buf = [bg; 128];
            let mut ref_buf = [bg; 128];
            let mut spy = SpyAccel::new(caps);
            {
                let mut canvas =
                    AcceleratedStripBuffer::new(strip_r, &mut hw_buf[..len], &mut spy).unwrap();
                canvas.blit_pixels(dst_pos, &src_tile, 4, 4);
                assert_eq!(canvas.stats().hw_blits, u32::from(expect_hw), "{name}");
                assert_eq!(
                    canvas.stats().cpu_fallbacks,
                    u32::from(!expect_hw),
                    "{name}"
                );
            }
            assert_eq!(spy.blit_calls, u32::from(expect_hw), "{name}");
            {
                let mut sw = StripBuffer::new(strip_r, &mut ref_buf[..len]).unwrap();
                for row in 0..4usize {
                    for col in 0..4usize {
                        sw.set_pixel(
                            dst_pos.0 + col as i32,
                            dst_pos.1 + row as i32,
                            src_tile[row * 4 + col].to_color(),
                        );
                    }
                }
            }
            assert_eq!(&hw_buf[..len], &ref_buf[..len], "{name}");
        }

        // (name, caps, width, height, bpp, pos, expect_hw_mask)
        let mask_cases = [
            (
                "odd-width A4 rejected when require_even_a4_width",
                HwAccelCaps {
                    require_even_a4_width: true,
                    ..HwAccelCaps::unrestricted()
                },
                5,
                4,
                4,
                (0, 0),
                false,
            ),
            (
                "even-width A4 accepted",
                HwAccelCaps {
                    require_even_a4_width: true,
                    ..HwAccelCaps::unrestricted()
                },
                4,
                4,
                4,
                (0, 0),
                true,
            ),
            (
                "unaligned A4 origin rejected",
                HwAccelCaps {
                    x_align: 4,
                    ..HwAccelCaps::unrestricted()
                },
                4,
                4,
                4,
                (1, 0),
                false,
            ),
            (
                "clipped mask rejected when supports_clipped_mask=false",
                HwAccelCaps {
                    supports_clipped_mask: false,
                    ..HwAccelCaps::unrestricted()
                },
                4,
                4,
                4,
                (-1, 0),
                false,
            ),
            (
                "1bpp rejected",
                HwAccelCaps::unrestricted(),
                4,
                4,
                1,
                (0, 0),
                false,
            ),
        ];

        let strip_r = IRect::new(0, 0, 12, 8);
        for (name, caps, w, h, bpp, pos, expect_hw) in mask_cases {
            let len = (strip_r.width() * strip_r.height()) as usize;
            let mut hw_buf = [bg; 128];
            let mut ref_buf = [bg; 128];
            let mut spy = SpyAccel::new(caps);
            {
                let mut canvas =
                    AcceleratedStripBuffer::new(strip_r, &mut hw_buf[..len], &mut spy).unwrap();
                canvas.blend_alpha_mask(pos, w, h, bpp, &mask_4bpp, fg);
                assert_eq!(
                    canvas.stats().hw_alpha_blends,
                    u32::from(expect_hw),
                    "{name}"
                );
                assert_eq!(
                    canvas.stats().cpu_fallbacks,
                    u32::from(!expect_hw),
                    "{name}"
                );
            }
            assert_eq!(spy.mask_calls, u32::from(expect_hw), "{name}");
            {
                let mut sw = StripBuffer::new(strip_r, &mut ref_buf[..len]).unwrap();
                sw.blend_alpha_mask(pos, w, h, bpp, &mask_4bpp, fg);
            }
            assert_eq!(&hw_buf[..len], &ref_buf[..len], "{name}");
        }
    }
}
