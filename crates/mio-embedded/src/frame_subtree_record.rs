//! Optional bounded display list for laying out a scene once per frame.
use crate::{Canvas, ClippedCanvas, Color, IRect};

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

#[derive(Clone, Copy)]
enum SegOp {
    Fill,
    Blend(u8),
    Mask { bpp: u8, start: usize, end: usize },
    Child(SegmentId),
}

#[derive(Clone, Copy)]
struct SegCommand {
    rect: IRect,
    color: Color,
    op: SegOp,
}

/// Handle to a repaint boundary segment inside a [`SegmentPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentId(pub usize);

/// Errors returned when allocating or recording a segment in a [`SegmentPool`].
#[derive(Debug, PartialEq, Eq)]
pub enum PoolError {
    /// All `S` slots in the segment pool are currently occupied.
    Segments,
    /// Invalid or inactive segment handle.
    InvalidSegment,
    /// Command or mask buffer capacity exceeded while recording the segment.
    Capacity(CapacityError),
}

struct SegmentSlot<const N: usize, const B: usize> {
    active: bool,
    dirty: bool,
    bounds: IRect,
    record_count: u32,
    commands: [SegCommand; N],
    count: usize,
    masks: [u8; B],
    used: usize,
}

impl<const N: usize, const B: usize> SegmentSlot<N, B> {
    const fn empty() -> Self {
        Self {
            active: false,
            dirty: false,
            bounds: IRect::EMPTY,
            record_count: 0,
            commands: [SegCommand {
                rect: IRect::EMPTY,
                color: Color::BLACK,
                op: SegOp::Fill,
            }; N],
            count: 0,
            masks: [0; B],
            used: 0,
        }
    }
}

/// Fixed-capacity pool of independent repaint-boundary display lists.
///
/// Each segment stores at most `N` commands and `B` mask bytes. Zero heap allocation.
pub struct SegmentPool<const S: usize, const N: usize, const B: usize> {
    slots: [SegmentSlot<N, B>; S],
}

