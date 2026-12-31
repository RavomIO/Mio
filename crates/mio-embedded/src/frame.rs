//! Optional bounded display list for laying out a scene once per frame.
use crate::pixel::Pixel;
use crate::{Canvas, Color, IRect, StripBuffer};

/// Maximum number of identifiable widget subtrees recorded per [`Frame`].
const MAX_SUBTREES: usize = 32;

/// Maximum nesting depth of active subtrees during recording.
const MAX_SUBTREE_DEPTH: usize = 16;

/// Caller-assigned identifier for a recordable widget subtree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NodeId(pub u32);

/// Controls which layers are included when exporting a recorded subtree snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SnapshotOptions {
    /// Include commands recorded by descendant nodes inside this subtree.
    pub include_children: bool,
    /// Include ancestor background commands recorded before this subtree at a shallower depth.
    pub include_parent_bg: bool,
    /// Outward padding in physical pixels around the subtree bounds (e.g. for drop shadows).
    pub shadow_pad: i32,
    /// Optional clear color written to the buffer before replaying the subtree.
    pub clear_color: Option<Color>,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            include_children: true,
            include_parent_bg: false,
            shadow_pad: 0,
            clear_color: None,
        }
    }
}

/// Bounds and pixel requirement returned by subtree snapshot queries and exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SnapshotInfo {
    pub bounds: IRect,
    pub required_pixels: usize,
}

/// Error returned when a subtree snapshot cannot be exported into a caller buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SnapshotError {
    /// The requested [`NodeId`] was not recorded in this [`Frame`].
    NodeNotFound,
    /// The computed snapshot bounds are empty after clamping to the frame bounds.
    EmptyBounds,
    /// The caller-provided buffer is too small to hold the snapshot.
    BufferTooSmall {
        required_pixels: usize,
        provided_pixels: usize,
    },
}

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
    owner: Option<NodeId>,
    depth: u8,
}

#[derive(Clone, Copy)]
struct SubtreeSpan {
    id: NodeId,
    start_cmd: usize,
    end_cmd: usize,
    depth: u8,
    direct_bounds: IRect,
    subtree_bounds: IRect,
}

impl SubtreeSpan {
    const EMPTY: Self = Self {
        id: NodeId(0),
        start_cmd: 0,
        end_cmd: 0,
        depth: 0,
        direct_bounds: IRect::EMPTY,
        subtree_bounds: IRect::EMPTY,
    };
}

/// Recording failed. No partial list is returned. The closure's side effects are not rolled back.
#[derive(Debug, PartialEq, Eq)]
pub enum CapacityError {
    Commands,
    MaskBytes,
    Subtrees,
}

/// Caller-budgeted storage: N commands and B bytes of owned packed masks. No heap.
pub struct Frame<const N: usize, const B: usize> {
    bounds: IRect,
    commands: [Command; N],
    count: usize,
    masks: [u8; B],
    used: usize,
    subtrees: [SubtreeSpan; MAX_SUBTREES],
    subtree_count: usize,
}

impl<const N: usize, const B: usize> Frame<N, B> {
    /// Run layout once. Keep input handling separate if a fallback redraw may be needed.
    pub fn record(
        bounds: IRect,
        draw: impl FnOnce(&mut dyn Canvas),
    ) -> Result<Self, CapacityError> {
        let mut frame = Self::empty(bounds);
        let mut recorder = Recorder {
            frame: &mut frame,
            error: None,
            current_owner: None,
            current_depth: 0,
        };
        draw(&mut recorder);
        if let Some(error) = recorder.error {
            return Err(error);
        }
        Ok(frame)
    }

