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
            mask_index: [usize::MAX; MASK_INDEX_CAP],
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
}

const MASK_INDEX_CAP: usize = 64;

fn fnv1a_mask(bpp: u8, width: usize, height: usize, packed: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in [bpp]
        .into_iter()
        .chain((width as u32).to_le_bytes())
        .chain((height as u32).to_le_bytes())
        .chain(packed.iter().copied())
    {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

struct Recorder<'a, const N: usize, const B: usize> {
    frame: &'a mut Frame<N, B>,
    error: Option<CapacityError>,
    mask_index: [usize; MASK_INDEX_CAP],
}

impl<const N: usize, const B: usize> Recorder<'_, N, B> {
    fn find_or_slot(&self, hash: u32, bpp: u8, width: usize, height: usize, packed: &[u8]) -> MaskLookup {
        let base = hash as usize;
        for step in 0..MASK_INDEX_CAP {
            let slot = (base.wrapping_add(step)) & (MASK_INDEX_CAP - 1);
            let cmd_idx = self.mask_index[slot];
            if cmd_idx == usize::MAX {
                return MaskLookup::Empty(slot);
            }
            let cmd = self.frame.commands[cmd_idx];
            if let Op::Mask {
                bpp: existing_bpp,
                start,
                end,
            } = cmd.op
                && existing_bpp == bpp
                && cmd.rect.width() as usize == width
                && cmd.rect.height() as usize == height
                && &self.frame.masks[start..end] == packed
            {
                return MaskLookup::Hit { start, end };
            }
        }
        MaskLookup::Full
    }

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

enum MaskLookup {
    Hit { start: usize, end: usize },
    Empty(usize),
    Full,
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
        let hash = fnv1a_mask(bpp, width, height, packed);
        match self.find_or_slot(hash, bpp, width, height, packed) {
            MaskLookup::Hit { start, end } => {
                self.push(rect, fg, Op::Mask { bpp, start, end });
            }
            lookup => {
                let start = self.frame.used;
                if packed.len() > B - start {
                    self.error = Some(CapacityError::MaskBytes);
                    return;
                }
                let end = start + packed.len();
                self.frame.masks[start..end].copy_from_slice(packed);
                self.frame.used = end;
                let cmd_idx = self.frame.count;
                self.push(rect, fg, Op::Mask { bpp, start, end });
                if self.error.is_none()
                    && let MaskLookup::Empty(slot) = lookup
                {
                    self.mask_index[slot] = cmd_idx;
                }
            }
        }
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
    fn repeated_mask_100x_reuses_storage_and_matches_pixels() {
        let bounds = IRect::new(0, 0, 100, 10);
        // 4x4 4bpp mask = 8 bytes
        let mask: [u8; 8] = [0xF0, 0x0F, 0xAA, 0x55, 0x12, 0x34, 0xCD, 0xEF];
        let draw = |c: &mut dyn Canvas| {
            c.clear(Color::BLACK);
            for i in 0..100 {
                let x = (i % 25) * 4;
                let y = (i / 25) * 2;
                let color = if i % 2 == 0 {
                    Color::WHITE
                } else {
                    Color::rgb(255, 128, 0)
                };
                c.blend_alpha_mask((x, y), 4, 4, 4, &mask, color);
            }
        };
        let frame = Frame::<101, 8>::record(bounds, draw).unwrap();
        assert_eq!(frame.usage(), (101, 8));
        assert_eq!(
            core::mem::size_of::<[usize; MASK_INDEX_CAP]>(),
            MASK_INDEX_CAP * core::mem::size_of::<usize>()
        );
        // One byte short must fail.
        assert!(matches!(
            Frame::<101, 7>::record(bounds, draw),
            Err(CapacityError::MaskBytes)
        ));
        // Replay pixels must match immediate rendering.
        let mut imm = [Rgb565::BLACK; 1000];
        let mut rep = [Rgb565::BLACK; 1000];
        draw(&mut StripBuffer::new(bounds, &mut imm).unwrap());
        frame.replay(&mut StripBuffer::new(bounds, &mut rep).unwrap());
        assert_eq!(imm, rep);
    }

    #[test]
    fn different_bpp_and_non_byte_aligned_masks_do_not_collide() {
        let bounds = IRect::new(0, 0, 20, 10);
        let packed: [u8; 2] = [0b1010_1100, 0b0101_0011];
        let draw = |c: &mut dyn Canvas| {
            c.clear(Color::BLACK);
            // Same bytes, different bpp & non-byte-aligned width (3x2 at 4bpp vs 5x2 at 1bpp).
            c.blend_alpha_mask((0, 0), 3, 2, 4, &packed, Color::WHITE);
            c.blend_alpha_mask((5, 0), 3, 2, 4, &packed, Color::rgb(0, 255, 0));
            c.blend_alpha_mask((10, 0), 5, 2, 1, &packed, Color::WHITE);
            c.blend_alpha_mask((10, 4), 5, 2, 1, &packed, Color::rgb(0, 0, 255));
        };
        // Only 2 unique masks => 4 bytes total.
        let frame = Frame::<5, 4>::record(bounds, draw).unwrap();
        assert_eq!(frame.usage(), (5, 4));
        let mut imm = [Rgb565::BLACK; 200];
        let mut rep = [Rgb565::BLACK; 200];
        draw(&mut StripBuffer::new(bounds, &mut imm).unwrap());
        frame.replay(&mut StripBuffer::new(bounds, &mut rep).unwrap());
        assert_eq!(imm, rep);
    }

    #[test]
    fn index_full_falls_back_to_copy() {
        let bounds = IRect::new(0, 0, 16, 16);
        let total = MASK_INDEX_CAP + 4;
        let frame = Frame::<80, 80>::record(bounds, |c| {
            for i in 0..total {
                let b = [i as u8];
                c.blend_alpha_mask(((i % 16) as i32, (i / 16) as i32), 1, 1, 8, &b, Color::WHITE);
            }
            // Repeat the very first mask (in index) and the very last (outside index).
            c.blend_alpha_mask((0, 8), 1, 1, 8, &[0], Color::WHITE);
            c.blend_alpha_mask((1, 8), 1, 1, 8, &[(total - 1) as u8], Color::WHITE);
        })
        .unwrap();
        // First mask reused (0 extra bytes), last mask fell back to copy (+1 byte).
        assert_eq!(frame.usage(), (total + 2, total + 1));
    }
}
