//! `DisplaySink` adapter for `embedded-graphics` `DrawTarget`-compatible drivers.
//!
//! This module is `#![no_std]` and zero-heap, and mirrors the `fill_contiguous` contract of
//! `embedded-graphics 0.8.1` (`DrawTarget::fill_contiguous(&mut self, area, colors)`) without
//! requiring an extra dependency in `Cargo.lock`.
//!
//! It forwards each rendered strip rectangle and a row-major color iterator directly to the
//! underlying target, preserving peripheral errors untouched. It does not assume DMA support.

use crate::IRect;
use crate::pixel::Pixel;
use crate::render::DisplaySink;

/// Top-left origin point mirroring `embedded_graphics::geometry::Point`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EgPoint {
    /// Horizontal pixel coordinate.
    pub x: i32,
    /// Vertical pixel coordinate.
    pub y: i32,
}

impl EgPoint {
    /// Creates a new point at `(x, y)`.
    #[inline]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Rectangle dimensions mirroring `embedded_graphics::geometry::Size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EgSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl EgSize {
    /// Creates a new size `(width, height)`.
    #[inline]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Axis-aligned rectangle mirroring `embedded_graphics::primitives::Rectangle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EgRect {
    /// Top-left corner in display coordinates.
    pub top_left: EgPoint,
    /// Extent of the rectangle in pixels.
    pub size: EgSize,
}

impl EgRect {
    /// Creates a new rectangle from `top_left` and `size`.
    #[inline]
    pub const fn new(top_left: EgPoint, size: EgSize) -> Self {
        Self { top_left, size }
    }

    /// Converts a non-empty [`IRect`] into an [`EgRect`], returning `None` if empty.
    #[inline]
    pub const fn from_irect(rect: IRect) -> Option<Self> {
        if rect.is_empty() {
            return None;
        }
        Some(Self {
            top_left: EgPoint::new(rect.x0, rect.y0),
            size: EgSize::new(rect.width() as u32, rect.height() as u32),
        })
    }
}

/// Minimal trait matching `embedded_graphics::draw_target::DrawTarget::fill_contiguous`.
pub trait EgDrawTarget {
    /// Color type accepted by the target driver.
    type Color;
    /// Peripheral or bus error returned by the target driver.
    type Error;

    /// Fills `area` with row-major colors yielded by `colors`.
    ///
    /// # Errors
    ///
    /// Returns the underlying driver error without wrapping or discarding it.
    fn fill_contiguous<I>(&mut self, area: &EgRect, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>;
}

/// [`DisplaySink`] adapter that streams Mio strip buffers into an [`EgDrawTarget`].
pub struct EgSink<T, F> {
    target: T,
    map_color: F,
}

impl<T, F> EgSink<T, F> {
    /// Wraps `target` with a pixel-to-driver-color conversion function `map_color`.
    #[inline]
    pub const fn new(target: T, map_color: F) -> Self {
        Self { target, map_color }
    }

    /// Returns a shared reference to the inner target driver.
    #[inline]
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// Returns a mutable reference to the inner target driver.
    #[inline]
    pub fn target_mut(&mut self) -> &mut T {
        &mut self.target
    }

