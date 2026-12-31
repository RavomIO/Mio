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

/// Optional caller-budgeted strip index for accelerating single-strip `Frame::replay_indexed`.
///
/// Uses a CSR-like flat layout of `u16` command indices in painter order with zero heap allocation.
/// If the budget (`S` strips or `E` total entries) is insufficient, `is_active()` is `false` and
/// `Frame::replay_indexed` falls back to linear scan.
pub struct StripIndex<const S: usize, const E: usize> {
    bounds: IRect,
    strip_rows: i32,
    strip_count: usize,
    cmd_count: usize,
    used_entries: usize,
    active: bool,
    starts: [u16; S],
    lens: [u16; S],
    entries: [u16; E],
}

impl<const S: usize, const E: usize> StripIndex<S, E> {
    fn inactive(bounds: IRect, strip_rows: i32, cmd_count: usize) -> Self {
        Self {
            bounds,
            strip_rows,
            strip_count: 0,
            cmd_count,
            used_entries: 0,
            active: false,
            starts: [0; S],
            lens: [0; S],
            entries: [0; E],
        }
    }

    /// Whether the index fit within `(S, E)` and is active for fast lookup.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Number of strips covered by this index when active.
    pub fn strip_count(&self) -> usize {
        self.strip_count
    }

    /// Number of command-index entries stored in this index when active.
    pub fn used_entries(&self) -> usize {
        self.used_entries
    }

    /// Active index payload bytes (`starts` + `lens` + populated `entries`).
    pub fn active_bytes(&self) -> usize {
        if !self.active {
            return 0;
        }
        self.strip_count * core::mem::size_of::<u16>() * 2
            + self.used_entries * core::mem::size_of::<u16>()
    }

    /// Total fixed storage bytes occupied by this `StripIndex`.
    pub fn storage_bytes(&self) -> usize {
        core::mem::size_of::<Self>()
    }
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

    /// Build an optional fixed-capacity strip index for this frame.
    ///
    /// Preserves painter order within every strip. If `strip_rows <= 0`, the frame is empty,
    /// command counts exceed `u16::MAX`, or `(S, E)` cannot hold all strip references, returns
    /// an inactive index so `replay_indexed` falls back to linear scan.
    pub fn build_strip_index<const S: usize, const E: usize>(
        &self,
        strip_rows: i32,
    ) -> StripIndex<S, E> {
        if strip_rows <= 0
            || self.bounds.is_empty()
            || self.count > u16::MAX as usize
            || E > u16::MAX as usize
        {
            return StripIndex::inactive(self.bounds, strip_rows, self.count);
        }
        let h = self.bounds.height() as usize;
        let sr = strip_rows as usize;
        let strip_count = h.div_ceil(sr);
        if strip_count > S {
            return StripIndex::inactive(self.bounds, strip_rows, self.count);
        }

        let mut index = StripIndex {
            bounds: self.bounds,
            strip_rows,
            strip_count,
            cmd_count: self.count,
            used_entries: 0,
            active: false,
            starts: [0; S],
            lens: [0; S],
            entries: [0; E],
        };

        // Pass 1: count candidate commands per strip.
        let mut total = 0usize;
        for cmd in &self.commands[..self.count] {
            let r = cmd.rect.intersect(self.bounds);
            if r.is_empty() {
                continue;
            }
            let first = (r.y0 - self.bounds.y0) as usize / sr;
            let last = (r.y1 - 1 - self.bounds.y0) as usize / sr;
            for len in &mut index.lens[first..=last] {
                let next = total + 1;
                if next > E {
                    return StripIndex::inactive(self.bounds, strip_rows, self.count);
                }
                *len += 1;
                total = next;
            }
        }

        // Prefix sums into `starts`; reset `lens` to act as write cursors in pass 2.
        let mut offset = 0u16;
        for s in 0..strip_count {
            index.starts[s] = offset;
            offset += index.lens[s];
            index.lens[s] = 0;
        }

        // Pass 2: populate entries in painter order.
        for (cmd_idx, cmd) in self.commands[..self.count].iter().enumerate() {
            let r = cmd.rect.intersect(self.bounds);
            if r.is_empty() {
                continue;
            }
            let first = (r.y0 - self.bounds.y0) as usize / sr;
            let last = (r.y1 - 1 - self.bounds.y0) as usize / sr;
            for s in first..=last {
                let pos = (index.starts[s] + index.lens[s]) as usize;
                index.entries[pos] = cmd_idx as u16;
                index.lens[s] += 1;
            }
        }

        index.used_entries = total;
        index.active = true;
        index
    }

