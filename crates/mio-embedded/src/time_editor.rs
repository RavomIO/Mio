//! Segmented hour/minute time editor (`#![no_std]`, zero-heap).
//!
//! Represents time purely as minutes since midnight (`0..=1439`) with no
//! system timezone dependency. Supports empty values (`None`), clamping to
//! `[min, max]` bounds, configurable minute stepping, rotary-encoder segment
//! switching, pending-digit clearing on blur, and edit cancellation.

/// Active editing segment of a [`TimeEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TimeSegment {
    /// Hour segment (`00..=23`).
    #[default]
    Hour,
    /// Minute segment (`00..=59`).
    Minute,
}

impl TimeSegment {
    /// Toggles between [`TimeSegment::Hour`] and [`TimeSegment::Minute`].
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Hour => Self::Minute,
            Self::Minute => Self::Hour,
        }
    }

    /// Moves to the next segment.
    #[inline]
    pub const fn next(self) -> Self {
        self.toggle()
    }

    /// Moves to the previous segment.
    #[inline]
    pub const fn prev(self) -> Self {
        self.toggle()
    }
}

/// Time of day represented as total minutes since midnight (`0..=1439`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TimeValue(u16);

impl TimeValue {
    /// Earliest representable time (`00:00`).
    pub const MIN: Self = Self(0);
    /// Latest representable time (`23:59`).
    pub const MAX: Self = Self(Self::MAX_MINUTES);
    /// Maximum minute index in a day (`23 * 60 + 59 = 1439`).
    pub const MAX_MINUTES: u16 = 23 * 60 + 59;

    /// Creates a [`TimeValue`] from hour (`0..=23`) and minute (`0..=59`).
    #[inline]
    pub const fn from_hm(hour: u8, minute: u8) -> Option<Self> {
        if hour < 24 && minute < 60 {
            Some(Self((hour as u16) * 60 + minute as u16))
        } else {
            None
        }
    }

    /// Creates a [`TimeValue`] from total minutes if within `0..=1439`.
    #[inline]
    pub const fn from_minutes(minutes: u16) -> Option<Self> {
        if minutes <= Self::MAX_MINUTES {
            Some(Self(minutes))
        } else {
            None
        }
    }

    /// Creates a [`TimeValue`] clamping out-of-range minutes to `00:00..=23:59`.
    #[inline]
    pub const fn from_minutes_clamped(minutes: u16) -> Self {
        if minutes > Self::MAX_MINUTES {
            Self::MAX
        } else {
            Self(minutes)
        }
    }

    /// Hour component (`0..=23`).
    #[inline]
    pub const fn hour(self) -> u8 {
        (self.0 / 60) as u8
    }

    /// Minute component (`0..=59`).
    #[inline]
    pub const fn minute(self) -> u8 {
        (self.0 % 60) as u8
    }

    /// Total minutes since midnight (`0..=1439`).
    #[inline]
    pub const fn total_minutes(self) -> u16 {
        self.0
    }

    /// Formats `self` as `"HH:MM"` into `buf` without heap allocation.
    #[inline]
    pub fn format_buf(self, buf: &mut [u8; 5]) -> &str {
        let h = self.hour();
        let m = self.minute();
        buf[0] = b'0' + (h / 10);
        buf[1] = b'0' + (h % 10);
        buf[2] = b':';
        buf[3] = b'0' + (m / 10);
        buf[4] = b'0' + (m % 10);
        // SAFETY: only ASCII digits and ':' are written.
        core::str::from_utf8(buf).unwrap_or("00:00")
    }
}

/// Inclusive `[min, max]` bounds for a [`TimeEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TimeBounds {
    pub min: TimeValue,
    pub max: TimeValue,
}

impl Default for TimeBounds {
    fn default() -> Self {
        Self::FULL_DAY
    }
}

impl TimeBounds {
    /// Full-day bounds (`00:00..=23:59`).
    pub const FULL_DAY: Self = Self {
        min: TimeValue::MIN,
        max: TimeValue::MAX,
    };

    /// Creates bounds, normalizing so `min <= max`.
    #[inline]
    pub const fn new(min: TimeValue, max: TimeValue) -> Self {
        if min.0 <= max.0 {
            Self { min, max }
        } else {
            Self { min: max, max: min }
        }
    }

    /// Clamps `value` into `[self.min, self.max]`.
    #[inline]
    pub const fn clamp(self, value: TimeValue) -> TimeValue {
        if value.0 < self.min.0 {
            self.min
        } else if value.0 > self.max.0 {
            self.max
        } else {
            value
        }
    }
}

