//! Fixed-capacity, zero-heap notification queue with coalescing and severity preemption.
//!
//! Designed for pairing with [`crate::Ui::toast`] on `#![no_std]` targets so concurrent
//! device notifications do not overwrite one another.

use crate::text::FixedText;
use crate::ui::Tone;

/// Maximum UTF-8 byte length stored per toast title.
pub const MAX_TOAST_TITLE_BYTES: usize = 64;

/// Severity level used for preemption and eviction ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ToastSeverity {
    /// Informational, neutral, or success notifications.
    #[default]
    Info = 0,
    /// Non-fatal warnings that preempt [`ToastSeverity::Info`].
    Warning = 1,
    /// Critical alerts that preempt [`ToastSeverity::Info`] and [`ToastSeverity::Warning`].
    Critical = 2,
}

impl ToastSeverity {
    /// Maps a UI [`Tone`] to its default notification severity.
    #[inline]
    pub const fn from_tone(tone: Tone) -> Self {
        match tone {
            Tone::Neutral | Tone::Info | Tone::Success => Self::Info,
            Tone::Warning => Self::Warning,
            Tone::Danger => Self::Critical,
        }
    }
}

/// A single notification entry inside [`ToastQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToastItem {
    /// Optional deduplication/coalescing key.
    pub coalesce_key: Option<u32>,
    /// Visual tone for rendering with [`crate::Ui::toast`].
    pub tone: Tone,
    /// Ordering/preemption severity.
    pub severity: ToastSeverity,
    /// Notification title text (fixed capacity, zero heap).
    pub title: FixedText<MAX_TOAST_TITLE_BYTES>,
    /// Remaining dwell time in milliseconds.
    pub remaining_ms: u32,
    /// Initial dwell time in milliseconds.
    pub duration_ms: u32,
    /// Number of coalesced occurrences represented by this item.
    pub repeat_count: u16,
    /// `true` if this item was previously active and preempted by a higher-severity toast.
    pub preempted: bool,
    /// Monotonic insertion sequence for FIFO tie-breaking among equal severities.
    seq: u32,
}

impl ToastItem {
    /// Returns the title as a `&str`.
    #[inline]
    pub fn title_str(&self) -> &str {
        self.title.as_str()
    }

    /// Returns the monotonic insertion sequence number.
    #[inline]
    pub const fn seq(&self) -> u32 {
        self.seq
    }
}

/// Outcome returned by [`ToastQueue::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PushOutcome {
    /// The notification became the active toast immediately.
    Shown,
    /// The notification was stored in the waiting queue.
    Queued,
    /// The notification merged into an existing active or queued toast with the same key.
    Merged { repeat_count: u16 },
    /// The queue was full and the notification could not evict a lower-severity entry.
    Dropped,
}

/// Cumulative counters for queue activity and drop accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ToastStats {
    /// Total notifications accepted as new active or queued entries.
    pub pushed: u32,
    /// Total notifications merged via `coalesce_key`.
    pub merged: u32,
    /// Total notifications dropped due to full capacity (incoming or evicted).
    pub dropped_full: u32,
    /// Total times an active toast was preempted by a higher-severity toast.
    pub preempted: u32,
    /// Total active toasts that expired naturally via [`ToastQueue::tick`].
    pub expired: u32,
}

/// Fixed-capacity notification queue with coalescing, dwell tracking, and severity preemption.
///
/// `CAP` is the maximum number of *waiting* (queued or preempted) entries held alongside
/// the single active toast, so the queue stores up to `CAP + 1` notifications total without
/// any heap allocation.
#[derive(Debug, Clone)]
pub struct ToastQueue<const CAP: usize> {
    active: Option<ToastItem>,
    queue: [Option<ToastItem>; CAP],
    next_seq: u32,
    stats: ToastStats,
}