    /// Consumes the sink and returns the inner target driver.
    #[inline]
    pub fn into_inner(self) -> T {
        self.target
    }
}

impl<P, T, F> DisplaySink<P> for EgSink<T, F>
where
    P: Pixel,
    T: EgDrawTarget,
    F: FnMut(P) -> T::Color,
{
    type Error = T::Error;

    fn flush(&mut self, rect: IRect, pixels: &[P]) -> Result<(), Self::Error> {
        let Some(area) = EgRect::from_irect(rect) else {
            return Ok(());
        };
        let expected = (area.size.width as usize).saturating_mul(area.size.height as usize);
        let len = pixels.len().min(expected);
        let colors = pixels[..len].iter().copied().map(&mut self.map_color);
        self.target.fill_contiguous(&area, colors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::DamageList;
    use crate::pixel::{Color, Rgb565};
    use crate::render::render_strips;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct RecordedCall {
        area: EgRect,
        color_count: usize,
        first_color: u16,
        last_color: u16,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FakeError {
        BusFault(u8),
    }

    struct RecordingDriver {
        calls: [Option<RecordedCall>; 8],
        call_count: usize,
        fail_on_call: Option<usize>,
        error_code: u8,
    }

    impl RecordingDriver {
        fn new() -> Self {
            Self {
                calls: [None; 8],
                call_count: 0,
                fail_on_call: None,
                error_code: 0,
            }
        }

        fn with_error_on(call_index: usize, code: u8) -> Self {
            Self {
                calls: [None; 8],
                call_count: 0,
                fail_on_call: Some(call_index),
                error_code: code,
            }
        }
    }

    impl EgDrawTarget for RecordingDriver {
        type Color = u16;
        type Error = FakeError;

        fn fill_contiguous<I>(&mut self, area: &EgRect, colors: I) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Self::Color>,
        {
            if self.fail_on_call == Some(self.call_count) {
                return Err(FakeError::BusFault(self.error_code));
            }
            let mut count = 0usize;
            let mut first = 0u16;
            let mut last = 0u16;
            for c in colors {
                if count == 0 {
                    first = c;
                }
                last = c;
                count += 1;
            }
            if self.call_count < self.calls.len() {
                self.calls[self.call_count] = Some(RecordedCall {
                    area: *area,
                    color_count: count,
                    first_color: first,
                    last_color: last,
                });
            }
            self.call_count += 1;
            Ok(())
        }
    }

    #[test]
    fn empty_frame_makes_zero_calls() {
        let damage: DamageList<4> = DamageList::new();
        let mut buf = [Rgb565(0); 16];
        let mut sink = EgSink::new(RecordingDriver::new(), |p: Rgb565| p.0);

        let stats = render_strips(&damage, Color::BLACK, &mut buf, &mut sink, |_| {}).unwrap();
        assert_eq!(stats.flushes, 0);
        assert_eq!(sink.target().call_count, 0);
    }

    #[test]
    fn rect_origin_row_order_and_colors_are_accurate() {
        let rect = IRect::new(5, 10, 2, 2);
        let pixels = [Rgb565(1), Rgb565(2), Rgb565(3), Rgb565(4)];
        let mut sink = EgSink::new(RecordingDriver::new(), |p: Rgb565| p.0);

        sink.flush(rect, &pixels).unwrap();
        assert_eq!(sink.target().call_count, 1);
        let call = sink.target().calls[0].unwrap();
        assert_eq!(call.area, EgRect::new(EgPoint::new(5, 10), EgSize::new(2, 2)));
        assert_eq!(call.color_count, 4);
        assert_eq!(call.first_color, 1);
        assert_eq!(call.last_color, 4);
    }

    #[test]
    fn error_on_second_strip_stops_and_returns_original_error() {
        let mut damage: DamageList<4> = DamageList::new();
        damage.push(IRect::new(0, 0, 4, 4)); // 16 pixels
        let mut buf = [Rgb565(0); 8]; // 2 strips of 4x2
        let mut sink = EgSink::new(RecordingDriver::with_error_on(1, 0x42), |p: Rgb565| p.0);

        let err = render_strips(&damage, Color::WHITE, &mut buf, &mut sink, |_| {}).unwrap_err();
        assert_eq!(err, FakeError::BusFault(0x42));
        // Only the first strip succeeded before the second strip failed.
        assert_eq!(sink.target().call_count, 1);
        let first = sink.target().calls[0].unwrap();
        assert_eq!(first.area, EgRect::new(EgPoint::new(0, 0), EgSize::new(4, 2)));
        assert_eq!(first.color_count, 8);
    }
}
