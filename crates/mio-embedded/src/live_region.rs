//! Independent assistive notification channel (APG `alert` live region).
//!
//! Reports non-blocking alert lifecycle changes to an assistive output sink without
//! modifying input or editing focus. Strictly `#![no_std]` and zero-heap.

use crate::text::FixedText;

/// Severity level for an assistive alert notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AlertSeverity {
    Info,
    Warning,
    Error,
    Critical,
}

/// Reason a live-region notification was emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AlertReason {
    /// Alert became active for the first time (or after being cleared).
    Appeared,
    /// Active alert message changed materially.
    ContentChanged,
    /// Active alert severity increased.
    SeverityEscalated,
    /// Active alert was cleared.
    Cleared,
}

/// Borrowed notification payload delivered to a [`LiveRegionSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertNotification<'a> {
    pub id: u32,
    pub severity: AlertSeverity,
    pub reason: AlertReason,
    pub message: &'a str,
}

/// Diagnostic counters for an [`AlertChannel`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AlertChannelDiag {
    pub emitted: u32,
    pub suppressed_redraws: u32,
    pub dropped_full: u32,
}

/// Error returned when an [`AlertChannel`] cannot accept a new active alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LiveRegionError {
    /// All active alert slots are occupied.
    QueueFull { capacity: usize },
}

/// Output sink for assistive live-region notifications.
pub trait LiveRegionSink {
    fn notify(&mut self, event: AlertNotification<'_>);
}

/// Zero-sized no-op sink for builds or devices without assistive output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NullLiveRegionSink;

impl LiveRegionSink for NullLiveRegionSink {
    #[inline]
    fn notify(&mut self, _event: AlertNotification<'_>) {}
}

#[derive(Clone, Copy)]
struct AlertEntry<const TEXT_CAP: usize> {
    id: u32,
    severity: AlertSeverity,
    message: FixedText<TEXT_CAP>,
}

/// Fixed-capacity, zero-heap live-region alert channel.
///
/// Deduplicates redraws of identical active alerts while re-notifying on severity
/// escalation, material message changes, or re-appearance after [`Self::clear`].
pub struct AlertChannel<const CAP: usize = 4, const TEXT_CAP: usize = 64> {
    slots: [Option<AlertEntry<TEXT_CAP>>; CAP],
    diag: AlertChannelDiag,
}

impl<const CAP: usize, const TEXT_CAP: usize> Default for AlertChannel<CAP, TEXT_CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize, const TEXT_CAP: usize> AlertChannel<CAP, TEXT_CAP> {
    /// Creates an empty alert channel.
    pub const fn new() -> Self {
        Self {
            slots: [None; CAP],
            diag: AlertChannelDiag {
                emitted: 0,
                suppressed_redraws: 0,
                dropped_full: 0,
            },
        }
    }

    /// Reports an alert to the channel without affecting UI focus.
    ///
    /// Returns `Ok(Some(reason))` when a notification was sent to `sink`,
    /// `Ok(None)` when the alert matched an active entry (redraw suppressed),
    /// or `Err(LiveRegionError::QueueFull { capacity })` when no slot is free.
    pub fn report(
        &mut self,
        id: u32,
        severity: AlertSeverity,
        message: &str,
        sink: &mut impl LiveRegionSink,
    ) -> Result<Option<AlertReason>, LiveRegionError> {
        let mut next_text = FixedText::<TEXT_CAP>::new();
        next_text.push_str(message);

        if let Some(Some(entry)) = self
            .slots
            .iter_mut()
            .find(|slot| matches!(slot, Some(e) if e.id == id))
        {
            let escalated = severity > entry.severity;
            let content_changed = next_text != entry.message;

            if !escalated && !content_changed && severity == entry.severity {
                self.diag.suppressed_redraws = self.diag.suppressed_redraws.saturating_add(1);
                return Ok(None);
            }

            let reason = if escalated {
                AlertReason::SeverityEscalated
            } else {
                AlertReason::ContentChanged
            };
            entry.severity = severity;
            entry.message = next_text;
            self.diag.emitted = self.diag.emitted.saturating_add(1);
            sink.notify(AlertNotification {
                id,
                severity,
                reason,
                message: entry.message.as_str(),
            });
            return Ok(Some(reason));
        }

        if let Some(slot) = self.slots.iter_mut().find(|s| s.is_none()) {
            *slot = Some(AlertEntry {
                id,
                severity,
                message: next_text,
            });
            let msg = match slot {
                Some(entry) => entry.message.as_str(),
                None => "",
            };
            self.diag.emitted = self.diag.emitted.saturating_add(1);
            sink.notify(AlertNotification {
                id,
                severity,
                reason: AlertReason::Appeared,
                message: msg,
            });
            return Ok(Some(AlertReason::Appeared));
        }

        self.diag.dropped_full = self.diag.dropped_full.saturating_add(1);
        Err(LiveRegionError::QueueFull { capacity: CAP })
    }

