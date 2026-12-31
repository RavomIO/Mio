//! Fixed 6×7 calendar grid and keyboard/touch navigation (`no_std`, zero-heap).

/// Number of rows in a fixed calendar grid.
pub const CALENDAR_ROWS: usize = 6;
/// Number of columns (days per week) in a fixed calendar grid.
pub const CALENDAR_COLS: usize = 7;
/// Total number of cells in a fixed 6×7 calendar grid.
pub const CALENDAR_CELLS: usize = CALENDAR_ROWS * CALENDAR_COLS;

/// Day of week, indexed `0..=6` starting at Sunday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[repr(u8)]
pub enum Weekday {
    Sun = 0,
    Mon = 1,
    Tue = 2,
    Wed = 3,
    Thu = 4,
    Fri = 5,
    Sat = 6,
}

impl Weekday {
    /// Returns the numeric index (`Sun = 0 ..= Sat = 6`).
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts `v` modulo 7 into a [`Weekday`].
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v % 7 {
            0 => Self::Sun,
            1 => Self::Mon,
            2 => Self::Tue,
            3 => Self::Wed,
            4 => Self::Thu,
            5 => Self::Fri,
            _ => Self::Sat,
        }
    }
}

/// Proleptic Gregorian calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CalendarDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl CalendarDate {
    /// Creates a validated Gregorian date. Returns `None` if `month` or `day` is out of range.
    #[inline]
    pub const fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if month < 1 || month > 12 {
            return None;
        }
        let max_day = Self::days_in_month(year, month);
        if day < 1 || day > max_day {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Returns `true` if `year` is a leap year in the proleptic Gregorian calendar.
    #[inline]
    pub const fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    /// Returns the number of days in `(year, month)`. Returns `0` for invalid months.
    #[inline]
    pub const fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 0,
        }
    }

    /// Converts this date to days since Unix epoch (`1970-01-01 == 0`).
    ///
    /// Uses Howard Hinnant's civil-to-days algorithm.
    #[inline]
    pub const fn to_days(self) -> i64 {
        let y = self.year as i64 - if self.month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let m = self.month as i64;
        let d = self.day as i64;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Converts days since Unix epoch (`1970-01-01 == 0`) to a [`CalendarDate`].
    ///
    /// Uses Howard Hinnant's days-to-civil algorithm.
    #[inline]
    pub const fn from_days(days: i64) -> Self {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
        Self {
            year,
            month: m as u8,
            day: d as u8,
        }
    }

    /// Returns the weekday for this date. (`1970-01-01` is Thursday = 4.)
    #[inline]
    pub const fn weekday(self) -> Weekday {
        let d = self.to_days();
        let w = (d + 4).rem_euclid(7) as u8;
        Weekday::from_u8(w)
    }

    /// Adds a signed number of days to this date.
    #[inline]
    pub const fn add_days(self, delta: i64) -> Self {
        Self::from_days(self.to_days().saturating_add(delta))
    }

    /// Adds a signed number of months, clamping the day to the target month's length.
    ///
    /// For example, `2024-01-31 + 1 month` yields `2024-02-29`, and `2023-01-31 + 1 month`
    /// yields `2023-02-28`.
    #[inline]
    pub const fn add_months(self, delta: i32) -> Self {
        let total_months = (self.year as i64) * 12 + (self.month as i64 - 1) + delta as i64;
        let year = total_months.div_euclid(12) as i32;
        let month = (total_months.rem_euclid(12) + 1) as u8;
        let max_day = Self::days_in_month(year, month);
        let day = if self.day > max_day {
            max_day
        } else {
            self.day
        };
        Self { year, month, day }
    }
}

/// Inclusive disabled/blocked date range `[start, end]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DateRange {
    pub start: CalendarDate,
    pub end: CalendarDate,
}

impl DateRange {
    /// Creates an inclusive date range. Returns `None` if `start > end`.
    #[inline]
    pub const fn new(start: CalendarDate, end: CalendarDate) -> Option<Self> {
        if start.to_days() > end.to_days() {
            return None;
        }
        Some(Self { start, end })
    }

