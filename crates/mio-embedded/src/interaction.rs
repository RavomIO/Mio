//! Paired interaction events for composite widgets (`#![no_std]`, zero-heap).
//!
//! Inspired by Jetpack Compose's interaction model, this module pairs press
//! start events with explicit release or cancel events identified by a
//! fixed-size [`InteractionId`]. Multiple presentation layers (such as a
//! composite button's label and icon) observe the same [`InteractionState`]
//! snapshot instead of relying on an un-paired boolean flag.

use core::mem::size_of;

/// Default maximum number of concurrent active press interactions.
pub const MAX_ACTIVE_INTERACTIONS: usize = 4;

/// Fixed-size identifier tying together a paired start and end/cancel event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct InteractionId(pub u32);

/// Paired interaction lifecycle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum InteractionEvent {
    /// A press interaction began.
    PressStart(InteractionId),
    /// A previously started press interaction completed normally.
    PressEnd(InteractionId),
    /// A previously started press interaction was cancelled (e.g. scroll
    /// takeover or widget unmount).
    PressCancel(InteractionId),
}

impl InteractionEvent {
    /// Returns the identifier associated with this event.
    #[inline]
    pub const fn id(self) -> InteractionId {
        match self {
            Self::PressStart(id) | Self::PressEnd(id) | Self::PressCancel(id) => id,
        }
    }
}

/// Read-only feedback snapshot shared across composite widget layers
/// (e.g. button background, icon, and label).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct InteractionState {
    active_presses: u8,
}

impl InteractionState {
    /// Returns `true` while at least one paired press interaction is active.
    #[inline]
    pub const fn is_pressed(self) -> bool {
        self.active_presses > 0
    }

    /// Returns the number of currently active paired press interactions.
    #[inline]
    pub const fn active_presses(self) -> u8 {
        self.active_presses
    }
}

/// Fixed-capacity tracker for paired press interactions.
#[derive(Debug, Clone)]
pub struct InteractionSource<const N: usize = MAX_ACTIVE_INTERACTIONS> {
    slots: [Option<InteractionId>; N],
    next_id: u32,
}

impl<const N: usize> Default for InteractionSource<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> InteractionSource<N> {
    /// Creates an empty interaction source.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            next_id: 1,
        }
    }

    /// Worst-case stack/static storage size in bytes.
    #[inline]
    pub const fn worst_case_bytes() -> usize {
        size_of::<Self>()
    }

    /// Allocates a new [`InteractionId`] and records an active press.
    /// Returns `None` if all `N` slots are currently occupied.
    pub fn begin_press(&mut self) -> Option<InteractionEvent> {
        let idx = self.slots.iter().position(Option::is_none)?;
        let id = self.alloc_id();
        self.slots[idx] = Some(id);
        Some(InteractionEvent::PressStart(id))
    }

    /// Ends a previously started press interaction normally.
    /// Returns `None` if `id` is not active.
    pub fn release_press(&mut self, id: InteractionId) -> Option<InteractionEvent> {
        if self.remove(id) {
            Some(InteractionEvent::PressEnd(id))
        } else {
            None
        }
    }

    /// Cancels a previously started press interaction.
    /// Returns `None` if `id` is not active.
    pub fn cancel_press(&mut self, id: InteractionId) -> Option<InteractionEvent> {
        if self.remove(id) {
            Some(InteractionEvent::PressCancel(id))
        } else {
            None
        }
    }

    /// Cancels every active press interaction, invoking `on_event` for each.
    /// Use this when a scroll container takes over touch input or when the
    /// owning widget is removed/unmounted.
    pub fn cancel_all(&mut self, mut on_event: impl FnMut(InteractionEvent)) {
        for slot in &mut self.slots {
            if let Some(id) = slot.take() {
                on_event(InteractionEvent::PressCancel(id));
            }
        }
    }

    /// Returns the number of currently active press interactions.
    #[inline]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Returns `true` if `id` is currently active.
    #[inline]
    pub fn contains(&self, id: InteractionId) -> bool {
        self.slots.contains(&Some(id))
    }

    /// Returns `true` while at least one press interaction is active.
    #[inline]
    pub fn is_pressed(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    /// Produces a read-only state snapshot shared by multiple visual layers.
    #[inline]
    pub fn state(&self) -> InteractionState {
        let count = self.active_count().min(u8::MAX as usize) as u8;
        InteractionState {
            active_presses: count,
        }
    }

    fn alloc_id(&mut self) -> InteractionId {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        InteractionId(id)
    }

    fn remove(&mut self, id: InteractionId) -> bool {
        if let Some(slot) = self.slots.iter_mut().find(|s| **s == Some(id)) {
            *slot = None;
            true
        } else {
            false
        }
    }
}