impl<const S: usize, const N: usize, const B: usize> Default for SegmentPool<S, N, B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const S: usize, const N: usize, const B: usize> SegmentPool<S, N, B> {
    /// Create an empty segment pool with `S` free slots.
    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| SegmentSlot::empty()),
        }
    }

    /// Allocate a new dirty repaint boundary covering `bounds`.
    pub fn alloc(&mut self, bounds: IRect) -> Result<SegmentId, PoolError> {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            if !slot.active {
                slot.active = true;
                slot.dirty = true;
                slot.bounds = bounds;
                slot.record_count = 0;
                slot.count = 0;
                slot.used = 0;
                return Ok(SegmentId(idx));
            }
        }
        Err(PoolError::Segments)
    }

    /// Free a segment slot so it can be reused.
    pub fn free(&mut self, id: SegmentId) {
        if let Some(slot) = self.slots.get_mut(id.0) {
            slot.active = false;
            slot.dirty = false;
            slot.count = 0;
            slot.used = 0;
        }
    }

    /// Mark a segment dirty. Invalidation stops at this boundary and does not dirty its parent.
    pub fn invalidate(&mut self, id: SegmentId) {
        if let Some(slot) = self.slots.get_mut(id.0)
            && slot.active
        {
            slot.dirty = true;
        }
    }

    /// Update a segment's clip bounds. If changed, marks only this segment dirty.
    pub fn set_bounds(&mut self, id: SegmentId, new_bounds: IRect) {
        if let Some(slot) = self.slots.get_mut(id.0)
            && slot.active
            && slot.bounds != new_bounds
        {
            slot.bounds = new_bounds;
            slot.dirty = true;
        }
    }

    /// Returns whether the segment currently needs re-recording.
    pub fn is_dirty(&self, id: SegmentId) -> bool {
        self.slots
            .get(id.0)
            .is_some_and(|slot| slot.active && slot.dirty)
    }

    /// Total number of times this segment has been successfully recorded.
    pub fn record_count(&self, id: SegmentId) -> u32 {
        self.slots
            .get(id.0)
            .map_or(0, |slot| if slot.active { slot.record_count } else { 0 })
    }

    /// Commands and mask bytes currently used by this segment.
    pub fn usage(&self, id: SegmentId) -> (usize, usize) {
        self.slots
            .get(id.0)
            .map_or((0, 0), |slot| (slot.count, slot.used))
    }

    /// Re-record `id` only if it is dirty. Returns `Ok(true)` if recorded, `Ok(false)` if reused.
    pub fn record_if_dirty(
        &mut self,
        id: SegmentId,
        draw: impl FnOnce(&mut SegmentRecorder<'_, N, B>),
    ) -> Result<bool, PoolError> {
        let Some(slot) = self.slots.get_mut(id.0) else {
            return Err(PoolError::InvalidSegment);
        };
        if !slot.active {
            return Err(PoolError::InvalidSegment);
        }
        if !slot.dirty {
            return Ok(false);
        }
        slot.count = 0;
        slot.used = 0;
        let mut recorder = SegmentRecorder {
            slot,
            error: None,
        };
        draw(&mut recorder);
        if let Some(err) = recorder.error {
            slot.count = 0;
            slot.used = 0;
            return Err(PoolError::Capacity(err));
        }
        slot.dirty = false;
        slot.record_count = slot.record_count.saturating_add(1);
        Ok(true)
    }

    /// Replay `root` and any embedded child segments in painter order onto `canvas`.
    pub fn replay(&self, root: SegmentId, canvas: &mut dyn Canvas) {
        self.replay_depth(root, canvas, 0);
    }

    fn replay_depth(&self, id: SegmentId, canvas: &mut dyn Canvas, depth: usize) {
        if depth >= S {
            return;
        }
        let Some(slot) = self.slots.get(id.0) else {
            return;
        };
        if !slot.active {
            return;
        }
        let clip = canvas.clip_rect().intersect(slot.bounds);
        if clip.is_empty() {
            return;
        }
        let mut clipped = ClippedCanvas::new(canvas, clip);
        for cmd in &slot.commands[..slot.count] {
            let r = cmd.rect;
            if r.intersect(clip).is_empty() {
                continue;
            }
            match cmd.op {
                SegOp::Fill => clipped.fill_rect(r, cmd.color),
                SegOp::Blend(a) => clipped.blend_pixel(r.x0, r.y0, cmd.color, a),
                SegOp::Mask { bpp, start, end } => clipped.blend_alpha_mask(
                    (r.x0, r.y0),
                    r.width() as usize,
                    r.height() as usize,
                    bpp,
                    &slot.masks[start..end],
                    cmd.color,
                ),
                SegOp::Child(child_id) => {
                    self.replay_depth(child_id, &mut clipped, depth + 1);
                }
            }
        }
    }
}

/// Canvas-compatible recorder for a single segment inside a [`SegmentPool`].
pub struct SegmentRecorder<'a, const N: usize, const B: usize> {
    slot: &'a mut SegmentSlot<N, B>,
    error: Option<CapacityError>,
}

impl<const N: usize, const B: usize> SegmentRecorder<'_, N, B> {
    /// Embed a child repaint boundary segment in painter order at `child_bounds`.
    pub fn embed_child(&mut self, child: SegmentId, child_bounds: IRect) {
        self.push(child_bounds, Color::BLACK, SegOp::Child(child));
    }

    fn push(&mut self, rect: IRect, color: Color, op: SegOp) {
        if self.error.is_some() || rect.intersect(self.slot.bounds).is_empty() {
            return;
        }
        if self.slot.count == N {
            self.error = Some(CapacityError::Commands);
            return;
        }
        self.slot.commands[self.slot.count] = SegCommand { rect, color, op };
        self.slot.count += 1;
    }
}