/// Error returned when a non-decimal digit (`> 9`) is pushed to [`TimeEditor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct InvalidDigit;

/// Segmented hour/minute time editor state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TimeEditor {
    value: Option<TimeValue>,
    draft: Option<TimeValue>,
    segment: TimeSegment,
    bounds: TimeBounds,
    step_minutes: u16,
    pending_digit: Option<u8>,
    editing: bool,
}

impl Default for TimeEditor {
    fn default() -> Self {
        Self::new(None, TimeBounds::FULL_DAY, 1)
    }
}

impl TimeEditor {
    /// Creates a new [`TimeEditor`] clamped to `bounds`.
    /// `step_minutes` is clamped to at least `1`.
    #[inline]
    pub const fn new(value: Option<TimeValue>, bounds: TimeBounds, step_minutes: u16) -> Self {
        let clamped = match value {
            Some(v) => Some(bounds.clamp(v)),
            None => None,
        };
        let step = if step_minutes == 0 { 1 } else { step_minutes };
        Self {
            value: clamped,
            draft: clamped,
            segment: TimeSegment::Hour,
            bounds,
            step_minutes: step,
            pending_digit: None,
            editing: false,
        }
    }

    /// Committed value.
    #[inline]
    pub const fn value(&self) -> Option<TimeValue> {
        self.value
    }

    /// Displayed value (active draft while editing, otherwise committed value).
    /// Always clamped to [`Self::bounds`].
    #[inline]
    pub const fn display_value(&self) -> Option<TimeValue> {
        let raw = if self.editing { self.draft } else { self.value };
        match raw {
            Some(v) => Some(self.bounds.clamp(v)),
            None => None,
        }
    }

    /// Semantic / screen-reader value. Always matches [`Self::display_value`].
    #[inline]
    pub const fn semantic_value(&self) -> Option<TimeValue> {
        self.display_value()
    }

    /// Current active segment.
    #[inline]
    pub const fn segment(&self) -> TimeSegment {
        self.segment
    }

    /// Configured bounds.
    #[inline]
    pub const fn bounds(&self) -> TimeBounds {
        self.bounds
    }

    /// Configured minute step (`>= 1`).
    #[inline]
    pub const fn step_minutes_value(&self) -> u16 {
        self.step_minutes
    }

    /// Whether the editor is currently in editing mode.
    #[inline]
    pub const fn is_editing(&self) -> bool {
        self.editing
    }

    /// Whether an incomplete single-digit entry is buffered.
    #[inline]
    pub const fn has_pending_digit(&self) -> bool {
        self.pending_digit.is_some()
    }

    /// Starts editing from the current committed value, clearing any stale digit.
    #[inline]
    pub fn begin_edit(&mut self) {
        self.editing = true;
        self.draft = self.value;
        self.pending_digit = None;
    }

    /// Blurs the editor: clears any incomplete digit sequence, clamps and
    /// commits the draft to the committed value, and exits editing mode.
    #[inline]
    pub fn blur(&mut self) -> Option<TimeValue> {
        self.pending_digit = None;
        if self.editing {
            self.value = self.draft.map(|v| self.bounds.clamp(v));
            self.draft = self.value;
            self.editing = false;
        }
        self.value
    }

    /// Cancels editing: clears any incomplete digit sequence, discards draft
    /// changes, restores the committed value, and exits editing mode.
    #[inline]
    pub fn cancel(&mut self) {
        self.pending_digit = None;
        self.draft = self.value;
        self.editing = false;
    }

    /// Clears the active value to `None` and clears any pending digit.
    #[inline]
    pub fn clear(&mut self) {
        self.pending_digit = None;
        if self.editing {
            self.draft = None;
        } else {
            self.value = None;
            self.draft = None;
        }
    }

    /// Explicitly sets the active segment, clearing any pending digit.
    #[inline]
    pub fn set_segment(&mut self, segment: TimeSegment) {
        if self.segment != segment {
            self.segment = segment;
            self.pending_digit = None;
        }
    }

    /// Advances to the next segment (encoder switch), clearing any pending digit.
    #[inline]
    pub fn next_segment(&mut self) {
        self.segment = self.segment.next();
        self.pending_digit = None;
    }

    /// Moves to the previous segment (encoder switch), clearing any pending digit.
    #[inline]
    pub fn prev_segment(&mut self) {
        self.segment = self.segment.prev();
        self.pending_digit = None;
    }

