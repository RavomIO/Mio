//! Semantic model for bounded gauges and telemetry bars (WAI-ARIA APG `meter`).
//!
//! Sharing a bar or arc renderer with task progress indicators must not erase the
//! distinction between a measured quantity ([`RangeRole::Meter`]) and task
//! completion ([`RangeRole::Progress`]).

use core::fmt::{self, Write};

/// Accessible semantic role for a bounded bar or gauge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RangeRole {
    /// Known-range measurement (temperature, battery, RSSI, voltage).
    Meter,
    /// Task completion progress (download, flash, calibration).
    Progress,
}

impl RangeRole {
    /// Returns the WAI-ARIA role name for this control.
    #[inline]
    pub const fn as_aria_role(self) -> &'static str {
        match self {
            Self::Meter => "meter",
            Self::Progress => "progressbar",
        }
    }
}

/// Validity state of a bounded meter reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MeterStatus {
    /// Reading is available and within `[min, max]`.
    Valid,
    /// Reading is below `min` (clamped visually, never treated as complete).
    BelowMin,
    /// Reading is above `max` (clamped visually, never treated as complete).
    AboveMax,
    /// Range is degenerate or inverted (`min >= max`).
    InvalidRange,
    /// Sensor or data source is disconnected / unavailable.
    Disconnected,
}

impl MeterStatus {
    /// Returns `true` only when the reading is available and inside `[min, max]`.
    #[inline]
    pub const fn is_valid(self) -> bool {
        matches!(self, Self::Valid)
    }
}

/// Bounded meter specification with explicit range, unit, and optional reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeterSpec<'a> {
    pub label: &'a str,
    pub unit: &'a str,
    pub min: i32,
    pub max: i32,
    /// `None` represents a disconnected sensor or unavailable reading.
    pub value: Option<i32>,
}

impl<'a> MeterSpec<'a> {
    /// Creates a meter specification with a present reading.
    #[inline]
    pub const fn new(label: &'a str, unit: &'a str, min: i32, max: i32, value: i32) -> Self {
        Self {
            label,
            unit,
            min,
            max,
            value: Some(value),
        }
    }

    /// Creates a meter specification for a disconnected or unavailable sensor.
    #[inline]
    pub const fn disconnected(label: &'a str, unit: &'a str, min: i32, max: i32) -> Self {
        Self {
            label,
            unit,
            min,
            max,
            value: None,
        }
    }

    /// Evaluates the validity status of this meter reading.
    #[inline]
    pub const fn status(self) -> MeterStatus {
        if self.min >= self.max {
            return MeterStatus::InvalidRange;
        }
        match self.value {
            None => MeterStatus::Disconnected,
            Some(v) if v < self.min => MeterStatus::BelowMin,
            Some(v) if v > self.max => MeterStatus::AboveMax,
            Some(_) => MeterStatus::Valid,
        }
    }

    /// Returns the reading clamped to `[min, max]`, or `None` if disconnected or range is invalid.
    #[inline]
    pub const fn clamped_value(self) -> Option<i32> {
        if self.min >= self.max {
            return None;
        }
        match self.value {
            None => None,
            Some(v) if v < self.min => Some(self.min),
            Some(v) if v > self.max => Some(self.max),
            Some(v) => Some(v),
        }
    }

    /// Maps the clamped reading in `[min, max]` to `0..=100` for visual rendering.
    ///
    /// Invalid ranges and disconnected sensors map to `0` so they never render as full/complete.
    #[inline]
    pub const fn visual_percent(self) -> u8 {
        let Some(v) = self.clamped_value() else {
            return 0;
        };
        let span = (self.max as i64) - (self.min as i64);
        let offset = (v as i64) - (self.min as i64);
        ((offset * 100) / span) as u8
    }

    /// Exports semantic metadata with [`RangeRole::Meter`] and `is_complete = false`.
    #[inline]
    pub const fn semantics(self) -> RangeSemantics<'a> {
        RangeSemantics {
            role: RangeRole::Meter,
            label: self.label,
            unit: self.unit,
            min: self.min,
            max: self.max,
            value: self.value,
            status: self.status(),
            visual_percent: self.visual_percent(),
            is_complete: false,
        }
    }

    /// Writes a human-readable reading that preserves the unit across all states.
    pub fn write_reading(&self, out: &mut impl Write) -> fmt::Result {
        match self.status() {
            MeterStatus::InvalidRange => {
                if self.unit.is_empty() {
                    out.write_str("err")
                } else {
                    write!(out, "err {}", self.unit)
                }
            }
            MeterStatus::Disconnected => {
                if self.unit.is_empty() {
                    out.write_str("--")
                } else {
                    write!(out, "-- {}", self.unit)
                }
            }
            MeterStatus::BelowMin => {
                let v = self.value.unwrap_or(self.min);
                if self.unit.is_empty() {
                    write!(out, "{v} (<min)")
                } else {
                    write!(out, "{v}{} (<min)", self.unit)
                }
            }
            MeterStatus::AboveMax => {
                let v = self.value.unwrap_or(self.max);
                if self.unit.is_empty() {
                    write!(out, "{v} (>max)")
                } else {
                    write!(out, "{v}{} (>max)", self.unit)
                }
            }
            MeterStatus::Valid => {
                let v = self.value.unwrap_or(self.min);
                write!(out, "{v}{}", self.unit)
            }
        }
    }
}