impl<const N: usize, const B: usize> Canvas for SegmentRecorder<'_, N, B> {
    fn clip_rect(&self) -> IRect {
        self.slot.bounds
    }
    fn clear(&mut self, color: Color) {
        self.fill_rect(self.slot.bounds, color);
    }
    fn fill_rect(&mut self, rect: IRect, color: Color) {
        self.push(rect, color, SegOp::Fill);
    }
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        self.fill_rect(IRect::new(x, y, 1, 1), color);
    }
    fn blend_pixel(&mut self, x: i32, y: i32, color: Color, alpha: u8) {
        self.push(IRect::new(x, y, 1, 1), color, SegOp::Blend(alpha));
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
        if self.error.is_some() || rect.intersect(self.slot.bounds).is_empty() {
            return;
        }
        let start = self.slot.used;
        if packed.len() > B - start {
            self.error = Some(CapacityError::MaskBytes);
            return;
        }
        let end = start + packed.len();
        self.slot.masks[start..end].copy_from_slice(packed);
        self.slot.used = end;
        self.push(rect, fg, SegOp::Mask { bpp, start, end });
    }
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
    fn form_single_field_update_reuses_parent_and_siblings() {
        let root_bounds = IRect::new(0, 0, 80, 64);
        let header_bounds = IRect::new(0, 0, 80, 16);
        let field_bounds = [
            IRect::new(0, 16, 80, 16),
            IRect::new(0, 32, 80, 16),
            IRect::new(0, 48, 80, 16),
        ];
        let mut pool = SegmentPool::<5, 32, 256>::new();
        let root = pool.alloc(root_bounds).unwrap();
        let header = pool.alloc(header_bounds).unwrap();
        let fields = [
            pool.alloc(field_bounds[0]).unwrap(),
            pool.alloc(field_bounds[1]).unwrap(),
            pool.alloc(field_bounds[2]).unwrap(),
        ];

        let values = [Color::rgb(20, 80, 200), Color::rgb(200, 80, 20), Color::rgb(40, 180, 60)];
        let record_all = |pool: &mut SegmentPool<5, 32, 256>, vals: [Color; 3]| {
            pool.record_if_dirty(header, |c| {
                c.fill_rect(header_bounds, Color::rgb(16, 16, 24));
                c.fill_rect(IRect::new(4, 4, 40, 8), Color::WHITE);
            })
            .unwrap();
            for (i, &fid) in fields.iter().enumerate() {
                let fb = field_bounds[i];
                pool.record_if_dirty(fid, |c| {
                    c.fill_rect(fb, Color::BLACK);
                    c.fill_rect(IRect::new(fb.x0 + 4, fb.y0 + 3, 24, 10), vals[i]);
                })
                .unwrap();
            }
            pool.record_if_dirty(root, |c| {
                c.fill_rect(root_bounds, Color::BLACK);
                c.embed_child(header, header_bounds);
                for (i, &fid) in fields.iter().enumerate() {
                    c.embed_child(fid, field_bounds[i]);
                }
            })
            .unwrap();
        };

        // Frame 1: all 5 segments recorded once.
        record_all(&mut pool, values);
        assert_eq!(pool.record_count(root), 1);
        assert_eq!(pool.record_count(header), 1);
        assert_eq!(pool.record_count(fields[0]), 1);
        assert_eq!(pool.record_count(fields[1]), 1);
        assert_eq!(pool.record_count(fields[2]), 1);

        // Frame 2: only field[1] changes; root, header, field[0], field[2] are reused.
        let values2 = [values[0], Color::rgb(240, 200, 40), values[2]];
        pool.invalidate(fields[1]);
        assert!(pool.is_dirty(fields[1]));
        assert!(!pool.is_dirty(root));
        assert!(!pool.is_dirty(header));
        record_all(&mut pool, values2);

        assert_eq!(pool.record_count(root), 1);
        assert_eq!(pool.record_count(header), 1);
        assert_eq!(pool.record_count(fields[0]), 1);
        assert_eq!(pool.record_count(fields[1]), 2);
        assert_eq!(pool.record_count(fields[2]), 1);

        // Pixel-for-pixel check against full Frame::record.
        let full = Frame::<64, 256>::record(root_bounds, |c| {
            c.fill_rect(root_bounds, Color::BLACK);
            c.fill_rect(header_bounds, Color::rgb(16, 16, 24));
            c.fill_rect(IRect::new(4, 4, 40, 8), Color::WHITE);
            for (i, fb) in field_bounds.iter().enumerate() {
                c.fill_rect(*fb, Color::BLACK);
                c.fill_rect(IRect::new(fb.x0 + 4, fb.y0 + 3, 24, 10), values2[i]);
            }
        })
        .unwrap();
        for y in (0..64).step_by(8) {
            let rect = IRect::new(0, y, 80, 8);
            let mut a = [Rgb565::WHITE; 640];
            let mut b = a;
            full.replay(&mut StripBuffer::new(rect, &mut a).unwrap());
            pool.replay(root, &mut StripBuffer::new(rect, &mut b).unwrap());
            assert_eq!(a, b);
        }
    }

    #[test]
    fn nested_overlay_parent_clip_and_pool_exhaustion() {
        let root_bounds = IRect::new(0, 0, 40, 40);
        let child_bounds = IRect::new(10, 10, 24, 24);
        let mut pool = SegmentPool::<2, 16, 0>::new();
        let root = pool.alloc(root_bounds).unwrap();
        let child = pool.alloc(child_bounds).unwrap();
        // Pool exhausted on 3rd allocation.
        assert_eq!(pool.alloc(IRect::new(0, 0, 4, 4)), Err(PoolError::Segments));

        pool.record_if_dirty(child, |c| {
            c.fill_rect(child_bounds, Color::rgb(20, 120, 220));
            // Semi-transparent overlay pixels inside child.
            c.blend_pixel(15, 15, Color::WHITE, 128);
            c.blend_pixel(28, 28, Color::WHITE, 180);
        })
        .unwrap();
        pool.record_if_dirty(root, |c| {
            c.fill_rect(root_bounds, Color::rgb(10, 10, 10));
            c.blend_pixel(15, 15, Color::rgb(255, 0, 0), 100);
            c.embed_child(child, child_bounds);
            // Semi-transparent overlay painted above child.
            c.blend_pixel(15, 15, Color::rgb(0, 255, 0), 90);
        })
        .unwrap();

        // Compare against full Frame::record.
        let full = Frame::<32, 0>::record(root_bounds, |c| {
            c.fill_rect(root_bounds, Color::rgb(10, 10, 10));
            c.blend_pixel(15, 15, Color::rgb(255, 0, 0), 100);
            c.fill_rect(child_bounds, Color::rgb(20, 120, 220));
            c.blend_pixel(15, 15, Color::WHITE, 128);
            c.blend_pixel(28, 28, Color::WHITE, 180);
            c.blend_pixel(15, 15, Color::rgb(0, 255, 0), 90);
        })
        .unwrap();
        for y in (0..40).step_by(8) {
            let rect = IRect::new(0, y, 40, 8);
            let mut a = [Rgb565::BLACK; 320];
            let mut b = a;
            full.replay(&mut StripBuffer::new(rect, &mut a).unwrap());
            pool.replay(root, &mut StripBuffer::new(rect, &mut b).unwrap());
            assert_eq!(a, b);
        }

        // Shrink parent clip bounds: child must be clipped to the new parent bounds.
        let clipped_root = IRect::new(0, 0, 20, 20);
        pool.set_bounds(root, clipped_root);
        assert!(pool.is_dirty(root));
        assert!(!pool.is_dirty(child));
        pool.record_if_dirty(root, |c| {
            c.fill_rect(clipped_root, Color::rgb(10, 10, 10));
            c.embed_child(child, child_bounds);
        })
        .unwrap();
        let rect = IRect::new(0, 0, 20, 20);
        let mut a = [Rgb565::BLACK; 400];
        let mut b = a;
        let full_clipped = Frame::<16, 0>::record(clipped_root, |c| {
            c.fill_rect(clipped_root, Color::rgb(10, 10, 10));
            c.fill_rect(child_bounds, Color::rgb(20, 120, 220));
            c.blend_pixel(15, 15, Color::WHITE, 128);
            c.blend_pixel(28, 28, Color::WHITE, 180);
        })
        .unwrap();
        full_clipped.replay(&mut StripBuffer::new(rect, &mut a).unwrap());
        pool.replay(root, &mut StripBuffer::new(rect, &mut b).unwrap());
        assert_eq!(a, b);
    }
}