    /// Returns `true` if `date` lies within `[start, end]`.
    #[inline]
    pub const fn contains(self, date: CalendarDate) -> bool {
        let d = date.to_days();
        d >= self.start.to_days() && d <= self.end.to_days()
    }
}

/// Single cell inside a fixed 6×7 [`CalendarGrid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CalendarCell {
    pub date: CalendarDate,
    pub in_month: bool,
    pub disabled: bool,
    pub selected: bool,
    pub focused: bool,
}

/// Fixed 6×7 (42-cell) calendar month grid stored inline with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarGrid {
    pub year: i32,
    pub month: u8,
    pub week_start: Weekday,
    cells: [CalendarCell; CALENDAR_CELLS],
}

impl CalendarGrid {
    /// Returns the cell at `(row, col)` where `row < 6` and `col < 7`.
    #[inline]
    pub const fn cell(&self, row: usize, col: usize) -> Option<CalendarCell> {
        if row >= CALENDAR_ROWS || col >= CALENDAR_COLS {
            return None;
        }
        Some(self.cells[row * CALENDAR_COLS + col])
    }

    /// Returns all 42 cells in row-major order.
    #[inline]
    pub const fn cells(&self) -> &[CalendarCell; CALENDAR_CELLS] {
        &self.cells
    }
}

/// Keyboard navigation actions for [`CalendarState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CalendarKey {
    Left,
    Right,
    Up,
    Down,
    PrevMonth,
    NextMonth,
    Confirm,
}

/// Stateful calendar controller supporting keyboard and touch/pointer selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CalendarState {
    pub year: i32,
    pub month: u8,
    pub week_start: Weekday,
    pub focused: CalendarDate,
    pub selected: Option<CalendarDate>,
}

impl CalendarState {
    /// Creates a new calendar state focused on `initial`.
    #[inline]
    pub const fn new(initial: CalendarDate, week_start: Weekday) -> Self {
        Self {
            year: initial.year,
            month: initial.month,
            week_start,
            focused: initial,
            selected: None,
        }
    }

