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

/// Summary of a [`Frame::replay_with_stats`] pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayStats {
    /// Commands skipped because a later opaque `Fill` completely covers `clip`.
    pub occluded: usize,
    /// Commands after the occluder that did not intersect `clip`.
    pub clipped: usize,
    /// Commands actually dispatched to the target canvas.
    pub drawn: usize,
}

/// Returns the index of the last opaque `Fill` that completely covers `clip`,
/// or `0` if none exists. Only `Op::Fill` is treated as opaque and hole-free.
fn occluding_fill_start(commands: &[Command], clip: IRect) -> usize {
    if clip.is_empty() {
        return commands.len();
    }
    let mut i = commands.len();
    while i > 0 {
        i -= 1;
        let cmd = commands[i];
        if matches!(cmd.op, Op::Fill) && cmd.rect.intersect(clip) == clip {
            return i;
        }
    }
    0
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
        let _ = self.replay_with_stats(canvas);
    }

    /// Replay in painter order while skipping commands completely occluded by a
    /// later opaque `Fill` that covers the canvas clip rectangle.
    pub fn replay_with_stats(&self, canvas: &mut dyn Canvas) -> ReplayStats {
        let clip = canvas.clip_rect();
        assert_eq!(clip.intersect(self.bounds), clip);
        let cmds = &self.commands[..self.count];
        let start = occluding_fill_start(cmds, clip);
        let mut stats = ReplayStats {
            occluded: start,
            clipped: 0,
            drawn: 0,
        };
        for cmd in &cmds[start..] {
            let r = cmd.rect;
            if r.intersect(clip).is_empty() {
                stats.clipped += 1;
                continue;
            }
            stats.drawn += 1;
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
        stats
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
    fn occlusion_culling_full_partial_transparent_nested_and_none() {
        let bounds = IRect::new(0, 0, 16, 16);
        let draw = |c: &mut dyn Canvas| {
            c.fill_rect(bounds, Color::BLACK);
            c.fill_rect(IRect::new(2, 2, 12, 12), Color::rgb(255, 0, 0));
            c.blend_pixel(5, 5, Color::rgb(0, 255, 0), 128);
            // Opaque card covering [4, 4, 8, 8] (x: 4..12, y: 4..12).
            c.fill_rect(IRect::new(4, 4, 8, 8), Color::rgb(0, 0, 255));
            // Transparent overlay on top of the card.
            c.blend_pixel(6, 6, Color::WHITE, 120);
            // Full-card 8bpp mask with a hole (0) must not occlude.
            c.blend_alpha_mask((4, 4), 1, 1, 8, &[255], Color::WHITE);
        };
        let frame = Frame::<16, 16>::record(bounds, draw).unwrap();

        // 1. Full occlusion: clip entirely inside the opaque card.
        let inner = IRect::new(4, 4, 8, 8);
        let mut imm = [Rgb565::WHITE; 64];
        let mut rep = imm;
        draw(&mut StripBuffer::new(inner, &mut imm).unwrap());
        let stats = frame.replay_with_stats(&mut StripBuffer::new(inner, &mut rep).unwrap());
        assert_eq!(rep, imm);
        assert_eq!(stats.occluded, 3);
        assert_eq!(stats.drawn, 3);
        assert_eq!(stats.clipped, 0);

        // 2. Partial occlusion: clip extends outside the opaque card.
        let partial = IRect::new(0, 0, 16, 8);
        let mut imm_p = [Rgb565::WHITE; 128];
        let mut rep_p = imm_p;
        draw(&mut StripBuffer::new(partial, &mut imm_p).unwrap());
        let stats_p = frame.replay_with_stats(&mut StripBuffer::new(partial, &mut rep_p).unwrap());
        assert_eq!(rep_p, imm_p);
        // Only the full-bounds background fill covers `partial`.
        assert_eq!(stats_p.occluded, 0);

        // 3. Nested smaller clip inside the card.
        let nested = IRect::new(5, 5, 3, 3);
        let mut imm_n = [Rgb565::WHITE; 9];
        let mut rep_n = imm_n;
        draw(&mut StripBuffer::new(nested, &mut imm_n).unwrap());
        let stats_n = frame.replay_with_stats(&mut StripBuffer::new(nested, &mut rep_n).unwrap());
        assert_eq!(rep_n, imm_n);
        assert_eq!(stats_n.occluded, 3);
        assert_eq!(stats_n.drawn, 2);
        assert_eq!(stats_n.clipped, 1);

        // 4. Transparent/mask overlays alone never occlude prior fills.
        let t_draw = |c: &mut dyn Canvas| {
            c.fill_rect(IRect::new(0, 0, 2, 2), Color::rgb(255, 0, 0));
            c.blend_pixel(0, 0, Color::WHITE, 255);
            c.blend_alpha_mask((0, 0), 2, 2, 8, &[255, 0, 255, 255], Color::rgb(0, 255, 0));
        };
        let t_frame = Frame::<8, 8>::record(IRect::new(0, 0, 2, 2), t_draw).unwrap();
        let mut imm_t = [Rgb565::BLACK; 4];
        let mut rep_t = imm_t;
        t_draw(&mut StripBuffer::new(IRect::new(0, 0, 2, 2), &mut imm_t).unwrap());
        let stats_t = t_frame
            .replay_with_stats(&mut StripBuffer::new(IRect::new(0, 0, 2, 2), &mut rep_t).unwrap());
        assert_eq!(rep_t, imm_t);
        assert_eq!(stats_t.occluded, 0);
        assert_eq!(stats_t.drawn, 3);

        // 5. No coverage: only small disjoint fills.
        let n_draw = |c: &mut dyn Canvas| {
            c.fill_rect(IRect::new(0, 0, 1, 1), Color::rgb(255, 0, 0));
            c.fill_rect(IRect::new(1, 1, 1, 1), Color::rgb(0, 0, 255));
        };
        let n_frame = Frame::<8, 8>::record(IRect::new(0, 0, 2, 2), n_draw).unwrap();
        let mut imm_nc = [Rgb565::BLACK; 4];
        let mut rep_nc = imm_nc;
        n_draw(&mut StripBuffer::new(IRect::new(0, 0, 2, 2), &mut imm_nc).unwrap());
        let stats_nc = n_frame
            .replay_with_stats(&mut StripBuffer::new(IRect::new(0, 0, 2, 2), &mut rep_nc).unwrap());
        assert_eq!(rep_nc, imm_nc);
        assert_eq!(stats_nc.occluded, 0);
        assert_eq!(stats_nc.drawn, 2);
    }
}