    /// Steps the time value by `steps * step_minutes`, clamped to bounds.
    /// If the editor is empty (`None`), starts from `bounds.min`.
    #[inline]
    pub fn step(&mut self, steps: i32) -> Option<TimeValue> {
        self.pending_digit = None;
        let current = self.display_value().unwrap_or(self.bounds.min);
        let delta = steps.saturating_mul(self.step_minutes as i32);
        let next_raw = (current.total_minutes() as i32)
            .saturating_add(delta)
            .clamp(0, TimeValue::MAX_MINUTES as i32) as u16;
        let next = self.bounds.clamp(TimeValue::from_minutes_clamped(next_raw));
        self.write_active(Some(next));
        Some(next)
    }

    /// Steps the currently focused segment by `delta` (`+1` / `-1` hours or
    /// `delta * step_minutes` for minutes), clamped to bounds.
    #[inline]
    pub fn step_segment(&mut self, delta: i32) -> Option<TimeValue> {
        self.pending_digit = None;
        let current = self.display_value().unwrap_or(self.bounds.min);
        let raw_delta = match self.segment {
            TimeSegment::Hour => delta.saturating_mul(60),
            TimeSegment::Minute => delta.saturating_mul(self.step_minutes as i32),
        };
        let next_raw = (current.total_minutes() as i32)
            .saturating_add(raw_delta)
            .clamp(0, TimeValue::MAX_MINUTES as i32) as u16;
        let next = self.bounds.clamp(TimeValue::from_minutes_clamped(next_raw));
        self.write_active(Some(next));
        Some(next)
    }

    /// Handles a numeric digit (`0..=9`) for the active segment.
    /// Returns `Err(InvalidDigit)` if `digit > 9`.
    /// Out-of-range composed values are clamped to `[bounds.min, bounds.max]`.
    pub fn push_digit(&mut self, digit: u8) -> Result<Option<TimeValue>, InvalidDigit> {
        if digit > 9 {
            return Err(InvalidDigit);
        }
        if !self.editing {
            self.begin_edit();
        }
        let base = self.draft.unwrap_or(self.bounds.min);
        let (composed, next_pending) = match self.pending_digit.take() {
            Some(first) => (first.saturating_mul(10).saturating_add(digit), None),
            None => (digit, Some(digit)),
        };
        self.pending_digit = next_pending;

        let candidate = match self.segment {
            TimeSegment::Hour => {
                let h = composed.min(23);
                TimeValue::from_hm(h, base.minute()).unwrap_or(self.bounds.max)
            }
            TimeSegment::Minute => {
                let m = composed.min(59);
                TimeValue::from_hm(base.hour(), m).unwrap_or(self.bounds.max)
            }
        };
        let clamped = self.bounds.clamp(candidate);
        self.draft = Some(clamped);
        Ok(Some(clamped))
    }