/// Ensures interaction events are emitted at most once per frame during
/// multi-strip rendering.
#[derive(Debug, Clone, Copy, Default)]
pub struct StripEventGuard {
    dispatched_in_frame: bool,
}

impl StripEventGuard {
    /// Creates a new guard ready for the next frame.
    #[inline]
    pub const fn new() -> Self {
        Self {
            dispatched_in_frame: false,
        }
    }

    /// Marks the start of a new frame so events can be dispatched once.
    #[inline]
    pub fn begin_frame(&mut self) {
        self.dispatched_in_frame = false;
    }

    /// Executes `f` only if it has not yet run in the current frame.
    /// Returns `true` if `f` was executed.
    #[inline]
    pub fn dispatch_once(&mut self, f: impl FnOnce()) -> bool {
        if self.dispatched_in_frame {
            false
        } else {
            self.dispatched_in_frame = true;
            f();
            true
        }
    }

    /// Resets the guard state.
    #[inline]
    pub fn reset(&mut self) {
        self.dispatched_in_frame = false;
    }
}

/// Shared feedback controller for a composite button (e.g. icon + label).
#[derive(Debug, Clone)]
pub struct CompositeButtonFeedback<const N: usize = MAX_ACTIVE_INTERACTIONS> {
    source: InteractionSource<N>,
    guard: StripEventGuard,
}

impl<const N: usize> Default for CompositeButtonFeedback<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CompositeButtonFeedback<N> {
    /// Creates a new feedback controller.
    #[inline]
    pub const fn new() -> Self {
        Self {
            source: InteractionSource::new(),
            guard: StripEventGuard::new(),
        }
    }

    /// Worst-case storage size in bytes.
    #[inline]
    pub const fn worst_case_bytes() -> usize {
        size_of::<Self>()
    }

    /// Starts a new frame so cross-strip rendering does not duplicate events.
    #[inline]
    pub fn begin_frame(&mut self) {
        self.guard.begin_frame();
    }

    /// Begins a paired press interaction.
    #[inline]
    pub fn begin_press(&mut self) -> Option<InteractionEvent> {
        self.source.begin_press()
    }

    /// Ends a paired press interaction normally.
    #[inline]
    pub fn release_press(&mut self, id: InteractionId) -> Option<InteractionEvent> {
        self.source.release_press(id)
    }

    /// Cancels a single paired press interaction.
    #[inline]
    pub fn cancel_press(&mut self, id: InteractionId) -> Option<InteractionEvent> {
        self.source.cancel_press(id)
    }

    /// Explicitly cancels all active presses when a scroll gesture takes over.
    #[inline]
    pub fn takeover_by_scroll(&mut self, on_event: impl FnMut(InteractionEvent)) {
        self.source.cancel_all(on_event);
    }

    /// Cancels all active presses when the composite button is removed so no
    /// dangling press state remains.
    #[inline]
    pub fn on_unmount(&mut self, on_event: impl FnMut(InteractionEvent)) {
        self.source.cancel_all(on_event);
    }

    /// Dispatches a frame interaction callback at most once across all strips.
    #[inline]
    pub fn dispatch_once_per_frame(&mut self, f: impl FnOnce()) -> bool {
        self.guard.dispatch_once(f)
    }