    /// Record a frame with identifiable widget subtrees for local snapshot export.
    pub fn record_with_subtrees(
        bounds: IRect,
        draw: impl FnOnce(&mut SubtreeRecorder<'_, N, B>),
    ) -> Result<Self, CapacityError> {
        let mut frame = Self::empty(bounds);
        let mut recorder = SubtreeRecorder {
            frame: &mut frame,
            error: None,
            stack: [0; MAX_SUBTREE_DEPTH],
            depth: 0,
        };
        draw(&mut recorder);
        while recorder.depth > 0 {
            recorder.end_node();
        }
        if let Some(error) = recorder.error {
            return Err(error);
        }
        Ok(frame)
    }

    fn empty(bounds: IRect) -> Self {
        Self {
            bounds,
            commands: [Command {
                rect: IRect::EMPTY,
                color: Color::BLACK,
                op: Op::Fill,
                owner: None,
                depth: 0,
            }; N],
            count: 0,
            masks: [0; B],
            used: 0,
            subtrees: [SubtreeSpan::EMPTY; MAX_SUBTREES],
            subtree_count: 0,
        }
    }

    /// Commands and mask bytes populated by this scene.
    pub fn usage(&self) -> (usize, usize) {
        (self.count, self.used)
    }

    /// Query the bounds and pixel count required to snapshot `id` with `options`.
    pub fn snapshot_info(
        &self,
        id: NodeId,
        options: SnapshotOptions,
    ) -> Result<SnapshotInfo, SnapshotError> {
        let span = self.find_subtree(id).ok_or(SnapshotError::NodeNotFound)?;
        let raw_bounds = if options.include_children {
            span.subtree_bounds
        } else {
            span.direct_bounds
        };
        if raw_bounds.is_empty() {
            return Err(SnapshotError::EmptyBounds);
        }
        let pad = options.shadow_pad.max(0);
        let expanded = IRect {
            x0: raw_bounds.x0.saturating_sub(pad),
            y0: raw_bounds.y0.saturating_sub(pad),
            x1: raw_bounds.x1.saturating_add(pad),
            y1: raw_bounds.y1.saturating_add(pad),
        };
        let bounds = expanded.intersect(self.bounds);
        if bounds.is_empty() {
            return Err(SnapshotError::EmptyBounds);
        }
        let required_pixels = (bounds.width() as usize)
            .checked_mul(bounds.height() as usize)
            .ok_or(SnapshotError::EmptyBounds)?;
        Ok(SnapshotInfo {
            bounds,
            required_pixels,
        })
    }

    /// Export the recorded subtree `id` into a caller-owned reusable pixel buffer.
    ///
    /// Replays only the matching recorded commands in painter order, so sibling occlusion
    /// is excluded and no input actions are executed.
    pub fn snapshot_subtree<P: Pixel>(
        &self,
        id: NodeId,
        options: SnapshotOptions,
        buf: &mut [P],
    ) -> Result<SnapshotInfo, SnapshotError> {
        let span = self.find_subtree(id).ok_or(SnapshotError::NodeNotFound)?;
        let info = self.snapshot_info(id, options)?;
        if buf.len() < info.required_pixels {
            return Err(SnapshotError::BufferTooSmall {
                required_pixels: info.required_pixels,
                provided_pixels: buf.len(),
            });
        }
        let mut strip = StripBuffer::new(info.bounds, buf).ok_or(SnapshotError::EmptyBounds)?;
        if let Some(color) = options.clear_color {
            strip.clear(color);
        }
        for (idx, cmd) in self.commands[..self.count].iter().enumerate() {
            if cmd.rect.intersect(info.bounds).is_empty() {
                continue;
            }
            let in_span = idx >= span.start_cmd && idx < span.end_cmd;
            let is_self = in_span && cmd.owner == Some(id);
            let is_child = in_span && cmd.owner != Some(id);
            let is_parent_bg = idx < span.start_cmd && cmd.depth < span.depth;
            if is_self
                || (options.include_children && is_child)
                || (options.include_parent_bg && is_parent_bg)
            {
                self.replay_cmd(cmd, &mut strip);
            }
        }
        Ok(info)
    }

    fn find_subtree(&self, id: NodeId) -> Option<SubtreeSpan> {
        self.subtrees[..self.subtree_count]
            .iter()
            .copied()
            .find(|s| s.id == id)
    }

    /// Replay in painter order onto a strip or page inside the recorded bounds.
    pub fn replay(&self, canvas: &mut dyn Canvas) {
        let clip = canvas.clip_rect();
        assert_eq!(clip.intersect(self.bounds), clip);
        for cmd in &self.commands[..self.count] {
            if cmd.rect.intersect(clip).is_empty() {
                continue;
            }
            self.replay_cmd(cmd, canvas);
        }
    }

    #[inline]
    fn replay_cmd(&self, cmd: &Command, canvas: &mut dyn Canvas) {
        let r = cmd.rect;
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

struct Recorder<'a, const N: usize, const B: usize> {
    frame: &'a mut Frame<N, B>,
    error: Option<CapacityError>,
    current_owner: Option<NodeId>,
    current_depth: u8,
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
        f.commands[f.count] = Command {
            rect,
            color,
            op,
            owner: self.current_owner,
            depth: self.current_depth,
        };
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

/// [`Canvas`] recorder that tracks nested widget subtrees for local snapshot export.
pub struct SubtreeRecorder<'a, const N: usize, const B: usize> {
    frame: &'a mut Frame<N, B>,
    error: Option<CapacityError>,
    stack: [usize; MAX_SUBTREE_DEPTH],
    depth: usize,
}

impl<const N: usize, const B: usize> SubtreeRecorder<'_, N, B> {
    /// Opens a subtree scope tagged with `id`.
    pub fn begin_node(&mut self, id: NodeId) {
        if self.error.is_some() {
            return;
        }
        if self.frame.subtree_count >= MAX_SUBTREES || self.depth >= MAX_SUBTREE_DEPTH {
            self.error = Some(CapacityError::Subtrees);
            return;
        }
        let idx = self.frame.subtree_count;
        let depth = (self.depth + 1) as u8;
        self.frame.subtrees[idx] = SubtreeSpan {
            id,
            start_cmd: self.frame.count,
            end_cmd: self.frame.count,
            depth,
            direct_bounds: IRect::EMPTY,
            subtree_bounds: IRect::EMPTY,
        };
        self.frame.subtree_count += 1;
        self.stack[self.depth] = idx;
        self.depth += 1;
    }

    /// Closes the most recently opened subtree scope.
    pub fn end_node(&mut self) {
        if self.depth == 0 {
            return;
        }
        self.depth -= 1;
        let idx = self.stack[self.depth];
        self.frame.subtrees[idx].end_cmd = self.frame.count;
    }

    /// Records `f` inside a subtree scope tagged with `id`.
    pub fn with_node<R>(&mut self, id: NodeId, f: impl FnOnce(&mut Self) -> R) -> R {
        self.begin_node(id);
        let result = f(self);
        self.end_node();
        result
    }

    fn push(&mut self, rect: IRect, color: Color, op: Op) {
        let clipped = rect.intersect(self.frame.bounds);
        if self.error.is_some() || clipped.is_empty() {
            return;
        }
        if self.frame.count == N {
            self.error = Some(CapacityError::Commands);
            return;
        }
        let (owner, depth) = if self.depth > 0 {
            let top = self.stack[self.depth - 1];
            (
                Some(self.frame.subtrees[top].id),
                self.frame.subtrees[top].depth,
            )
        } else {
            (None, 0)
        };
        let count = self.frame.count;
        self.frame.commands[count] = Command {
            rect,
            color,
            op,
            owner,
            depth,
        };
        self.frame.count += 1;
        for s in 0..self.depth {
            let idx = self.stack[s];
            self.frame.subtrees[idx].subtree_bounds =
                self.frame.subtrees[idx].subtree_bounds.union(clipped);
            if s + 1 == self.depth {
                self.frame.subtrees[idx].direct_bounds =
                    self.frame.subtrees[idx].direct_bounds.union(clipped);
            }
        }
    }
}

impl<const N: usize, const B: usize> Canvas for SubtreeRecorder<'_, N, B> {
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
    fn subtree_snapshot_matches_standalone_and_excludes_siblings() {
        let bounds = IRect::new(0, 0, 32, 24);
        let parent_id = NodeId(1);
        let child_id = NodeId(2);
        let sibling_before = NodeId(3);
        let sibling_after = NodeId(4);
        let bg = Color::rgb(10, 20, 30);
        let parent_color = Color::rgb(200, 40, 40);
        let child_color = Color::rgb(40, 200, 40);
        let sibling_color = Color::rgb(40, 40, 220);

        let frame = Frame::<64, 256>::record_with_subtrees(bounds, |c| {
            c.clear(bg);
            c.with_node(sibling_before, |c| {
                // Overlaps parent_id's area but is an earlier sibling.
                c.fill_rect(IRect::new(4, 4, 12, 12), sibling_color);
            });
            c.with_node(parent_id, |c| {
                c.fill_rect(IRect::new(4, 4, 16, 12), parent_color);
                c.with_node(child_id, |c| {
                    c.fill_rect(IRect::new(8, 6, 8, 8), child_color);
                });
            });
            c.with_node(sibling_after, |c| {
                // Overlaps parent_id and child_id as a later sibling.
                c.fill_rect(IRect::new(6, 6, 14, 10), sibling_color);
            });
        })
        .unwrap();

        let opts = SnapshotOptions {
            include_children: true,
            include_parent_bg: false,
            shadow_pad: 0,
            clear_color: Some(Color::BLACK),
        };
        let info = frame.snapshot_info(parent_id, opts).unwrap();
        assert_eq!(info.bounds, IRect::new(4, 4, 16, 12));
        assert_eq!(info.required_pixels, 16 * 12);

        let mut snap = [Rgb565::WHITE; 16 * 12];
        let mut expected = [Rgb565::WHITE; 16 * 12];
        let exported = frame.snapshot_subtree(parent_id, opts, &mut snap).unwrap();
        assert_eq!(exported, info);

        let mut standalone = StripBuffer::new(info.bounds, &mut expected).unwrap();
        standalone.clear(Color::BLACK);
        standalone.fill_rect(IRect::new(4, 4, 16, 12), parent_color);
        standalone.fill_rect(IRect::new(8, 6, 8, 8), child_color);
        assert_eq!(snap, expected);

        // Without children, only the parent's own fill is written.
        let opts_no_children = SnapshotOptions {
            include_children: false,
            include_parent_bg: false,
            shadow_pad: 0,
            clear_color: Some(Color::BLACK),
        };
        frame
            .snapshot_subtree(parent_id, opts_no_children, &mut snap)
            .unwrap();
        let mut standalone_no_children = StripBuffer::new(info.bounds, &mut expected).unwrap();
        standalone_no_children.clear(Color::BLACK);
        standalone_no_children.fill_rect(IRect::new(4, 4, 16, 12), parent_color);
        assert_eq!(snap, expected);

        // With parent bg and shadow padding, the ancestor clear is visible in the border
        // while siblings are still excluded.
        let opts_padded = SnapshotOptions {
            include_children: true,
            include_parent_bg: true,
            shadow_pad: 2,
            clear_color: Some(Color::BLACK),
        };
        let padded_info = frame.snapshot_info(parent_id, opts_padded).unwrap();
        assert_eq!(padded_info.bounds, IRect::new(2, 2, 20, 16));
        let mut padded_snap = [Rgb565::WHITE; 20 * 16];
        let mut padded_expected = [Rgb565::WHITE; 20 * 16];
        frame
            .snapshot_subtree(parent_id, opts_padded, &mut padded_snap)
            .unwrap();
        let mut standalone_padded =
            StripBuffer::new(padded_info.bounds, &mut padded_expected).unwrap();
        standalone_padded.clear(bg);
        standalone_padded.fill_rect(IRect::new(4, 4, 16, 12), parent_color);
        standalone_padded.fill_rect(IRect::new(8, 6, 8, 8), child_color);
        assert_eq!(padded_snap, padded_expected);
    }

    #[test]
    fn subtree_snapshot_buffer_too_small_and_reuse() {
        let bounds = IRect::new(0, 0, 20, 20);
        let id = NodeId(7);
        let frame = Frame::<16, 64>::record_with_subtrees(bounds, |c| {
            c.with_node(id, |c| {
                c.fill_rect(IRect::new(2, 3, 6, 5), Color::WHITE);
            });
        })
        .unwrap();

        let opts = SnapshotOptions::default();
        let mut tiny = [Rgb565::BLACK; 10];
        assert_eq!(
            frame.snapshot_subtree(id, opts, &mut tiny),
            Err(SnapshotError::BufferTooSmall {
                required_pixels: 30,
                provided_pixels: 10,
            })
        );
        assert_eq!(
            frame.snapshot_info(NodeId(99), opts),
            Err(SnapshotError::NodeNotFound)
        );

        let mut reusable = [Rgb565::BLACK; 30];
        for _ in 0..3 {
            let info = frame.snapshot_subtree(id, opts, &mut reusable).unwrap();
            assert_eq!(info.required_pixels, 30);
            assert!(reusable.iter().all(|&p| p == Rgb565::WHITE));
        }
    }
}