    /// Returns `true` if `date` falls into any disabled range.
    #[inline]
    pub fn is_disabled(date: CalendarDate, disabled: &[DateRange]) -> bool {
        let mut i = 0;
        while i < disabled.len() {
            if disabled[i].contains(date) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Returns the first date (row 0, col 0) displayed in the current 6×7 grid.
    #[inline]
    pub const fn grid_start_date(&self) -> CalendarDate {
        let first_of_month = CalendarDate {
            year: self.year,
            month: self.month,
            day: 1,
        };
        let first_w = first_of_month.weekday().as_u8();
        let start_w = self.week_start.as_u8();
        let leading = (first_w + 7 - start_w) % 7;
        first_of_month.add_days(-(leading as i64))
    }

    /// Generates the fixed 6×7 [`CalendarGrid`] for the current month.
    pub fn grid(&self, disabled: &[DateRange]) -> CalendarGrid {
        let start = self.grid_start_date();
        let start_days = start.to_days();
        let dummy = CalendarCell {
            date: start,
            in_month: false,
            disabled: false,
            selected: false,
            focused: false,
        };
        let mut cells = [dummy; CALENDAR_CELLS];
        let mut idx = 0;
        while idx < CALENDAR_CELLS {
            let date = CalendarDate::from_days(start_days + idx as i64);
            cells[idx] = CalendarCell {
                date,
                in_month: date.year == self.year && date.month == self.month,
                disabled: Self::is_disabled(date, disabled),
                selected: self.selected == Some(date),
                focused: self.focused == date,
            };
            idx += 1;
        }
        CalendarGrid {
            year: self.year,
            month: self.month,
            week_start: self.week_start,
            cells,
        }
    }

    /// Handles a keyboard navigation or confirmation event.
    ///
    /// Returns `Some(date)` when `Confirm` selects an enabled date.
    pub fn handle_key(&mut self, key: CalendarKey, disabled: &[DateRange]) -> Option<CalendarDate> {
        match key {
            CalendarKey::Left => self.move_focus(self.focused.add_days(-1)),
            CalendarKey::Right => self.move_focus(self.focused.add_days(1)),
            CalendarKey::Up => self.move_focus(self.focused.add_days(-7)),
            CalendarKey::Down => self.move_focus(self.focused.add_days(7)),
            CalendarKey::PrevMonth => self.move_focus(self.focused.add_months(-1)),
            CalendarKey::NextMonth => self.move_focus(self.focused.add_months(1)),
            CalendarKey::Confirm => {
                if !Self::is_disabled(self.focused, disabled) {
                    self.selected = Some(self.focused);
                    return Some(self.focused);
                }
            }
        }
        None
    }

    /// Handles a touch/pointer tap on cell `(row, col)` of the current 6×7 grid.
    ///
    /// Updates focus (and visible month if tapping an adjacent-month cell) and selects
    /// the date if it is not disabled. Returns `Some(date)` when an enabled date is selected.
    pub fn handle_cell_tap(
        &mut self,
        row: usize,
        col: usize,
        disabled: &[DateRange],
    ) -> Option<CalendarDate> {
        if row >= CALENDAR_ROWS || col >= CALENDAR_COLS {
            return None;
        }
        let offset = (row * CALENDAR_COLS + col) as i64;
        let date = self.grid_start_date().add_days(offset);
        self.move_focus(date);
        if !Self::is_disabled(date, disabled) {
            self.selected = Some(date);
            return Some(date);
        }
        None
    }

    #[inline]
    fn move_focus(&mut self, date: CalendarDate) {
        self.focused = date;
        self.year = date.year;
        self.month = date.month;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(year: i32, month: u8, day: u8) -> CalendarDate {
        CalendarDate::new(year, month, day).expect("valid date")
    }

    #[test]
    fn leap_year_and_century_rules() {
        assert!(CalendarDate::is_leap_year(2000));
        assert!(CalendarDate::is_leap_year(2024));
        assert!(!CalendarDate::is_leap_year(1900));
        assert!(!CalendarDate::is_leap_year(2100));
        assert!(!CalendarDate::is_leap_year(2023));

        assert_eq!(CalendarDate::days_in_month(2000, 2), 29);
        assert_eq!(CalendarDate::days_in_month(1900, 2), 28);
        assert_eq!(CalendarDate::days_in_month(2024, 2), 29);
        assert_eq!(CalendarDate::days_in_month(2023, 2), 28);

        assert!(CalendarDate::new(1900, 2, 29).is_none());
        assert!(CalendarDate::new(2000, 2, 29).is_some());
    }

    #[test]
    fn roundtrip_and_weekday() {
        assert_eq!(d(1970, 1, 1).to_days(), 0);
        assert_eq!(d(1970, 1, 1).weekday(), Weekday::Thu);
        assert_eq!(CalendarDate::from_days(0), d(1970, 1, 1));

        // 2024-02-29 was Thursday.
        assert_eq!(d(2024, 2, 29).weekday(), Weekday::Thu);
        assert_eq!(CalendarDate::from_days(d(2024, 2, 29).to_days()), d(2024, 2, 29));

        // Year boundary 2024-12-31 -> 2025-01-01.
        assert_eq!(d(2024, 12, 31).add_days(1), d(2025, 1, 1));
        assert_eq!(d(2025, 1, 1).add_days(-1), d(2024, 12, 31));
    }

    #[test]
    fn end_of_month_clamp_on_month_shift() {
        assert_eq!(d(2024, 1, 31).add_months(1), d(2024, 2, 29));
        assert_eq!(d(2023, 1, 31).add_months(1), d(2023, 2, 28));
        assert_eq!(d(2024, 3, 31).add_months(-1), d(2024, 2, 29));
        assert_eq!(d(2025, 1, 31).add_months(-1), d(2024, 12, 31));
        assert_eq!(d(2024, 12, 15).add_months(1), d(2025, 1, 15));
    }

    #[test]
    fn fixed_six_week_grid_and_custom_week_start() {
        // 2024-06-01 is Saturday.
        let state_sun = CalendarState::new(d(2024, 6, 1), Weekday::Sun);
        let grid_sun = state_sun.grid(&[]);
        assert_eq!(grid_sun.cells().len(), 42);
        assert_eq!(grid_sun.cell(0, 0).unwrap().date, d(2024, 5, 26));
        assert!(!grid_sun.cell(0, 0).unwrap().in_month);
        assert_eq!(grid_sun.cell(0, 6).unwrap().date, d(2024, 6, 1));
        assert!(grid_sun.cell(0, 6).unwrap().in_month);

        let state_mon = CalendarState::new(d(2024, 6, 1), Weekday::Mon);
        let grid_mon = state_mon.grid(&[]);
        assert_eq!(grid_mon.cell(0, 0).unwrap().date, d(2024, 5, 27));
        assert_eq!(grid_mon.cell(0, 5).unwrap().date, d(2024, 6, 1));
    }

    #[test]
    fn disabled_range_and_keyboard_vs_touch_consistency() {
        let disabled = [DateRange::new(d(2024, 6, 10), d(2024, 6, 12)).unwrap()];
        let mut kb = CalendarState::new(d(2024, 6, 9), Weekday::Mon);
        let mut touch = CalendarState::new(d(2024, 6, 9), Weekday::Mon);

        // Move right onto disabled 2024-06-10; Confirm must not select.
        kb.handle_key(CalendarKey::Right, &disabled);
        assert_eq!(kb.focused, d(2024, 6, 10));
        assert_eq!(kb.handle_key(CalendarKey::Confirm, &disabled), None);
        assert_eq!(kb.selected, None);

        // Tap the same cell (2024-06-10) on the touch state.
        let grid = touch.grid(&disabled);
        let (row, col) = (0..CALENDAR_ROWS)
            .flat_map(|r| (0..CALENDAR_COLS).map(move |c| (r, c)))
            .find(|&(r, c)| grid.cell(r, c).unwrap().date == d(2024, 6, 10))
            .unwrap();
        assert_eq!(touch.handle_cell_tap(row, col, &disabled), None);
        assert_eq!(touch.focused, kb.focused);
        assert_eq!(touch.selected, kb.selected);

        // Advance to enabled 2024-06-13 via keyboard and confirm.
        kb.handle_key(CalendarKey::Right, &disabled);
        kb.handle_key(CalendarKey::Right, &disabled);
        kb.handle_key(CalendarKey::Right, &disabled);
        assert_eq!(kb.handle_key(CalendarKey::Confirm, &disabled), Some(d(2024, 6, 13)));

        // Tap 2024-06-13 on touch state.
        let (row2, col2) = (0..CALENDAR_ROWS)
            .flat_map(|r| (0..CALENDAR_COLS).map(move |c| (r, c)))
            .find(|&(r, c)| grid.cell(r, c).unwrap().date == d(2024, 6, 13))
            .unwrap();
        assert_eq!(
            touch.handle_cell_tap(row2, col2, &disabled),
            Some(d(2024, 6, 13))
        );
        assert_eq!(touch, kb);
    }

    #[test]
    fn cross_month_and_cross_year_focus() {
        let mut s = CalendarState::new(d(2024, 12, 31), Weekday::Mon);
        s.handle_key(CalendarKey::Right, &[]);
        assert_eq!(s.focused, d(2025, 1, 1));
        assert_eq!((s.year, s.month), (2025, 1));

        s.handle_key(CalendarKey::Up, &[]);
        assert_eq!(s.focused, d(2024, 12, 25));
        assert_eq!((s.year, s.month), (2024, 12));
    }
}
