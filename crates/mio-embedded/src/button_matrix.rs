//! Single-widget button matrix for dense keypads (`#![no_std]`, zero-heap).
//!
//! Represents multiple rows of buttons using borrowed labels, per-cell width weights,
//! and fixed-size runtime control flags. Shares a single focus and pressed state across
//! all keys and emits only the activated key index (no text-editing logic).

use crate::IRect;

/// Control flags for an individual button in a [`ButtonMatrix`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ButtonCtrl(pub u8);

impl ButtonCtrl {
    pub const NONE: Self = Self(0);
    pub const HIDDEN: Self = Self(1 << 0);
    pub const DISABLED: Self = Self(1 << 1);
    pub const CHECKABLE: Self = Self(1 << 2);
    pub const CHECKED: Self = Self(1 << 3);
    pub const NO_REPEAT: Self = Self(1 << 4);

    /// Returns `true` if all bits in `flag` are set.
    #[inline]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    /// Returns a copy with `flag` bits set.
    #[inline]
    pub const fn with(self, flag: Self) -> Self {
        Self(self.0 | flag.0)
    }

    /// Returns a copy with `flag` bits cleared.
    #[inline]
    pub const fn without(self, flag: Self) -> Self {
        Self(self.0 & !flag.0)
    }

    #[inline]
    pub const fn is_hidden(self) -> bool {
        self.contains(Self::HIDDEN)
    }

    #[inline]
    pub const fn is_disabled(self) -> bool {
        self.contains(Self::DISABLED)
    }

    #[inline]
    pub const fn is_checkable(self) -> bool {
        self.contains(Self::CHECKABLE)
    }

    #[inline]
    pub const fn is_checked(self) -> bool {
        self.contains(Self::CHECKED)
    }

    /// Returns `true` if the button is neither hidden nor disabled.
    #[inline]
    pub const fn is_interactive(self) -> bool {
        !self.is_hidden() && !self.is_disabled()
    }
}

/// Static description of a single cell in a [`ButtonMatrix`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonCell<'a> {
    pub label: &'a str,
    pub weight: u8,
    pub ctrl: ButtonCtrl,
}

impl<'a> ButtonCell<'a> {
    /// Creates a button cell with default weight `1` and no control flags.
    #[inline]
    pub const fn new(label: &'a str) -> Self {
        Self {
            label,
            weight: 1,
            ctrl: ButtonCtrl::NONE,
        }
    }

    /// Sets the relative horizontal span weight (clamped to at least `1` during layout).
    #[inline]
    pub const fn with_weight(mut self, weight: u8) -> Self {
        self.weight = weight;
        self
    }

    /// Sets initial control flags.
    #[inline]
    pub const fn with_ctrl(mut self, ctrl: ButtonCtrl) -> Self {
        self.ctrl = ctrl;
        self
    }
}

/// Compact, zero-heap button matrix widget with shared focus and press state.
///
/// `N` is the maximum number of runtime control flags stored inline.
pub struct ButtonMatrix<'a, const N: usize> {
    rows: &'a [&'a [ButtonCell<'a>]],
    ctrl: [ButtonCtrl; N],
    gap: i32,
    focused: Option<u16>,
    pressed: Option<u16>,
}

impl<'a, const N: usize> ButtonMatrix<'a, N> {
    /// Creates a new matrix from borrowed rows of [`ButtonCell`] descriptors.
    pub fn new(rows: &'a [&'a [ButtonCell<'a>]]) -> Self {
        let mut ctrl = [ButtonCtrl::NONE; N];
        let mut idx = 0usize;
        for row in rows {
            for cell in *row {
                if idx < N {
                    ctrl[idx] = cell.ctrl;
                    idx += 1;
                }
            }
        }
        Self {
            rows,
            ctrl,
            gap: 2,
            focused: None,
            pressed: None,
        }
    }

    /// Sets the pixel gap between adjacent buttons and rows.
    #[inline]
    pub const fn with_gap(mut self, gap: i32) -> Self {
        self.gap = if gap < 0 { 0 } else { gap };
        self
    }

    /// Returns the total number of buttons represented in the matrix (capped at `N`).
    pub fn len(&self) -> usize {
        let mut total = 0usize;
        for row in self.rows {
            total += row.len();
        }
        total.min(N)
    }

    /// Returns `true` if the matrix has no buttons.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the borrowed label of button `id`, if in bounds.
    pub fn label(&self, id: u16) -> Option<&'a str> {
        let mut target = id as usize;
        for row in self.rows {
            if target < row.len() {
                return Some(row[target].label);
            }
            target -= row.len();
        }
        None
    }

