//! Optional bounded display list for laying out a scene once per frame.
use crate::{Canvas, Color, IRect};

#[derive(Clone, Copy)]
enum Op {
    Fill,
    Blend(u8),
    Mask { bpp: u8, start: usize, end: usize },
}

#[derive(Clone, Copy)]
struct Command {
    rect: IRect,
    color: Color,
    op: Op,
}

/// Recording failed. No partial list is returned. The closure's side effects are not rolled back.
#[derive(Debug, PartialEq, Eq)]
pub enum CapacityError {
    Commands,
    MaskBytes,
}

/// Caller-budgeted storage: N commands and B bytes of owned packed masks. No heap.
pub struct Frame<const N: usize, const B: usize> {
    bounds: IRect,
    commands: [Command; N],
    count: usize,
    masks: [u8; B],
    used: usize,
}

impl<const N: usize, const B: usize> Frame<N, B> {
    /// Run layout once. Keep input handling separate if a fallback redraw may be needed.
    pub fn record(
        bounds: IRect,
        draw: impl FnOnce(&mut dyn Canvas),
    ) -> Result<Self, CapacityError> {
        let mut frame = Self {
            bounds,
            commands: [Command {
                rect: IRect::EMPTY,
                color: Color::BLACK,
                op: Op::Fill,
            }; N],
            count: 0,
            masks: [0; B],
            used: 0,
        };
        let mut recorder = Recorder {
            frame: &mut frame,
            error: None,
        };
        draw(&mut recorder);
        if let Some(error) = recorder.error {
            return Err(error);
        }
        Ok(frame)
    }

    /// Commands and mask bytes populated by this scene.
    pub fn usage(&self) -> (usize, usize) {
        (self.count, self.used)
    }

    /// Replay in painter order onto a strip or page inside the recorded bounds.
    pub fn replay(&self, canvas: &mut dyn Canvas) {
        let clip = canvas.clip_rect();
        assert_eq!(clip.intersect(self.bounds), clip);
        for cmd in &self.commands[..self.count] {
            let r = cmd.rect;
            if r.intersect(clip).is_empty() {
                continue;
            }
            match cmd.op {
                Op::Fill => canvas.fill_rect(r, cmd.color),
                Op::Blend(a) => canvas.blend_pixel(r.x0, r.y0, cmd.color, a),
                Op::Mask { bpp, start, end } => canvas.blend_alpha_mask(
                    (r.x0, r.y0),
                    r.width() as usize,
                    r.height() as usize,
                    bpp,
                    &self.masks[start..end],
                    cmd.color,
                ),
            }
        }
    }

    /// Replay in painter order with a `(dx, dy)` origin offset and target `clip`
    /// intersected with `canvas.clip_rect()`.
    ///
    /// Commands whose translated bounds fall outside the effective clip are skipped,
    /// and partially clipped masks are routed through [`Canvas::blend_alpha_mask_clipped`].
    pub fn replay_at(&self, canvas: &mut dyn Canvas, offset: (i32, i32), clip: IRect) {
        let effective = clip.intersect(canvas.clip_rect());
        if effective.is_empty() {
            return;
        }
        let (dx, dy) = offset;
        let shifted_bounds = IRect {
            x0: self.bounds.x0.saturating_add(dx),
            y0: self.bounds.y0.saturating_add(dy),
            x1: self.bounds.x1.saturating_add(dx),
            y1: self.bounds.y1.saturating_add(dy),
        };
        if shifted_bounds.intersect(effective).is_empty() {
            return;
        }
        for cmd in &self.commands[..self.count] {
            let r = IRect {
                x0: cmd.rect.x0.saturating_add(dx),
                y0: cmd.rect.y0.saturating_add(dy),
                x1: cmd.rect.x1.saturating_add(dx),
                y1: cmd.rect.y1.saturating_add(dy),
            };
            let clipped = r.intersect(effective);
            if clipped.is_empty() {
                continue;
            }
            match cmd.op {
                Op::Fill => canvas.fill_rect(clipped, cmd.color),
                Op::Blend(a) => canvas.blend_pixel(r.x0, r.y0, cmd.color, a),
                Op::Mask { bpp, start, end } => canvas.blend_alpha_mask_clipped(
                    (r.x0, r.y0),
                    r.width() as usize,
                    r.height() as usize,
                    bpp,
                    &self.masks[start..end],
                    cmd.color,
                    effective,
                ),
            }
        }
    }
}

struct Recorder<'a, const N: usize, const B: usize> {
    frame: &'a mut Frame<N, B>,
    error: Option<CapacityError>,
}

impl<const N: usize, const B: usize> Recorder<'_, N, B> {
    fn push(&mut self, rect: IRect, color: Color, op: Op) {
        if self.error.is_some() || rect.intersect(self.frame.bounds).is_empty() {
            return;
        }
        let f = &mut self.frame;
        if f.count == N {
            self.error = Some(CapacityError::Commands);
            return;
        }
        f.commands[f.count] = Command { rect, color, op };
        f.count += 1;
    }
}