    /// Formats the displayed time into `buf` as `"HH:MM"`, or `"--:--"` when empty.
    #[inline]
    pub fn format_display<'a>(&self, buf: &'a mut [u8; 5]) -> &'a str {
        match self.display_value() {
            Some(v) => v.format_buf(buf),
            None => {
                *buf = *b"--:--";
                core::str::from_utf8(buf).unwrap_or("--:--")
            }
        }
    }

    #[inline]
    fn write_active(&mut self, next: Option<TimeValue>) {
        if self.editing {
            self.draft = next;
        } else {
            self.value = next;
            self.draft = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_values_and_format() {
        let mut buf = [0u8; 5];
        let min = TimeValue::from_hm(0, 0).unwrap();
        let max = TimeValue::from_hm(23, 59).unwrap();
        assert_eq!(min.total_minutes(), 0);
        assert_eq!(max.total_minutes(), 1439);
        assert_eq!(min.format_buf(&mut buf), "00:00");
        assert_eq!(max.format_buf(&mut buf), "23:59");
        assert_eq!(TimeValue::from_hm(24, 0), None);
        assert_eq!(TimeValue::from_hm(12, 60), None);
        assert_eq!(TimeValue::from_minutes(1440), None);
    }

    #[test]
    fn empty_value_display() {
        let mut buf = [0u8; 5];
        let editor = TimeEditor::default();
        assert_eq!(editor.value(), None);
        assert_eq!(editor.display_value(), None);
        assert_eq!(editor.semantic_value(), None);
        assert_eq!(editor.format_display(&mut buf), "--:--");
    }

    #[test]
    fn step_15_minutes_and_clamping() {
        let bounds = TimeBounds::new(
            TimeValue::from_hm(0, 0).unwrap(),
            TimeValue::from_hm(23, 59).unwrap(),
        );
        let mut editor = TimeEditor::new(TimeValue::from_hm(23, 45), bounds, 15);
        editor.begin_edit();

        // 23:45 + 15 -> clamped to 23:59
        let v = editor.step(1).unwrap();
        assert_eq!(v, TimeValue::from_hm(23, 59).unwrap());
        assert_eq!(editor.display_value(), editor.semantic_value());

        // Further stepping stays at 23:59
        let v = editor.step(1).unwrap();
        assert_eq!(v, TimeValue::from_hm(23, 59).unwrap());

        // Stepping below 00:00 clamps to 00:00
        let v = editor.step(-200).unwrap();
        assert_eq!(v, TimeValue::from_hm(0, 0).unwrap());
        assert_eq!(editor.display_value(), editor.semantic_value());
    }

    #[test]
    fn blur_clears_pending_digit_and_syncs_values() {
        let bounds = TimeBounds::new(
            TimeValue::from_hm(8, 0).unwrap(),
            TimeValue::from_hm(18, 0).unwrap(),
        );
        let mut editor = TimeEditor::new(TimeValue::from_hm(9, 30), bounds, 15);
        editor.begin_edit();

        // Enter single digit '1' in Hour segment (pending digit kept).
        assert_eq!(editor.push_digit(1), Ok(Some(TimeValue::from_hm(8, 0).unwrap())));
        assert!(editor.has_pending_digit());

        // Blur commits clamped draft and clears pending digit.
        let committed = editor.blur();
        assert!(!editor.has_pending_digit());
        assert!(!editor.is_editing());
        assert_eq!(committed, editor.value());
        assert_eq!(editor.display_value(), editor.value());
        assert_eq!(editor.semantic_value(), editor.value());

        // Re-editing must not concatenate the old '1' with '2' (should be 02 clamped to 08:00, not 12:00).
        editor.begin_edit();
        assert_eq!(editor.push_digit(2), Ok(Some(TimeValue::from_hm(8, 0).unwrap())));
        assert_eq!(editor.display_value(), Some(TimeValue::from_hm(8, 0).unwrap()));
        assert_eq!(editor.semantic_value(), Some(TimeValue::from_hm(8, 0).unwrap()));
    }

    #[test]
    fn out_of_bounds_digit_input_and_cancel() {
        let bounds = TimeBounds::FULL_DAY;
        let mut editor = TimeEditor::new(TimeValue::from_hm(10, 15), bounds, 15);
        editor.begin_edit();

        // Reject non-digit
        assert_eq!(editor.push_digit(10), Err(InvalidDigit));

        // Out-of-bounds hour '99' clamps to 23
        assert_eq!(editor.push_digit(9), Ok(Some(TimeValue::from_hm(9, 15).unwrap())));
        assert_eq!(editor.push_digit(9), Ok(Some(TimeValue::from_hm(23, 15).unwrap())));

        // Cancel restores committed value and clears pending digit
        editor.cancel();
        assert!(!editor.is_editing());
        assert!(!editor.has_pending_digit());
        assert_eq!(editor.value(), Some(TimeValue::from_hm(10, 15).unwrap()));
        assert_eq!(editor.display_value(), Some(TimeValue::from_hm(10, 15).unwrap()));
        assert_eq!(editor.semantic_value(), Some(TimeValue::from_hm(10, 15).unwrap()));
    }

    #[test]
    fn encoder_segment_switch_clears_pending_digit() {
        let mut editor = TimeEditor::new(TimeValue::from_hm(10, 0), TimeBounds::FULL_DAY, 15);
        editor.begin_edit();
        assert_eq!(editor.segment(), TimeSegment::Hour);

        editor.push_digit(1).unwrap();
        assert!(editor.has_pending_digit());

        editor.next_segment();
        assert_eq!(editor.segment(), TimeSegment::Minute);
        assert!(!editor.has_pending_digit());

        editor.push_digit(4).unwrap();
        editor.push_digit(5).unwrap();
        assert_eq!(editor.display_value(), Some(TimeValue::from_hm(1, 45).unwrap()));

        editor.prev_segment();
        assert_eq!(editor.segment(), TimeSegment::Hour);
    }
}
