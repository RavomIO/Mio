//! Device settings draft and async confirmation state machine.
//!
//! Tracks the saved device value, local draft edits, in-flight write request ID,
//! and failure state without heap allocation (`#![no_std]`).

/// Reason a device settings write did not complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SettingsError {
    /// Device did not acknowledge before the caller's deadline.
    Timeout,
    /// Link dropped while awaiting confirmation.
    Disconnected,
    /// Device rejected the requested value.
    Rejected,
    /// Value failed device-side validation.
    InvalidValue,
}

/// Lifecycle state of a [`SettingsDraft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SettingsPhase {
    /// Local draft matches the last confirmed saved value.
    Clean,
    /// Local draft differs from the saved value and has not been submitted.
    Dirty,
    /// A write request is in flight awaiting device acknowledgement.
    Pending { request_id: u32 },
    /// The last write attempt failed; the draft value is preserved.
    Failed { error: SettingsError },
}

/// Command emitted when a settings change should be written to the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WriteCommand<T> {
    pub request_id: u32,
    pub value: T,
}

/// Zero-heap state machine for editing a device setting with async confirmation.
///
/// Guarantees:
/// - Repeated [`submit`](Self::submit) calls while pending emit only one command.
/// - Cancelling or submitting an unmodified draft performs zero writes.
/// - Failures and disconnects preserve the draft; reconnect never auto-resends.
/// - Stale or mismatched acknowledgements are ignored and never overwrite newer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SettingsDraft<T> {
    saved: T,
    draft: T,
    phase: SettingsPhase,
    next_request_id: u32,
}

impl<T: Copy + PartialEq> SettingsDraft<T> {
    /// Creates a clean draft initialized to the device's current saved value.
    #[inline]
    pub const fn new(initial: T) -> Self {
        Self {
            saved: initial,
            draft: initial,
            phase: SettingsPhase::Clean,
            next_request_id: 1,
        }
    }

    /// Last value confirmed as saved on the device.
    #[inline]
    pub const fn saved(&self) -> T {
        self.saved
    }

    /// Current local draft value.
    #[inline]
    pub const fn draft(&self) -> T {
        self.draft
    }

    /// Current lifecycle phase.
    #[inline]
    pub const fn phase(&self) -> SettingsPhase {
        self.phase
    }

    /// Returns `true` when a write request is currently awaiting acknowledgement.
    #[inline]
    pub const fn is_pending(&self) -> bool {
        matches!(self.phase, SettingsPhase::Pending { .. })
    }

    /// Returns the active in-flight request ID, if any.
    #[inline]
    pub const fn pending_request_id(&self) -> Option<u32> {
        match self.phase {
            SettingsPhase::Pending { request_id } => Some(request_id),
            _ => None,
        }
    }