impl<const N: usize, const B: usize> Canvas for Recorder<'_, N, B> {
    fn clip_rect(&self) -> IRect {
        self.frame.bounds
    }
    fn clear(&mut self, color: Color) {
        self.fill_rect(self.frame.bounds, color);
    }
    fn fill_rect(&mut self, rect: IRect, color: Color) {
        self.push(rect, color, Op::Fill);
    }
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        self.fill_rect(IRect::new(x, y, 1, 1), color);
    }
    fn blend_pixel(&mut self, x: i32, y: i32, color: Color, alpha: u8) {
        self.push(IRect::new(x, y, 1, 1), color, Op::Blend(alpha));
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
        let rect = IRect::new(pos.0, pos.1, width as i32, height as i32);
        if self.error.is_some() || rect.intersect(self.frame.bounds).is_empty() {
            return;
        }
        let start = self.frame.used;
        if packed.len() > B - start {
            self.error = Some(CapacityError::MaskBytes);
            return;
        }
        let end = start + packed.len();
        self.frame.masks[start..end].copy_from_slice(packed);
        self.frame.used = end;
        self.push(rect, fg, Op::Mask { bpp, start, end });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FONT_CJK_15_4BPP, Input, Rgb565, StripBuffer, Theme, Ui};
    #[test]
    fn wrapped_text_matches_immediate_strips() {
        let bounds = IRect::new(0, 0, 80, 60);
        let draw = |c: &mut dyn Canvas| {
            c.clear(Color::BLACK);
            Ui::new(c, bounds, Theme::DARK, Input::default())
                .with_font(&FONT_CJK_15_4BPP)
                .paragraph("硬件加速与双缓冲乒乓传输", Some(66));
            c.blend_pixel(7, 7, Color::WHITE, 90);
        };
        let frame = Frame::<128, 2048>::record(bounds, draw).unwrap();
        assert!(frame.usage().1 > 0);
        for y in (0..60).step_by(3) {
            let rect = IRect::new(3, y, 72, 3);
            let mut a = [Rgb565::WHITE; 216];
            let mut b = a;
            draw(&mut StripBuffer::new(rect, &mut a).unwrap());
            frame.replay(&mut StripBuffer::new(rect, &mut b).unwrap());
            assert_eq!(a, b);
        }
    }
    #[test]
    fn capacity_errors_are_explicit() {
        let r = IRect::new(0, 0, 1, 1);
        assert!(matches!(
            Frame::<0, 0>::record(r, |c| c.clear(Color::WHITE)),
            Err(CapacityError::Commands)
        ));
        assert!(matches!(
            Frame::<1, 0>::record(r, |c| c.blend_alpha_mask(
                (0, 0),
                1,
                1,
                8,
                &[127],
                Color::WHITE
            )),
            Err(CapacityError::MaskBytes)
        ));
    }

    #[test]
    fn replay_at_matches_rerecord_for_offsets_clip_and_unaligned_mask() {
        // 5x3 4bpp tightly-packed mask (15 nibbles = 8 bytes, non-byte-aligned rows).
        const MASK_4BPP: [u8; 8] = [0xF8, 0x41, 0x0A, 0x5C, 0x3E, 0x72, 0x9F, 0x60];
        let local_bounds = IRect::new(0, 0, 12, 8);
        let draw_at = |c: &mut dyn Canvas, ox: i32, oy: i32| {
            c.fill_rect(IRect::new(ox, oy, 12, 8), Color::rgb(20, 40, 80));
            c.blend_pixel(ox + 3, oy + 2, Color::WHITE, 128);
            c.blend_alpha_mask((ox + 1, oy + 1), 5, 3, 4, &MASK_4BPP, Color::rgb(250, 180, 30));
        };
        let frame = Frame::<16, 64>::record(local_bounds, |c| draw_at(c, 0, 0)).unwrap();
        let screen = IRect::new(0, 0, 24, 16);

        // Positive offset, negative offset, and partial target clip inside screen.
        let cases = [
            ((5, 3), IRect::new(6, 4, 9, 6)),
            ((-3, -2), IRect::new(0, 0, 10, 6)),
            ((20, 12), IRect::new(0, 0, 24, 16)),
        ];
        for (offset, clip) in cases {
            let mut replayed = [Rgb565::BLACK; 24 * 16];
            let mut rerecorded = [Rgb565::BLACK; 24 * 16];
            {
                let mut sb = StripBuffer::new(screen, &mut replayed).unwrap();
                frame.replay_at(&mut sb, offset, clip);
            }
            {
                let mut sb = StripBuffer::new(screen, &mut rerecorded).unwrap();
                let target_frame =
                    Frame::<16, 64>::record(clip, |c| draw_at(c, offset.0, offset.1)).unwrap();
                target_frame.replay_at(&mut sb, (0, 0), clip);
            }
            assert_eq!(replayed, rerecorded, "offset={offset:?} clip={clip:?}");
        }

        // Completely offscreen replay must not touch the destination buffer.
        let mut offscreen = [Rgb565::WHITE; 24 * 16];
        {
            let mut sb = StripBuffer::new(screen, &mut offscreen).unwrap();
            frame.replay_at(&mut sb, (40, 40), screen);
            frame.replay_at(&mut sb, (-40, -40), screen);
            frame.replay_at(&mut sb, (0, 0), IRect::new(30, 30, 5, 5));
        }
        assert!(offscreen.iter().all(|&px| px == Rgb565::WHITE));

        // Reuse keeps command storage constant across multiple placements.
        assert_eq!(frame.usage(), (3, MASK_4BPP.len()));
    }
}