    /// Returns the shared [`InteractionState`] observed by both label and icon.
    #[inline]
    pub fn state(&self) -> InteractionState {
        self.source.state()
    }

    /// Returns `true` while any press interaction is active.
    #[inline]
    pub fn is_pressed(&self) -> bool {
        self.source.is_pressed()
    }

    /// Returns the number of active press interactions.
    #[inline]
    pub fn active_count(&self) -> usize {
        self.source.active_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_presses_cancel_one_keeps_other_active() {
        let mut src = InteractionSource::<4>::new();

        let e1 = src.begin_press().expect("first press should succeed");
        let e2 = src.begin_press().expect("second press should succeed");
        assert_ne!(e1.id(), e2.id());
        assert_eq!(src.active_count(), 2);
        assert!(src.is_pressed());

        let c1 = src.cancel_press(e1.id()).expect("cancel first should succeed");
        assert_eq!(c1, InteractionEvent::PressCancel(e1.id()));
        assert!(!src.contains(e1.id()));
        assert!(src.contains(e2.id()));
        assert_eq!(src.active_count(), 1);
        assert!(src.state().is_pressed());

        // Cancelling the same id again is a no-op.
        assert_eq!(src.cancel_press(e1.id()), None);

        // Remaining interaction can still be released cleanly.
        let r2 = src
            .release_press(e2.id())
            .expect("release second should succeed");
        assert_eq!(r2, InteractionEvent::PressEnd(e2.id()));
        assert_eq!(src.active_count(), 0);
        assert!(!src.is_pressed());
    }

    #[test]
    fn scroll_takeover_and_unmount_leave_no_dangling_presses() {
        let mut fb = CompositeButtonFeedback::<4>::new();
        let e1 = fb.begin_press().unwrap();
        let e2 = fb.begin_press().unwrap();

        // Both label and icon layers observe the same snapshot.
        let label_state = fb.state();
        let icon_state = fb.state();
        assert_eq!(label_state, icon_state);
        assert!(label_state.is_pressed());
        assert_eq!(label_state.active_presses(), 2);

        let mut cancelled = [None, None];
        let mut idx = 0;
        fb.takeover_by_scroll(|ev| {
            cancelled[idx] = Some(ev);
            idx += 1;
        });
        assert_eq!(idx, 2);
        assert_eq!(cancelled[0], Some(InteractionEvent::PressCancel(e1.id())));
        assert_eq!(cancelled[1], Some(InteractionEvent::PressCancel(e2.id())));
        assert!(!fb.is_pressed());
        assert_eq!(fb.active_count(), 0);

        // Unmount also clears any active press.
        let e3 = fb.begin_press().unwrap();
        let mut unmount_ev = None;
        fb.on_unmount(|ev| unmount_ev = Some(ev));
        assert_eq!(unmount_ev, Some(InteractionEvent::PressCancel(e3.id())));
        assert!(!fb.is_pressed());
        assert_eq!(fb.active_count(), 0);
    }

    #[test]
    fn strip_rendering_does_not_duplicate_events() {
        let mut fb = CompositeButtonFeedback::<4>::new();
        let mut emits = 0usize;

        fb.begin_frame();
        for _strip in 0..4 {
            fb.dispatch_once_per_frame(|| {
                emits += 1;
            });
        }
        assert_eq!(emits, 1);

        fb.begin_frame();
        for _strip in 0..4 {
            fb.dispatch_once_per_frame(|| {
                emits += 1;
            });
        }
        assert_eq!(emits, 2);
    }

    #[test]
    fn worst_case_storage_is_bounded() {
        let src_bytes = InteractionSource::<4>::worst_case_bytes();
        let fb_bytes = CompositeButtonFeedback::<4>::worst_case_bytes();
        assert_eq!(src_bytes, size_of::<InteractionSource<4>>());
        assert_eq!(fb_bytes, size_of::<CompositeButtonFeedback<4>>());
        assert!(src_bytes <= 64);
        assert!(fb_bytes <= 64);
    }
}