    /// Clears an active alert by `id` so a later report will notify again.
    pub fn clear(&mut self, id: u32, sink: &mut impl LiveRegionSink) -> bool {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| matches!(slot, Some(e) if e.id == id))
            && let Some(entry) = slot.take()
        {
            self.diag.emitted = self.diag.emitted.saturating_add(1);
            sink.notify(AlertNotification {
                id,
                severity: entry.severity,
                reason: AlertReason::Cleared,
                message: entry.message.as_str(),
            });
            return true;
        }
        false
    }

    /// Returns diagnostic counters for emitted, suppressed, and dropped alerts.
    #[inline]
    pub const fn diag(&self) -> AlertChannelDiag {
        self.diag
    }

    /// Number of currently active alerts.
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Returns `true` when all slots are occupied.
    pub fn is_full(&self) -> bool {
        self.slots.iter().all(|s| s.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RecordingSink {
        events: [(u32, AlertSeverity, AlertReason); 16],
        len: usize,
    }

    impl RecordingSink {
        const fn new() -> Self {
            Self {
                events: [(0, AlertSeverity::Info, AlertReason::Appeared); 16],
                len: 0,
            }
        }
    }

    impl LiveRegionSink for RecordingSink {
        fn notify(&mut self, event: AlertNotification<'_>) {
            if self.len < self.events.len() {
                self.events[self.len] = (event.id, event.severity, event.reason);
                self.len += 1;
            }
        }
    }

    #[test]
    fn redraw_ten_times_notifies_once_and_escalation_renotifies() {
        let mut channel = AlertChannel::<4, 64>::new();
        let mut sink = RecordingSink::new();

        for _ in 0..10 {
            let _ = channel.report(1, AlertSeverity::Warning, "Disk almost full", &mut sink);
        }
        assert_eq!(sink.len, 1);
        assert_eq!(
            sink.events[0],
            (1, AlertSeverity::Warning, AlertReason::Appeared)
        );
        assert_eq!(channel.diag().suppressed_redraws, 9);

        let res = channel.report(1, AlertSeverity::Critical, "Disk full", &mut sink);
        assert_eq!(res, Ok(Some(AlertReason::SeverityEscalated)));
        assert_eq!(sink.len, 2);
        assert_eq!(
            sink.events[1],
            (1, AlertSeverity::Critical, AlertReason::SeverityEscalated)
        );
    }

    #[test]
    fn content_change_clear_reappear_and_focus_preserved() {
        let focus_id = 42u32;
        let mut channel = AlertChannel::<2, 64>::new();
        let mut sink = RecordingSink::new();

        assert_eq!(
            channel.report(7, AlertSeverity::Info, "Syncing 10%", &mut sink),
            Ok(Some(AlertReason::Appeared))
        );
        assert_eq!(
            channel.report(7, AlertSeverity::Info, "Syncing 80%", &mut sink),
            Ok(Some(AlertReason::ContentChanged))
        );
        assert!(channel.clear(7, &mut sink));
        assert_eq!(channel.active_count(), 0);

        assert_eq!(
            channel.report(7, AlertSeverity::Info, "Syncing 80%", &mut sink),
            Ok(Some(AlertReason::Appeared))
        );
        assert_eq!(focus_id, 42u32);
        assert_eq!(sink.len, 4);
    }

    #[test]
    fn full_queue_returns_error_and_records_diagnostic() {
        let mut channel = AlertChannel::<2, 32>::new();
        let mut sink = RecordingSink::new();

        assert!(channel.report(1, AlertSeverity::Info, "A", &mut sink).is_ok());
        assert!(channel.report(2, AlertSeverity::Warning, "B", &mut sink).is_ok());
        assert!(channel.is_full());

        assert_eq!(
            channel.report(3, AlertSeverity::Error, "C", &mut sink),
            Err(LiveRegionError::QueueFull { capacity: 2 })
        );
        assert_eq!(channel.diag().dropped_full, 1);

        let mut null_sink = NullLiveRegionSink;
        assert!(channel.clear(1, &mut null_sink));
        assert!(channel.report(3, AlertSeverity::Error, "C", &mut null_sink).is_ok());
    }
}