    /// Returns the runtime control flags for button `id`.
    #[inline]
    pub fn ctrl(&self, id: u16) -> ButtonCtrl {
        self.ctrl.get(id as usize).copied().unwrap_or(ButtonCtrl::NONE)
    }

    /// Updates the runtime control flags for button `id`.
    #[inline]
    pub fn set_ctrl(&mut self, id: u16, ctrl: ButtonCtrl) {
        if let Some(slot) = self.ctrl.get_mut(id as usize) {
            *slot = ctrl;
            if !ctrl.is_interactive() {
                if self.pressed == Some(id) {
                    self.pressed = None;
                }
                if self.focused == Some(id) {
                    self.focused = None;
                }
            }
        }
    }

    /// Currently focused button index, if any.
    #[inline]
    pub const fn focused(&self) -> Option<u16> {
        self.focused
    }

    /// Currently pressed button index, if any.
    #[inline]
    pub const fn pressed(&self) -> Option<u16> {
        self.pressed
    }

    /// Sets focus to `id` only if it is interactive (visible and enabled).
    pub fn set_focus(&mut self, id: Option<u16>) {
        self.focused = id.filter(|&i| (i as usize) < self.len() && self.ctrl(i).is_interactive());
    }

    /// Moves focus to the next interactive button, wrapping around.
    pub fn focus_next(&mut self) -> Option<u16> {
        let total = self.len();
        if total == 0 {
            return None;
        }
        let start = self.focused.map(|i| (i as usize + 1) % total).unwrap_or(0);
        for offset in 0..total {
            let idx = (start + offset) % total;
            if self.ctrl(idx as u16).is_interactive() {
                self.focused = Some(idx as u16);
                return self.focused;
            }
        }
        self.focused = None;
        None
    }

    /// Moves focus to the previous interactive button, wrapping around.
    pub fn focus_prev(&mut self) -> Option<u16> {
        let total = self.len();
        if total == 0 {
            return None;
        }
        let start = self
            .focused
            .map(|i| (i as usize + total - 1) % total)
            .unwrap_or(total - 1);
        for offset in 0..total {
            let idx = (start + total - offset) % total;
            if self.ctrl(idx as u16).is_interactive() {
                self.focused = Some(idx as u16);
                return self.focused;
            }
        }
        self.focused = None;
        None
    }