    /// Returns `true` when the local draft differs from the saved value.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.draft != self.saved
    }

    /// Updates the local draft value without writing to the device.
    pub fn edit(&mut self, value: T) {
        self.draft = value;
        if !self.is_pending() {
            self.phase = if self.draft == self.saved {
                SettingsPhase::Clean
            } else {
                SettingsPhase::Dirty
            };
        }
    }

    /// Discards local edits and resets the draft back to the saved value (zero writes).
    ///
    /// Returns `true` if the draft or phase changed.
    pub fn cancel(&mut self) -> bool {
        let changed = self.draft != self.saved || self.phase != SettingsPhase::Clean;
        self.draft = self.saved;
        self.phase = SettingsPhase::Clean;
        changed
    }

    /// Requests a device write for the current draft.
    ///
    /// Returns `None` if a request is already pending or if the draft matches
    /// the saved value.
    pub fn submit(&mut self) -> Option<WriteCommand<T>> {
        if self.is_pending() {
            return None;
        }
        if self.draft == self.saved {
            self.phase = SettingsPhase::Clean;
            return None;
        }
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);
        if self.next_request_id == 0 {
            self.next_request_id = 1;
        }
        self.phase = SettingsPhase::Pending { request_id };
        Some(WriteCommand {
            request_id,
            value: self.draft,
        })
    }

    /// Handles a successful device acknowledgement.
    ///
    /// Returns `false` and makes no changes if `request_id` does not match the
    /// active pending request.
    pub fn on_ack_ok(&mut self, request_id: u32, applied: T) -> bool {
        if self.pending_request_id() != Some(request_id) {
            return false;
        }
        self.saved = applied;
        self.phase = if self.draft == self.saved {
            SettingsPhase::Clean
        } else {
            SettingsPhase::Dirty
        };
        true
    }

    /// Handles a failed device acknowledgement, preserving the local draft.
    ///
    /// Returns `false` and makes no changes if `request_id` does not match the
    /// active pending request.
    pub fn on_ack_err(&mut self, request_id: u32, error: SettingsError) -> bool {
        if self.pending_request_id() != Some(request_id) {
            return false;
        }
        self.phase = SettingsPhase::Failed { error };
        true
    }

    /// Marks an in-flight request as disconnected while preserving the draft.
    ///
    /// Returns `true` if a pending request transitioned to [`SettingsPhase::Failed`].
    pub fn on_disconnect(&mut self) -> bool {
        if self.is_pending() {
            self.phase = SettingsPhase::Failed {
                error: SettingsError::Disconnected,
            };
            true
        } else {
            false
        }
    }

    /// Notifies the state machine that the link reconnected.
    ///
    /// Never auto-resends; the caller must explicitly invoke [`submit`](Self::submit).
    #[inline]
    pub fn on_reconnect(&mut self) -> Option<WriteCommand<T>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_submit_while_pending_sends_only_once() {
        let mut s = SettingsDraft::new(50_u8);
        s.edit(80);
        let cmd1 = s.submit().expect("first submit should emit command");
        assert_eq!(cmd1.value, 80);
        assert_eq!(s.phase(), SettingsPhase::Pending { request_id: cmd1.request_id });
        assert_eq!(s.submit(), None, "second submit while pending must be ignored");
        assert_eq!(s.submit(), None, "third submit while pending must be ignored");
    }

    #[test]
    fn cancel_and_unmodified_produce_zero_writes() {
        let mut s = SettingsDraft::new(10_u16);
        assert_eq!(s.submit(), None, "clean state must not write");

        s.edit(25);
        assert!(s.is_dirty());
        assert!(s.cancel());
        assert_eq!(s.draft(), 10);
        assert_eq!(s.saved(), 10);
        assert_eq!(s.phase(), SettingsPhase::Clean);
        assert_eq!(s.submit(), None, "cancelled draft must not write");

        s.edit(25);
        s.edit(10);
        assert_eq!(s.phase(), SettingsPhase::Clean);
        assert_eq!(s.submit(), None, "edited back to saved value must not write");
    }

    #[test]
    fn failure_preserves_draft_and_reconnect_does_not_auto_resend() {
        let mut s = SettingsDraft::new(30_u8);
        s.edit(60);
        let cmd = s.submit().unwrap();
        assert!(s.on_ack_err(cmd.request_id, SettingsError::Timeout));
        assert_eq!(s.saved(), 30);
        assert_eq!(s.draft(), 60);
        assert_eq!(
            s.phase(),
            SettingsPhase::Failed {
                error: SettingsError::Timeout
            }
        );

        assert_eq!(s.on_reconnect(), None, "reconnect must not auto-resend");
        assert_eq!(s.draft(), 60);
        assert_eq!(
            s.phase(),
            SettingsPhase::Failed {
                error: SettingsError::Timeout
            }
        );

        let retry = s.submit().expect("explicit retry should emit command");
        assert_ne!(retry.request_id, cmd.request_id);
        assert_eq!(retry.value, 60);
        assert!(s.on_ack_ok(retry.request_id, 60));
        assert_eq!(s.saved(), 60);
        assert_eq!(s.phase(), SettingsPhase::Clean);
    }

    #[test]
    fn disconnect_marks_pending_failed_and_preserves_draft() {
        let mut s = SettingsDraft::new(1_u8);
        s.edit(2);
        let cmd = s.submit().unwrap();
        assert!(s.on_disconnect());
        assert_eq!(s.saved(), 1);
        assert_eq!(s.draft(), 2);
        assert_eq!(
            s.phase(),
            SettingsPhase::Failed {
                error: SettingsError::Disconnected
            }
        );
        assert_eq!(s.on_reconnect(), None);
        assert!(!s.on_ack_ok(cmd.request_id, 2), "late ack after disconnect must be ignored");
        assert_eq!(s.saved(), 1);
    }

    #[test]
    fn stale_ack_does_not_overwrite_newer_value() {
        let mut s = SettingsDraft::new(0_i32);
        s.edit(10);
        let req1 = s.submit().unwrap();
        assert!(s.on_ack_ok(req1.request_id, 10));

        s.edit(20);
        let req2 = s.submit().unwrap();
        // Stale ack from req1 arrives while req2 is pending.
        assert!(!s.on_ack_ok(req1.request_id, 10));
        assert!(!s.on_ack_err(req1.request_id, SettingsError::Rejected));
        assert_eq!(s.phase(), SettingsPhase::Pending { request_id: req2.request_id });
        assert_eq!(s.draft(), 20);

        assert!(s.on_ack_ok(req2.request_id, 20));
        assert_eq!(s.saved(), 20);
        assert_eq!(s.phase(), SettingsPhase::Clean);

        // Very late duplicate ack for req1 must not revert saved value.
        assert!(!s.on_ack_ok(req1.request_id, 10));
        assert_eq!(s.saved(), 20);
    }

    #[test]
    fn edit_during_pending_stays_dirty_after_ack() {
        let mut s = SettingsDraft::new(10_u8);
        s.edit(20);
        let req1 = s.submit().unwrap();
        s.edit(30);
        assert_eq!(s.phase(), SettingsPhase::Pending { request_id: req1.request_id });
        assert!(s.on_ack_ok(req1.request_id, 20));
        assert_eq!(s.saved(), 20);
        assert_eq!(s.draft(), 30);
        assert_eq!(s.phase(), SettingsPhase::Dirty);
    }
}