impl<const CAP: usize> Default for ToastQueue<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> ToastQueue<CAP> {
    /// Creates an empty toast queue.
    pub const fn new() -> Self {
        Self {
            active: None,
            queue: [None; CAP],
            next_seq: 0,
            stats: ToastStats {
                pushed: 0,
                merged: 0,
                dropped_full: 0,
                preempted: 0,
                expired: 0,
            },
        }
    }

    /// Returns the currently displayed toast, if any.
    #[inline]
    pub const fn active(&self) -> Option<&ToastItem> {
        self.active.as_ref()
    }

    /// Returns the number of waiting (queued or preempted) toasts.
    pub fn queued_len(&self) -> usize {
        self.queue.iter().filter(|slot| slot.is_some()).count()
    }

    /// Returns the total number of live toasts (active + waiting).
    pub fn len(&self) -> usize {
        usize::from(self.active.is_some()) + self.queued_len()
    }

    /// Returns `true` when there is no active toast and no waiting toast.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.queued_len() == 0
    }

    /// Returns cumulative queue statistics.
    #[inline]
    pub const fn stats(&self) -> ToastStats {
        self.stats
    }

    /// Clears the active toast and all waiting entries, preserving cumulative stats.
    pub fn clear(&mut self) {
        self.active = None;
        self.queue.fill(None);
    }

    /// Pushes a new notification into the queue.
    ///
    /// Rules:
    /// - If `coalesce_key` matches the active or a queued toast, the entry is merged in place
    ///   (incrementing `repeat_count`, upgrading severity/tone if higher, and refreshing
    ///   `remaining_ms` to `max(remaining_ms, duration_ms)`).
    /// - If there is no active toast, the new toast becomes active immediately.
    /// - If the new toast has strictly higher [`ToastSeverity`] than the active toast, it
    ///   preempts the active toast; the preempted toast is moved back into the waiting queue
    ///   with its remaining dwell time intact (or dropped if the queue is full of equal or
    ///   higher severity entries).
    /// - Otherwise, the toast is placed into the waiting queue, evicting the lowest-severity
    ///   waiting toast only if the incoming toast has strictly higher severity.
    pub fn push(
        &mut self,
        tone: Tone,
        title: &str,
        duration_ms: u32,
        coalesce_key: Option<u32>,
    ) -> PushOutcome {
        let severity = ToastSeverity::from_tone(tone);

        if let Some(key) = coalesce_key {
            if let Some(active) = &mut self.active
                && active.coalesce_key == Some(key)
            {
                let repeat_count = merge_into(active, tone, severity, title, duration_ms);
                self.stats.merged = self.stats.merged.saturating_add(1);
                return PushOutcome::Merged { repeat_count };
            }
            for slot in &mut self.queue {
                if let Some(item) = slot
                    && item.coalesce_key == Some(key)
                {
                    let repeat_count = merge_into(item, tone, severity, title, duration_ms);
                    self.stats.merged = self.stats.merged.saturating_add(1);
                    return PushOutcome::Merged { repeat_count };
                }
            }
        }

        let item = ToastItem {
            coalesce_key,
            tone,
            severity,
            title: title_from_str(title),
            remaining_ms: duration_ms,
            duration_ms,
            repeat_count: 1,
            preempted: false,
            seq: self.alloc_seq(),
        };

        let Some(current) = self.active else {
            self.active = Some(item);
            self.stats.pushed = self.stats.pushed.saturating_add(1);
            return PushOutcome::Shown;
        };

        if item.severity > current.severity {
            let mut preempted = current;
            preempted.preempted = true;
            self.stats.preempted = self.stats.preempted.saturating_add(1);
            self.insert_waiting(preempted, true);
            self.active = Some(item);
            self.stats.pushed = self.stats.pushed.saturating_add(1);
            return PushOutcome::Shown;
        }

        if self.insert_waiting(item, false) {
            self.stats.pushed = self.stats.pushed.saturating_add(1);
            PushOutcome::Queued
        } else {
            PushOutcome::Dropped
        }
    }

    /// Advances the active toast timer by `dt_ms` milliseconds.
    ///
    /// When the active toast expires, it is replaced by the highest-severity waiting toast
    /// (FIFO by insertion sequence for ties, with previously preempted toasts retaining their
    /// remaining dwell time).
    pub fn tick(&mut self, dt_ms: u32) {
        let Some(active) = &mut self.active else {
            return;
        };
        active.remaining_ms = active.remaining_ms.saturating_sub(dt_ms);
        if active.remaining_ms == 0 {
            self.active = None;
            self.stats.expired = self.stats.expired.saturating_add(1);
            self.promote_next();
        }
    }

    /// Dismisses the active toast immediately and promotes the next waiting toast, if any.
    pub fn dismiss_active(&mut self) -> Option<ToastItem> {
        let dismissed = self.active.take();
        if dismissed.is_some() {
            self.promote_next();
        }
        dismissed
    }

    fn alloc_seq(&mut self) -> u32 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    /// Inserts `item` into the waiting queue. Returns `true` if stored, `false` if dropped.
    fn insert_waiting(&mut self, item: ToastItem, allow_equal_evict: bool) -> bool {
        if let Some(slot) = self.queue.iter_mut().find(|s| s.is_none()) {
            *slot = Some(item);
            return true;
        }

        let Some(victim_idx) = self.lowest_priority_index() else {
            self.stats.dropped_full = self.stats.dropped_full.saturating_add(1);
            return false;
        };
        let Some(victim) = self.queue[victim_idx] else {
            self.queue[victim_idx] = Some(item);
            return true;
        };

        let can_evict = if allow_equal_evict {
            item.severity >= victim.severity
        } else {
            item.severity > victim.severity
        };

        if can_evict {
            self.queue[victim_idx] = Some(item);
            self.stats.dropped_full = self.stats.dropped_full.saturating_add(1);
            true
        } else {
            self.stats.dropped_full = self.stats.dropped_full.saturating_add(1);
            false
        }
    }

    fn lowest_priority_index(&self) -> Option<usize> {
        let mut best: Option<(usize, ToastSeverity, u32)> = None;
        for (idx, slot) in self.queue.iter().enumerate() {
            let Some(item) = slot else { continue };
            match best {
                None => best = Some((idx, item.severity, item.seq)),
                Some((_, sev, seq)) => {
                    if item.severity < sev || (item.severity == sev && item.seq < seq) {
                        best = Some((idx, item.severity, item.seq));
                    }
                }
            }
        }
        best.map(|(idx, _, _)| idx)
    }

    fn promote_next(&mut self) {
        let mut best: Option<(usize, ToastSeverity, bool, u32)> = None;
        for (idx, slot) in self.queue.iter().enumerate() {
            let Some(item) = slot else { continue };
            match best {
                None => best = Some((idx, item.severity, item.preempted, item.seq)),
                Some((_, sev, preempted, seq)) => {
                    let higher = item.severity > sev
                        || (item.severity == sev && item.preempted && !preempted)
                        || (item.severity == sev && item.preempted == preempted && item.seq < seq);
                    if higher {
                        best = Some((idx, item.severity, item.preempted, item.seq));
                    }
                }
            }
        }
        if let Some((idx, _, _, _)) = best {
            self.active = self.queue[idx].take();
        }
    }
}

