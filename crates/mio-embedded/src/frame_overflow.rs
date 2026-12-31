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

    /// Update state once, then record pure drawing; replay on success or fall back to immediate
    /// drawing on capacity overflow so `update` never runs twice.
    ///
    /// Returns `Ok(())` when the frame fit in `N` commands and `B` mask bytes, or `Err(error)`
    /// after invoking `render` with an immediate redraw closure.
    pub fn record_or_fallback<S>(
        bounds: IRect,
        state: &mut S,
        update: impl FnOnce(&mut S),
        draw: impl Fn(&S, &mut dyn Canvas),
        render: impl FnOnce(&dyn Fn(&mut dyn Canvas)),
    ) -> Result<(), CapacityError> {
        update(state);
        match Self::record(bounds, |canvas| draw(state, canvas)) {
            Ok(frame) => {
                render(&|canvas| frame.replay(canvas));
                Ok(())
            }
            Err(error) => {
                render(&|canvas| draw(state, canvas));
                Err(error)
            }
        }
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
    fn record_or_fallback_updates_once_and_matches_on_overflow() {
        #[derive(Default)]
        struct SwitchState {
            on: bool,
            updates: usize,
        }

        let bounds = IRect::new(0, 0, 8, 4);
        let mask = [0xAAu8, 0x55];
        let update = |s: &mut SwitchState| {
            s.on = !s.on;
            s.updates += 1;
        };
        let draw = |s: &SwitchState, c: &mut dyn Canvas| {
            let bg = if s.on { Color::WHITE } else { Color::BLACK };
            let fg = if s.on { Color::BLACK } else { Color::WHITE };
            c.clear(bg);
            c.blend_alpha_mask((1, 1), 2, 1, 8, &mask, fg);
        };

        let render_to = |buf: &mut [Rgb565; 32], paint: &dyn Fn(&mut dyn Canvas)| {
            let mut strip = StripBuffer::new(bounds, buf).unwrap();
            paint(&mut strip);
        };

        let mut ok_state = SwitchState::default();
        let mut ok_buf = [Rgb565::BLACK; 32];
        let res = Frame::<16, 16>::record_or_fallback(bounds, &mut ok_state, update, draw, |p| {
            render_to(&mut ok_buf, p)
        });
        assert_eq!(res, Ok(()));
        assert!(ok_state.on);
        assert_eq!(ok_state.updates, 1);

        let mut cmd_state = SwitchState::default();
        let mut cmd_buf = [Rgb565::BLACK; 32];
        let res = Frame::<0, 16>::record_or_fallback(bounds, &mut cmd_state, update, draw, |p| {
            render_to(&mut cmd_buf, p)
        });
        assert_eq!(res, Err(CapacityError::Commands));
        assert!(cmd_state.on);
        assert_eq!(cmd_state.updates, 1);
        assert_eq!(cmd_buf, ok_buf);

        let mut mask_state = SwitchState::default();
        let mut mask_buf = [Rgb565::BLACK; 32];
        let res = Frame::<16, 0>::record_or_fallback(bounds, &mut mask_state, update, draw, |p| {
            render_to(&mut mask_buf, p)
        });
        assert_eq!(res, Err(CapacityError::MaskBytes));
        assert!(mask_state.on);
        assert_eq!(mask_state.updates, 1);
        assert_eq!(mask_buf, ok_buf);
    }
}