    /// Computes the pixel rectangle for button `id` within `bounds`.
    pub fn cell_rect(&self, bounds: IRect, id: u16) -> Option<IRect> {
        let row_count = self.rows.len();
        if row_count == 0 || bounds.is_empty() || (id as usize) >= self.len() {
            return None;
        }
        let mut target = id as usize;
        let mut row_idx = 0usize;
        let mut row_slice: &[ButtonCell<'a>] = &[];
        for (r, row) in self.rows.iter().enumerate() {
            if target < row.len() {
                row_idx = r;
                row_slice = row;
                break;
            }
            target -= row.len();
        }
        let (y0, y1) = self.row_span(bounds, row_idx)?;
        let (x0, x1) = self.cell_span(bounds, row_slice, target)?;
        Some(IRect { x0, y0, x1, y1 })
    }

    /// Hit-tests `(x, y)` within `bounds`, returning the interactive button index if hit.
    #[inline]
    pub fn hit_test(&self, bounds: IRect, x: i32, y: i32) -> Option<u16> {
        self.hit_test_counted(bounds, x, y).0
    }

    /// Hit-tests `(x, y)` within `bounds`, also returning the number of range comparisons used.
    pub fn hit_test_counted(&self, bounds: IRect, x: i32, y: i32) -> (Option<u16>, usize) {
        let mut checks = 1usize;
        let row_count = self.rows.len();
        if row_count == 0 || !bounds.contains(x, y) {
            return (None, checks);
        }

        let mut base_id = 0usize;
        for (r, row) in self.rows.iter().enumerate() {
            checks += 1;
            let Some((y0, y1)) = self.row_span(bounds, r) else {
                base_id += row.len();
                continue;
            };
            if y >= y0 && y < y1 {
                for (c, _cell) in row.iter().enumerate() {
                    let id = base_id + c;
                    if id >= N {
                        return (None, checks);
                    }
                    checks += 1;
                    let Some((x0, x1)) = self.cell_span(bounds, row, c) else {
                        continue;
                    };
                    if x >= x0 && x < x1 {
                        return if self.ctrl[id].is_interactive() {
                            (Some(id as u16), checks)
                        } else {
                            (None, checks)
                        };
                    }
                }
                return (None, checks);
            }
            base_id += row.len();
        }
        (None, checks)
    }

    /// Handles pointer press at `(x, y)`. Returns `true` if an interactive button was pressed.
    pub fn pointer_down(&mut self, bounds: IRect, x: i32, y: i32) -> bool {
        if let Some(id) = self.hit_test(bounds, x, y) {
            self.pressed = Some(id);
            self.focused = Some(id);
            true
        } else {
            self.pressed = None;
            false
        }
    }

    /// Handles pointer release at `(x, y)`.
    ///
    /// Emits `Some(id)` at most once, and only if released on the same interactive button
    /// that was originally pressed.
    pub fn pointer_up(&mut self, bounds: IRect, x: i32, y: i32) -> Option<u16> {
        let pressed = self.pressed.take()?;
        let hit = self.hit_test(bounds, x, y)?;
        if hit == pressed {
            self.toggle_if_checkable(pressed);
            Some(pressed)
        } else {
            None
        }
    }

    /// Cancels any active press without emitting a key index.
    #[inline]
    pub fn cancel(&mut self) {
        self.pressed = None;
    }

    /// Activates the currently focused button if it is interactive.
    pub fn activate_focused(&mut self) -> Option<u16> {
        let id = self.focused?;
        if (id as usize) < self.len() && self.ctrl(id).is_interactive() {
            self.toggle_if_checkable(id);
            Some(id)
        } else {
            None
        }
    }

    fn toggle_if_checkable(&mut self, id: u16) {
        if let Some(slot) = self.ctrl.get_mut(id as usize)
            && slot.is_checkable()
        {
            if slot.is_checked() {
                *slot = slot.without(ButtonCtrl::CHECKED);
            } else {
                *slot = slot.with(ButtonCtrl::CHECKED);
            }
        }
    }

    fn row_span(&self, bounds: IRect, row_idx: usize) -> Option<(i32, i32)> {
        let row_count = self.rows.len() as i32;
        if row_count <= 0 {
            return None;
        }
        let total_gap = self.gap.saturating_mul(row_count - 1);
        let avail_h = (bounds.height() - total_gap).max(0);
        let base_h = avail_h / row_count;
        let rem_h = avail_h % row_count;

        let mut y = bounds.y0;
        for r in 0..row_count {
            let h = base_h + if r < rem_h { 1 } else { 0 };
            if r as usize == row_idx {
                return (h > 0).then_some((y, y + h));
            }
            y += h + self.gap;
        }
        None
    }

    fn cell_span(&self, bounds: IRect, row: &[ButtonCell<'a>], col_idx: usize) -> Option<(i32, i32)> {
        let col_count = row.len() as i32;
        if col_count <= 0 || col_idx >= row.len() {
            return None;
        }
        let total_gap = self.gap.saturating_mul(col_count - 1);
        let avail_w = (bounds.width() - total_gap).max(0);
        let mut total_weight = 0i32;
        for cell in row {
            total_weight += cell.weight.max(1) as i32;
        }
        let mut used_w = 0i32;
        for cell in row {
            used_w += (avail_w * (cell.weight.max(1) as i32)) / total_weight;
        }
        let rem_w = avail_w - used_w;

        let mut x = bounds.x0;
        for (c, cell) in row.iter().enumerate() {
            let w = (avail_w * (cell.weight.max(1) as i32)) / total_weight
                + if (c as i32) < rem_w { 1 } else { 0 };
            if c == col_idx {
                return (w > 0).then_some((x, x + w));
            }
            x += w + self.gap;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYPAD_ROWS: &[&[ButtonCell<'static>]] = &[
        &[
            ButtonCell::new("1"),
            ButtonCell::new("2"),
            ButtonCell::new("3"),
            ButtonCell::new("A"),
        ],
        &[
            ButtonCell::new("4"),
            ButtonCell::new("5"),
            ButtonCell::new("6"),
            ButtonCell::new("B"),
        ],
        &[
            ButtonCell::new("7"),
            ButtonCell::new("8"),
            ButtonCell::new("9"),
            ButtonCell::new("C"),
        ],
        &[
            ButtonCell::new("*"),
            ButtonCell::new("0"),
            ButtonCell::new("#"),
            ButtonCell::new("D"),
        ],
    ];

    /// Equivalent standalone button struct for RAM and hit-count comparison.
    #[derive(Clone, Copy)]
    struct StandaloneButton<'a> {
        _label: &'a str,
        rect: IRect,
        _focused: bool,
        _pressed: bool,
        _ctrl: ButtonCtrl,
    }

    #[test]
    fn keypad_4x4_ram_and_hit_count_beats_standalone() {
        let matrix = ButtonMatrix::<16>::new(KEYPAD_ROWS).with_gap(2);
        let bounds = IRect::new(0, 0, 126, 62);

        let mut standalone = [StandaloneButton {
            _label: "",
            rect: IRect::EMPTY,
            _focused: false,
            _pressed: false,
            _ctrl: ButtonCtrl::NONE,
        }; 16];
        for (i, btn) in standalone.iter_mut().enumerate() {
            btn._label = matrix.label(i as u16).unwrap_or("");
            btn.rect = matrix.cell_rect(bounds, i as u16).unwrap_or(IRect::EMPTY);
        }

        let matrix_ram = core::mem::size_of_val(&matrix);
        let standalone_ram = core::mem::size_of_val(&standalone);
        assert!(
            matrix_ram < standalone_ram,
            "expected matrix ({matrix_ram} B) < standalone ({standalone_ram} B)"
        );

        // Hit-test the bottom-right key ("D", index 15).
        let target_rect = matrix.cell_rect(bounds, 15).unwrap();
        let tx = (target_rect.x0 + target_rect.x1) / 2;
        let ty = (target_rect.y0 + target_rect.y1) / 2;

        let (matrix_hit, matrix_checks) = matrix.hit_test_counted(bounds, tx, ty);
        assert_eq!(matrix_hit, Some(15));

        let mut standalone_checks = 0usize;
        let mut standalone_hit = None;
        for (i, btn) in standalone.iter().enumerate() {
            standalone_checks += 1;
            if btn.rect.contains(tx, ty) {
                standalone_hit = Some(i as u16);
                break;
            }
        }
        assert_eq!(standalone_hit, Some(15));
        assert!(
            matrix_checks < standalone_checks,
            "expected matrix checks ({matrix_checks}) < standalone checks ({standalone_checks})"
        );
    }

    #[test]
    fn spanned_keys_and_row_remainder_fill_exact_width() {
        const ROWS: &[&[ButtonCell<'static>]] = &[&[
            ButtonCell::new("A").with_weight(1),
            ButtonCell::new("SPACE").with_weight(2),
            ButtonCell::new("B").with_weight(1),
        ]];
        // Width 101 with 2 gaps of 2px => avail_w = 97.
        // weights 1:2:1 => base widths 24, 48, 24 (sum 96), remainder 1 -> first cell gets +1 => 25, 48, 24.
        let matrix = ButtonMatrix::<3>::new(ROWS).with_gap(2);
        let bounds = IRect::new(10, 20, 101, 30);

        let r0 = matrix.cell_rect(bounds, 0).unwrap();
        let r1 = matrix.cell_rect(bounds, 1).unwrap();
        let r2 = matrix.cell_rect(bounds, 2).unwrap();

        assert_eq!(r0.width(), 25);
        assert_eq!(r1.width(), 48);
        assert_eq!(r2.width(), 24);
        assert_eq!(r0.x0, bounds.x0);
        assert_eq!(r1.x0, r0.x1 + 2);
        assert_eq!(r2.x0, r1.x1 + 2);
        assert_eq!(r2.x1, bounds.x1);
    }

    #[test]
    fn disabled_hidden_and_boundary_presses_are_ignored() {
        const ROWS: &[&[ButtonCell<'static>]] = &[&[
            ButtonCell::new("OK"),
            ButtonCell::new("OFF").with_ctrl(ButtonCtrl::DISABLED),
            ButtonCell::new("HID").with_ctrl(ButtonCtrl::HIDDEN),
        ]];
        let mut matrix = ButtonMatrix::<3>::new(ROWS).with_gap(0);
        let bounds = IRect::new(0, 0, 90, 30);

        // Boundary (exclusive right/bottom)
        assert_eq!(matrix.hit_test(bounds, 90, 15), None);
        assert_eq!(matrix.hit_test(bounds, 15, 30), None);
        assert!(!matrix.pointer_down(bounds, 90, 15));

        // Disabled key (index 1: x in 30..60)
        assert_eq!(matrix.hit_test(bounds, 45, 15), None);
        assert!(!matrix.pointer_down(bounds, 45, 15));

        // Hidden key (index 2: x in 60..90)
        assert_eq!(matrix.hit_test(bounds, 75, 15), None);
        assert!(!matrix.pointer_down(bounds, 75, 15));

        // Focus skips disabled and hidden
        assert_eq!(matrix.focus_next(), Some(0));
        assert_eq!(matrix.focus_next(), Some(0));
    }

    #[test]
    fn single_press_release_emits_only_one_key_id() {
        let mut matrix = ButtonMatrix::<16>::new(KEYPAD_ROWS).with_gap(2);
        let bounds = IRect::new(0, 0, 126, 62);
        let r5 = matrix.cell_rect(bounds, 5).unwrap();
        let r6 = matrix.cell_rect(bounds, 6).unwrap();

        // Press on key 5, release on key 5 -> emits Some(5) once, second release -> None.
        assert!(matrix.pointer_down(bounds, r5.x0, r5.y0));
        assert_eq!(matrix.pressed(), Some(5));
        assert_eq!(matrix.pointer_up(bounds, r5.x1 - 1, r5.y1 - 1), Some(5));
        assert_eq!(matrix.pointer_up(bounds, r5.x0, r5.y0), None);

        // Press on key 5, release on key 6 -> cancelled, emits None.
        assert!(matrix.pointer_down(bounds, r5.x0, r5.y0));
        assert_eq!(matrix.pointer_up(bounds, r6.x0, r6.y0), None);
    }

    #[test]
    fn checkable_button_toggles_on_activation() {
        const ROWS: &[&[ButtonCell<'static>]] = &[&[
            ButtonCell::new("CAPS").with_ctrl(ButtonCtrl::CHECKABLE),
        ]];
        let mut matrix = ButtonMatrix::<1>::new(ROWS).with_gap(0);
        let bounds = IRect::new(0, 0, 40, 20);

        assert!(!matrix.ctrl(0).is_checked());
        assert!(matrix.pointer_down(bounds, 10, 10));
        assert_eq!(matrix.pointer_up(bounds, 10, 10), Some(0));
        assert!(matrix.ctrl(0).is_checked());

        assert_eq!(matrix.activate_focused(), Some(0));
        assert!(!matrix.ctrl(0).is_checked());
    }
}