fn title_from_str(s: &str) -> FixedText<MAX_TOAST_TITLE_BYTES> {
    let mut text = FixedText::new();
    text.push_str(s);
    text
}

fn merge_into(
    target: &mut ToastItem,
    tone: Tone,
    severity: ToastSeverity,
    title: &str,
    duration_ms: u32,
) -> u16 {
    if severity >= target.severity {
        target.severity = severity;
        target.tone = tone;
    }
    if !title.is_empty() {
        target.title = title_from_str(title);
    }
    target.duration_ms = target.duration_ms.max(duration_ms);
    target.remaining_ms = target.remaining_ms.max(duration_ms);
    target.repeat_count = target.repeat_count.saturating_add(1);
    target.repeat_count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_severity_preempts_and_resumes_remaining_time() {
        let mut q: ToastQueue<2> = ToastQueue::new();

        assert_eq!(
            q.push(Tone::Info, "Synced", 1000, Some(1)),
            PushOutcome::Shown
        );
        q.tick(400);
        assert_eq!(q.active().unwrap().remaining_ms, 600);

        // Critical alert preempts active Info toast.
        assert_eq!(
            q.push(Tone::Danger, "Overheat", 500, Some(2)),
            PushOutcome::Shown
        );
        assert_eq!(q.active().unwrap().title_str(), "Overheat");
        assert_eq!(q.active().unwrap().remaining_ms, 500);
        assert_eq!(q.queued_len(), 1);
        assert_eq!(q.stats().preempted, 1);

        // Once the critical alert expires, the Info toast resumes with 600 ms left.
        q.tick(500);
        let resumed = q.active().unwrap();
        assert_eq!(resumed.title_str(), "Synced");
        assert_eq!(resumed.remaining_ms, 600);
        assert!(resumed.preempted);
        assert_eq!(q.stats().expired, 1);

        q.tick(600);
        assert!(q.is_empty());
        assert_eq!(q.stats().expired, 2);
    }

    #[test]
    fn coalesces_duplicate_key_in_active_and_queue() {
        let mut q: ToastQueue<2> = ToastQueue::new();

        assert_eq!(
            q.push(Tone::Info, "Wi-Fi lost", 1000, Some(10)),
            PushOutcome::Shown
        );
        q.tick(300);
        assert_eq!(
            q.push(Tone::Warning, "Wi-Fi unstable", 800, Some(10)),
            PushOutcome::Merged { repeat_count: 2 }
        );
        let active = q.active().unwrap();
        assert_eq!(active.title_str(), "Wi-Fi unstable");
        assert_eq!(active.severity, ToastSeverity::Warning);
        assert_eq!(active.remaining_ms, 800);
        assert_eq!(active.repeat_count, 2);
        assert_eq!(q.stats().merged, 1);

        // Queue a lower-severity item and coalesce it while waiting.
        assert_eq!(
            q.push(Tone::Info, "Sync 1", 500, Some(20)),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(Tone::Info, "Sync 2", 900, Some(20)),
            PushOutcome::Merged { repeat_count: 2 }
        );
        assert_eq!(q.queued_len(), 1);
        assert_eq!(q.stats().merged, 2);

        q.tick(800);
        let next = q.active().unwrap();
        assert_eq!(next.title_str(), "Sync 2");
        assert_eq!(next.repeat_count, 2);
        assert_eq!(next.remaining_ms, 900);
    }

    #[test]
    fn queue_full_drops_lowest_and_tracks_stats() {
        let mut q: ToastQueue<2> = ToastQueue::new();

        assert_eq!(
            q.push(Tone::Info, "Active", 1000, None),
            PushOutcome::Shown
        );
        assert_eq!(
            q.push(Tone::Info, "Q1", 1000, None),
            PushOutcome::Queued
        );
        assert_eq!(
            q.push(Tone::Info, "Q2", 1000, None),
            PushOutcome::Queued
        );

        // Equal severity when full is dropped.
        assert_eq!(
            q.push(Tone::Info, "Q3-drop", 1000, None),
            PushOutcome::Dropped
        );
        assert_eq!(q.stats().dropped_full, 1);

        // Higher severity preempts active; active moves into queue by evicting oldest Info (Q1).
        assert_eq!(
            q.push(Tone::Warning, "Warn", 500, None),
            PushOutcome::Shown
        );
        assert_eq!(q.active().unwrap().title_str(), "Warn");
        assert_eq!(q.stats().preempted, 1);
        assert_eq!(q.stats().dropped_full, 2);

        // When Warn expires, the preempted "Active" resumes ahead of "Q2".
        q.tick(500);
        assert_eq!(q.active().unwrap().title_str(), "Active");
        q.tick(1000);
        assert_eq!(q.active().unwrap().title_str(), "Q2");
    }
}