/// Exported accessibility semantics shared by gauges, telemetry bars, and progress bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeSemantics<'a> {
    pub role: RangeRole,
    pub label: &'a str,
    pub unit: &'a str,
    pub min: i32,
    pub max: i32,
    pub value: Option<i32>,
    pub status: MeterStatus,
    pub visual_percent: u8,
    /// `true` only for a [`RangeRole::Progress`] bar that has reached `max`.
    pub is_complete: bool,
}

impl<'a> RangeSemantics<'a> {
    /// Creates semantics for a task progress bar (`0..=100%`).
    #[inline]
    pub const fn progress(label: &'a str, percent: u8) -> Self {
        let clamped = if percent > 100 { 100 } else { percent };
        Self {
            role: RangeRole::Progress,
            label,
            unit: "%",
            min: 0,
            max: 100,
            value: Some(clamped as i32),
            status: if percent > 100 {
                MeterStatus::AboveMax
            } else {
                MeterStatus::Valid
            },
            visual_percent: clamped,
            is_complete: percent == 100,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FixedText;

    #[test]
    fn roles_distinguish_temperature_battery_and_download() {
        let temp = MeterSpec::new("Temperature", "°C", -20, 80, 30).semantics();
        let battery = MeterSpec::new("Battery", "%", 0, 100, 100).semantics();
        let download = RangeSemantics::progress("Download", 100);

        assert_eq!(temp.role, RangeRole::Meter);
        assert_eq!(temp.role.as_aria_role(), "meter");
        assert_eq!(temp.visual_percent, 50);
        assert!(!temp.is_complete);

        assert_eq!(battery.role, RangeRole::Meter);
        assert_eq!(battery.role.as_aria_role(), "meter");
        assert_eq!(battery.visual_percent, 100);
        assert!(!battery.is_complete);

        assert_eq!(download.role, RangeRole::Progress);
        assert_eq!(download.role.as_aria_role(), "progressbar");
        assert_eq!(download.visual_percent, 100);
        assert!(download.is_complete);
    }

    #[test]
    fn out_of_range_range_change_and_disconnect_never_claim_complete() {
        let mut buf: FixedText<32> = FixedText::new();

        let above = MeterSpec::new("Temp", "°C", 0, 100, 120);
        assert_eq!(above.status(), MeterStatus::AboveMax);
        assert_eq!(above.visual_percent(), 100);
        assert!(!above.semantics().is_complete);
        above.write_reading(&mut buf).unwrap();
        assert_eq!(buf.as_str(), "120°C (>max)");

        buf.clear();
        let below = MeterSpec::new("Temp", "°C", 0, 100, -5);
        assert_eq!(below.status(), MeterStatus::BelowMin);
        assert_eq!(below.visual_percent(), 0);
        assert!(!below.semantics().is_complete);
        below.write_reading(&mut buf).unwrap();
        assert_eq!(buf.as_str(), "-5°C (<min)");

        buf.clear();
        let invalid = MeterSpec::new("Temp", "°C", 100, 100, 100);
        assert_eq!(invalid.status(), MeterStatus::InvalidRange);
        assert_eq!(invalid.visual_percent(), 0);
        assert!(!invalid.semantics().is_complete);
        invalid.write_reading(&mut buf).unwrap();
        assert_eq!(buf.as_str(), "err °C");

        buf.clear();
        let disconnected = MeterSpec::disconnected("Temp", "°C", -20, 80);
        assert_eq!(disconnected.status(), MeterStatus::Disconnected);
        assert_eq!(disconnected.visual_percent(), 0);
        assert!(!disconnected.semantics().is_complete);
        disconnected.write_reading(&mut buf).unwrap();
        assert_eq!(buf.as_str(), "-- °C");
    }

    #[test]
    fn large_range_percent_does_not_overflow() {
        let spec = MeterSpec::new("Pressure", "Pa", -1_000_000_000, 1_000_000_000, 0);
        assert_eq!(spec.visual_percent(), 50);
    }
}