    #[inline]
    fn replay_cmd(&self, cmd: &Command, clip: IRect, canvas: &mut dyn Canvas) {
        let r = cmd.rect;
        if r.intersect(clip).is_empty() {
            return;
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

    /// Replay in painter order onto a strip or page inside the recorded bounds.
    pub fn replay(&self, canvas: &mut dyn Canvas) {
        let clip = canvas.clip_rect();
        assert_eq!(clip.intersect(self.bounds), clip);
        for cmd in &self.commands[..self.count] {
            self.replay_cmd(cmd, clip, canvas);
        }
    }

    /// Replay using an optional `StripIndex`, returning the number of commands visited.
    ///
    /// When `index` is active and `clip` lies within a single strip, only candidate commands for
    /// that strip are visited in painter order. Otherwise (inactive index, mismatched frame, or
    /// multi-strip clip), falls back to linear scan to preserve exact painter order with no
    /// duplicate draws.
    pub fn replay_indexed<const S: usize, const E: usize>(
        &self,
        index: &StripIndex<S, E>,
        canvas: &mut dyn Canvas,
    ) -> usize {
        let clip = canvas.clip_rect();
        assert_eq!(clip.intersect(self.bounds), clip);
        if clip.is_empty() {
            return 0;
        }
        if index.active
            && index.bounds == self.bounds
            && index.cmd_count == self.count
            && index.strip_rows > 0
        {
            let sr = index.strip_rows as usize;
            let first = (clip.y0 - self.bounds.y0) as usize / sr;
            let last = (clip.y1 - 1 - self.bounds.y0) as usize / sr;
            if first == last && first < index.strip_count {
                let start = index.starts[first] as usize;
                let end = start + index.lens[first] as usize;
                let candidates = &index.entries[start..end];
                for &cmd_idx in candidates {
                    self.replay_cmd(&self.commands[cmd_idx as usize], clip, canvas);
                }
                return candidates.len();
            }
        }
        for cmd in &self.commands[..self.count] {
            self.replay_cmd(cmd, clip, canvas);
        }
        self.count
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
    fn strip_index_matches_linear_284x240_sparse_and_dense() {
        let bounds = IRect::new(0, 0, 284, 240);
        // 8x16 8bpp gradient mask spanning across both 4-row and 12-row strips.
        let mut mask = [0u8; 8 * 16];
        for (i, b) in mask.iter_mut().enumerate() {
            *b = ((i * 19) % 256) as u8;
        }

        let sparse = Frame::<256, 2048>::record(bounds, |c| {
            c.clear(Color::BLACK);
            c.fill_rect(IRect::new(10, 8, 60, 20), Color::rgb(255, 0, 0));
            c.blend_alpha_mask((20, 14), 8, 16, 8, &mask, Color::WHITE);
            c.blend_pixel(22, 16, Color::rgb(0, 255, 0), 128);
            c.blend_pixel(22, 16, Color::rgb(0, 0, 255), 96);
            c.fill_rect(IRect::new(180, 110, 40, 28), Color::rgb(0, 255, 255));
            c.blend_alpha_mask((185, 118), 8, 16, 8, &mask, Color::rgb(255, 255, 0));
            c.fill_rect(IRect::new(40, 210, 120, 18), Color::rgb(255, 0, 255));
        })
        .unwrap();

        let dense = Frame::<512, 8192>::record(bounds, |c| {
            c.clear(Color::BLACK);
            for row in 0..20 {
                let y = row * 12;
                c.fill_rect(
                    IRect::new(4, y + 1, 130, 8),
                    Color::rgb(20 + (row as u8) * 10, 60, 120),
                );
                c.fill_rect(
                    IRect::new(142, y + 2, 130, 9),
                    Color::rgb(120, 40 + (row as u8) * 9, 80),
                );
                c.blend_alpha_mask((12 + (row * 7) % 100, y + 2), 8, 16, 8, &mask, Color::WHITE);
                c.blend_pixel(14 + (row * 7) % 100, y + 6, Color::rgb(255, 255, 0), 120);
                c.blend_pixel(14 + (row * 7) % 100, y + 6, Color::rgb(255, 0, 0), 80);
            }
        })
        .unwrap();

        for (label, count, use_dense) in [
            ("sparse", sparse.usage().0, false),
            ("dense", dense.usage().0, true),
        ] {
            for strip_rows in [4i32, 12i32] {
                let mut linear_buf = [Rgb565::WHITE; 284 * 12];
                let mut indexed_buf = [Rgb565::WHITE; 284 * 12];
                let mut linear_visits = 0usize;
                let mut indexed_visits = 0usize;

                let active_bytes = if use_dense {
                    let idx = dense.build_strip_index::<64, 2048>(strip_rows);
                    assert!(idx.is_active());
                    let mut y = 0;
                    while y < 240 {
                        let h = strip_rows.min(240 - y);
                        let rect = IRect::new(0, y, 284, h);
                        let len = (284 * h) as usize;
                        dense.replay(&mut StripBuffer::new(rect, &mut linear_buf[..len]).unwrap());
                        linear_visits += count;
                        indexed_visits += dense.replay_indexed(
                            &idx,
                            &mut StripBuffer::new(rect, &mut indexed_buf[..len]).unwrap(),
                        );
                        assert_eq!(
                            linear_buf[..len],
                            indexed_buf[..len],
                            "{label} strip_rows={strip_rows} y={y}"
                        );
                        y += h;
                    }
                    idx.active_bytes()
                } else {
                    let idx = sparse.build_strip_index::<64, 512>(strip_rows);
                    assert!(idx.is_active());
                    let mut y = 0;
                    while y < 240 {
                        let h = strip_rows.min(240 - y);
                        let rect = IRect::new(0, y, 284, h);
                        let len = (284 * h) as usize;
                        sparse.replay(&mut StripBuffer::new(rect, &mut linear_buf[..len]).unwrap());
                        linear_visits += count;
                        indexed_visits += sparse.replay_indexed(
                            &idx,
                            &mut StripBuffer::new(rect, &mut indexed_buf[..len]).unwrap(),
                        );
                        assert_eq!(
                            linear_buf[..len],
                            indexed_buf[..len],
                            "{label} strip_rows={strip_rows} y={y}"
                        );
                        y += h;
                    }
                    idx.active_bytes()
                };

                assert!(
                    indexed_visits < linear_visits,
                    "{label} strip_rows={strip_rows}: expected indexed ({indexed_visits}) < linear ({linear_visits})"
                );
                assert!(active_bytes > 0);
            }
        }
    }

    #[test]
    fn strip_index_budget_overflow_and_multi_strip_clip_match_linear() {
        let bounds = IRect::new(0, 0, 64, 48);
        let frame = Frame::<32, 0>::record(bounds, |c| {
            c.clear(Color::BLACK);
            c.fill_rect(IRect::new(4, 2, 40, 20), Color::rgb(255, 0, 0));
            c.fill_rect(IRect::new(10, 10, 40, 28), Color::rgb(0, 0, 255));
            c.blend_pixel(12, 12, Color::WHITE, 110);
        })
        .unwrap();

        // Insufficient strip budget (S = 2, need 48/4 = 12) -> inactive fallback.
        let bad_s = frame.build_strip_index::<2, 64>(4);
        assert!(!bad_s.is_active());
        assert_eq!(bad_s.active_bytes(), 0);

        // Insufficient entry budget (E = 1) -> inactive fallback.
        let bad_e = frame.build_strip_index::<16, 1>(4);
        assert!(!bad_e.is_active());

        // Valid index, multi-strip clip -> falls back cleanly without double drawing.
        let good = frame.build_strip_index::<16, 128>(4);
        assert!(good.is_active());

        let clip = IRect::new(0, 4, 64, 16);
        let mut a = [Rgb565::WHITE; 64 * 16];
        let mut b = a;
        let mut c = a;
        frame.replay(&mut StripBuffer::new(clip, &mut a).unwrap());
        let visits_bad = frame.replay_indexed(&bad_s, &mut StripBuffer::new(clip, &mut b).unwrap());
        let visits_multi =
            frame.replay_indexed(&good, &mut StripBuffer::new(clip, &mut c).unwrap());
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(visits_bad, frame.usage().0);
        assert_eq!(visits_multi, frame.usage().0);
    }
}
