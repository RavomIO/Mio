//! `#![no_std]` CPUI immediate-mode layout, animation integration, and embedded component suite.
//!
//! Brings the ergonomic API, motion system, vector icons, and widget catalog of
//! [CPUI](https://cpui.io/zh-cn/components/) to `#![no_std]` zero-heap targets:
//! - **Layout & Containers**: `App`, `Ui`, `Style::column()/row()`, `container`, `col`, `row`,
//!   `card`, `divider`, `spacer`
//! - **Typography & Status**: `heading`, `label`, `muted`, `badge` (`Tone`), `kbd`, `alert`,
//!   `avatar` (`StatusState`), `skeleton`
//! - **Icons**: `icon`, `icon_rotated`, `icon_button` (298 vector icons via `cpui-icons`)
//! - **Actions & Inputs**: `button`, `button_variant` (`ButtonVariant`), `toggle`, `switch`
//!   (animated sliding knob), `checkbox` (animated check fill), `radio` (animated dot), `slider`
//!   (animated thumb), `number_input`, `select` (animated option transition)
//! - **Navigation & Disclosure**: `tabs` (gliding underline), `segmented` (gliding pill with
//!   dynamic contrast), `pagination` (gliding page pill), `steps`, `collapsible` (rotating
//!   chevron + clipped smooth height reveal), `accordion_item`, `tree_item`
//! - **Data, Charts & Overlays**: `progress` / `bar` / `bar_framed` (smooth easing), `spinner`,
//!   `gauge` (240° animated arc dial + needle), `table`, `list` (smooth pixel-gliding scroll +
//!   scrollbar), `canvas_area`, `toast` (spring slide-in overlay), `dialog` (modal popup)

use core::f32::consts::PI;
use core::ops::RangeInclusive;

use cpui_icons::{IconName, Shape};

use crate::IRect;
use crate::font::{
    FONT_5X7, TextFont, draw_text_line, draw_text_wrapped, measure_text_wrapped,
};
use crate::icon::draw_shapes_rotated;
use crate::motion::{AnimContext, AnimKey, Motion};
use crate::pixel::Color;
use crate::surface::{Canvas, ClippedCanvas};
use crate::text::FixedText;

/// Application trait mirroring upstream `cpui::App`, generic over any [`Canvas`] surface.
pub trait App {
    /// Declares and renders the immediate-mode interface for the current strip, page, or frame.
    fn ui<C: Canvas + ?Sized>(&mut self, ui: &mut Ui<'_, C>);
}

/// Semantic status tone for [`Ui::badge`], [`Ui::alert`], and [`Ui::toast`] (matches `cpui::Tone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Tone {
    #[default]
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

/// Visual prominence variant for [`Ui::button_variant`] and [`Ui::icon_button`] (matches `cpui::ButtonVariant`).
/// Activation strategy for [`Ui::tabs_with_state`].
///
/// Mirrors the W3C WAI-ARIA APG tabs pattern:
/// - [`TabActivation::Automatic`] activates a tab as soon as it receives focus.
/// - [`TabActivation::Manual`] separates focus movement from activation so expensive
///   tab content is only built when explicitly confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TabActivation {
    /// Moving focus immediately activates the focused tab.
    #[default]
    Automatic,
    /// Moving focus only updates `focused`; `active` changes on confirm/click.
    Manual,
}

/// Separate focus and active state for a tab strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TabsState {
    /// Currently focused tab index.
    pub focused: usize,
    /// Currently active (displayed) tab index.
    pub active: usize,
    /// Activation policy selected by the application.
    pub activation: TabActivation,
}

impl TabsState {
    /// Creates a new tab state with both `focused` and `active` set to `active`.
    #[inline]
    pub const fn new(active: usize, activation: TabActivation) -> Self {
        Self {
            focused: active,
            active,
            activation,
        }
    }

    /// Clamps `focused` and `active` to `0..len` after items are added or removed.
    ///
    /// Returns `true` when `active` had to fall back to the last remaining tab.
    pub fn reconcile(&mut self, len: usize) -> bool {
        let max_idx = len.saturating_sub(1);
        let prev_active = self.active;
        if self.active > max_idx {
            self.active = max_idx;
        }
        if self.focused > max_idx {
            self.focused = max_idx;
        }
        self.active != prev_active && len > 0
    }

    /// Moves focus to `idx` (clamped to `0..len`).
    ///
    /// In [`TabActivation::Automatic`] mode this also activates `idx` and returns
    /// `true` if `active` changed. In [`TabActivation::Manual`] mode it leaves
    /// `active` unchanged and returns `false`.
    pub fn focus(&mut self, idx: usize, len: usize) -> bool {
        let target = idx.min(len.saturating_sub(1));
        self.focused = target;
        if self.activation == TabActivation::Automatic && self.active != target {
            self.active = target;
            return true;
        }
        false
    }

    /// Confirms the currently focused tab, making it active.
    ///
    /// Returns `true` if `active` changed.
    pub fn confirm(&mut self, len: usize) -> bool {
        let target = self.focused.min(len.saturating_sub(1));
        self.focused = target;
        if self.active != target {
            self.active = target;
            return true;
        }
        false
    }

    /// Cancels a pending focus change and restores `focused` to `active`.
    #[inline]
    pub fn cancel(&mut self) {
        self.focused = self.active;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ButtonVariant {
    Primary,
    #[default]
    Secondary,
    Outline,
    Ghost,
    Danger,
}

/// Presence / node state dot for [`Ui::avatar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StatusState {
    #[default]
    Online,
    Busy,
    Warning,
    Offline,
}

/// Child checkbox entry used for tri-state parent aggregation and bulk toggling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CheckItem {
    pub checked: bool,
    pub disabled: bool,
}

impl CheckItem {
    /// Creates a new child checkbox entry.
    pub const fn new(checked: bool, disabled: bool) -> Self {
        Self { checked, disabled }
    }
}

/// Semantic tri-state value for [`Ui::checkbox_tristate`] (WAI-ARIA APG `checked` / `mixed` / `unchecked`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CheckState {
    #[default]
    Unchecked,
    Checked,
    Mixed,
}

impl CheckState {
    /// Returns `true` when the checkbox is fully checked.
    #[inline]
    pub const fn is_checked(self) -> bool {
        matches!(self, Self::Checked)
    }

    /// Returns `true` when the checkbox is in the mixed (indeterminate) state.
    #[inline]
    pub const fn is_mixed(self) -> bool {
        matches!(self, Self::Mixed)
    }

    /// Target boolean state when the user confirms the parent checkbox once.
    ///
    /// - `Unchecked` -> `true` (select all)
    /// - `Mixed` -> `true` (promote partial selection to select all)
    /// - `Checked` -> `false` (clear all)
    #[inline]
    pub const fn next_on_confirm(self) -> bool {
        !matches!(self, Self::Checked)
    }

    /// Aggregates child items into a parent tri-state value, ignoring disabled items.
    ///
    /// Returns [`CheckState::Unchecked`] when the group is empty or all items are disabled.
    pub fn from_items(items: &[CheckItem]) -> Self {
        Self::from_items_with_disabled(items, false)
    }

    /// Aggregates child items into a parent tri-state value with an explicit disabled-item policy.
    ///
    /// When `include_disabled` is `false`, disabled items are excluded from the summary.
    /// Returns [`CheckState::Unchecked`] if no participating items exist.
    pub fn from_items_with_disabled(items: &[CheckItem], include_disabled: bool) -> Self {
        let mut total = 0usize;
        let mut checked = 0usize;
        for item in items {
            if !include_disabled && item.disabled {
                continue;
            }
            total += 1;
            if item.checked {
                checked += 1;
            }
        }
        if total == 0 || checked == 0 {
            Self::Unchecked
        } else if checked == total {
            Self::Checked
        } else {
            Self::Mixed
        }
    }

    /// Applies a single bulk toggle to all enabled items, returning the number of items changed.
    pub fn apply_bulk(items: &mut [CheckItem], checked: bool) -> usize {
        let mut changed = 0usize;
        for item in items {
            if !item.disabled && item.checked != checked {
                item.checked = checked;
                changed += 1;
            }
        }
        changed
    }
}

/// A single read-only key/value pair for [`Ui::description_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptionItem<'a> {
    pub label: &'a str,
    pub value: &'a str,
}

impl<'a> DescriptionItem<'a> {
    /// Creates a new key/value item.
    #[inline]
    pub const fn new(label: &'a str, value: &'a str) -> Self {
        Self { label, value }
    }
}

/// Layout orientation selected for a [`Ui::description_list`] group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DescriptionOrientation {
    /// Label and value side-by-side sharing a capped label column width.
    Horizontal,
    /// Label stacked above value when remaining width is insufficient.
    Stacked,
}

/// Configuration for [`Ui::description_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptionListOptions {
    /// Maximum width (px) allocated to the shared label column in horizontal mode.
    pub max_label_width: i32,
    /// Minimum remaining width (px) required for the value column to stay horizontal.
    /// If `available_width - label_width - column_gap < min_value_width`, the whole
    /// group switches to [`DescriptionOrientation::Stacked`].
    pub min_value_width: i32,
    /// Horizontal gap (px) between label and value columns in horizontal mode.
    pub column_gap: i32,
    /// Vertical gap (px) between consecutive items.
    pub row_gap: i32,
    /// Vertical gap (px) between label and value when stacked.
    pub stack_gap: i32,
    /// Placeholder text rendered when an item's `value` is empty.
    pub empty_placeholder: &'static str,
}

impl Default for DescriptionListOptions {
    fn default() -> Self {
        Self {
            max_label_width: 96,
            min_value_width: 48,
            column_gap: 8,
            row_gap: 4,
            stack_gap: 2,
            empty_placeholder: "-",
        }
    }
}

/// Layout result returned by [`Ui::description_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptionListLayout {
    pub rect: IRect,
    pub orientation: DescriptionOrientation,
    pub label_width: i32,
    pub value_width: i32,
    pub item_count: usize,
}

/// Validation error produced when committing a staged [`NumberInputDraft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NumberValidationError {
    /// Draft is empty or contains only a sign/decimal point (e.g. `"-"`, `"."`, `"-."`).
    Incomplete,
    /// Draft contains invalid syntax, misplaced sign, extra dot, or overflows `i64`.
    InvalidFormat,
    /// Draft has more fractional digits than allowed by `decimals`.
    TooManyDecimals,
    /// Parsed value is outside `min..=max`.
    OutOfRange,
    /// Parsed value is not aligned with `min + k * step`.
    InvalidStep,
}

/// Zero-heap staged editing buffer for `number_input`.
///
/// Allows temporary incomplete input such as `"-"`, `"."`, or `"-."` while editing,
/// and validates syntax, decimal precision, range, and step before writing back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumberInputDraft<const N: usize = 16> {
    buf: [u8; N],
    len: usize,
    editing: bool,
    last_error: Option<NumberValidationError>,
}

impl<const N: usize> Default for NumberInputDraft<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> NumberInputDraft<N> {
    /// Creates an empty, inactive draft buffer.
    #[inline]
    pub const fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
            editing: false,
            last_error: None,
        }
    }

    /// Marks the draft as actively editing and clears any previous error.
    #[inline]
    pub fn begin_edit(&mut self) {
        self.editing = true;
        self.last_error = None;
    }

    /// Returns `true` when the user is currently editing this draft.
    #[inline]
    pub const fn is_editing(&self) -> bool {
        self.editing
    }

    /// Returns the current staged ASCII text.
    #[inline]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// Returns the validation error from the most recent failed commit attempt, if any.
    #[inline]
    pub const fn last_error(&self) -> Option<NumberValidationError> {
        self.last_error
    }

    /// Clears the staged text and any recorded validation error.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.last_error = None;
    }

    /// Cancels editing, clearing the staged text and any validation error.
    #[inline]
    pub fn cancel(&mut self) {
        self.len = 0;
        self.editing = false;
        self.last_error = None;
    }

    /// Appends one staged character (`'0'..='9'`, leading `'-'`, or a single `'.'`).
    ///
    /// Returns `true` if the character was accepted into the buffer.
    pub fn push_char(&mut self, ch: char) -> bool {
        if self.len >= N {
            return false;
        }
        let accepted = match ch {
            '0'..='9' => true,
            '-' => self.len == 0,
            '.' => !self.buf[..self.len].contains(&b'.'),
            _ => false,
        };
        if !accepted {
            return false;
        }
        self.buf[self.len] = ch as u8;
        self.len += 1;
        self.editing = true;
        self.last_error = None;
        true
    }

    /// Removes the last character from the staged buffer.
    ///
    /// Returns `true` if a character was removed.
    pub fn backspace(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        self.editing = true;
        self.last_error = None;
        true
    }

    /// Validates and commits the draft as an exact scaled decimal (`value = parsed * 10^decimals`).
    ///
    /// On error, `*value` is left untouched and [`Self::last_error`] is updated.
    /// On success, clears the draft, exits edit mode, and returns `Ok(true)` if `*value` changed.
    pub fn commit_scaled(
        &mut self,
        value: &mut i64,
        min: i64,
        max: i64,
        step: i64,
        decimals: u8,
    ) -> Result<bool, NumberValidationError> {
        let parsed = match parse_scaled_i64(self.as_str(), decimals) {
            Ok(v) => v,
            Err(err) => {
                self.last_error = Some(err);
                return Err(err);
            }
        };
        if parsed < min || parsed > max {
            let err = NumberValidationError::OutOfRange;
            self.last_error = Some(err);
            return Err(err);
        }
        if step > 0 {
            let diff = match parsed.checked_sub(min) {
                Some(d) => d,
                None => {
                    let err = NumberValidationError::InvalidStep;
                    self.last_error = Some(err);
                    return Err(err);
                }
            };
            if diff % step != 0 {
                let err = NumberValidationError::InvalidStep;
                self.last_error = Some(err);
                return Err(err);
            }
        }
        let changed = *value != parsed;
        if changed {
            *value = parsed;
        }
        self.cancel();
        Ok(changed)
    }

    /// Validates and commits the draft as an `i32` within `range` and aligned to `step`.
    pub fn commit_i32(
        &mut self,
        value: &mut i32,
        range: RangeInclusive<i32>,
        step: i32,
    ) -> Result<bool, NumberValidationError> {
        let mut cur = i64::from(*value);
        let min = i64::from(*range.start());
        let max = i64::from(*range.end());
        let step = i64::from(step.max(0));
        let changed = self.commit_scaled(&mut cur, min, max, step, 0)?;
        if changed {
            let next = i32::try_from(cur).map_err(|_| {
                let err = NumberValidationError::OutOfRange;
                self.last_error = Some(err);
                err
            })?;
            *value = next;
        }
        Ok(changed)
    }
}

fn parse_scaled_i64(input: &str, decimals: u8) -> Result<i64, NumberValidationError> {
    if input.is_empty() || input == "-" || input == "." || input == "-." {
        return Err(NumberValidationError::Incomplete);
    }
    let bytes = input.as_bytes();
    let (neg, mut idx) = if bytes[0] == b'-' {
        (true, 1)
    } else {
        (false, 0)
    };
    let mut int_digits = 0usize;
    let mut frac_digits = 0u8;
    let mut seen_dot = false;
    let mut acc: i64 = 0;
    let mut has_any_digit = false;

    while idx < bytes.len() {
        let b = bytes[idx];
        idx += 1;
        match b {
            b'0'..=b'9' => {
                has_any_digit = true;
                let digit = i64::from(b - b'0');
                if seen_dot {
                    if frac_digits >= decimals {
                        return Err(NumberValidationError::TooManyDecimals);
                    }
                    frac_digits += 1;
                } else {
                    int_digits += 1;
                }
                acc = acc
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(digit))
                    .ok_or(NumberValidationError::InvalidFormat)?;
            }
            b'.' => {
                if seen_dot {
                    return Err(NumberValidationError::InvalidFormat);
                }
                seen_dot = true;
            }
            _ => return Err(NumberValidationError::InvalidFormat),
        }
    }

    if !has_any_digit || (int_digits == 0 && !seen_dot) {
        return Err(NumberValidationError::Incomplete);
    }

    while frac_digits < decimals {
        acc = acc
            .checked_mul(10)
            .ok_or(NumberValidationError::InvalidFormat)?;
        frac_digits += 1;
    }

    if neg {
        acc = acc
            .checked_neg()
            .ok_or(NumberValidationError::InvalidFormat)?;
    }
    Ok(acc)
}

/// Result returned by [`Ui::dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DialogAction {
    #[default]
    None,
    Confirmed,
    Cancelled,
}

/// Initial focus policy for modal confirmation dialogs.
///
/// Following W3C WAI-ARIA APG `dialog-modal`, irreversible actions default to
/// [`InitialFocus::Cancel`] so a carried-over confirm press cannot trigger them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum InitialFocus {
    /// Focus the safe cancel action first (recommended for irreversible actions).
    #[default]
    Cancel,
    /// Focus the confirm action first (for low-risk, reversible actions only).
    Confirm,
}

/// Zero-heap state guard enforcing safe initial focus and release-before-confirm
/// semantics for modal confirmation dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ConfirmGuard {
    initial_focus: InitialFocus,
    was_open: bool,
    awaiting_release: bool,
    committed: bool,
}

impl ConfirmGuard {
    /// Creates a guard with the specified initial focus policy.
    #[inline]
    pub const fn new(initial_focus: InitialFocus) -> Self {
        Self {
            initial_focus,
            was_open: false,
            awaiting_release: false,
            committed: false,
        }
    }

    /// Creates a safe guard for irreversible operations ([`InitialFocus::Cancel`]).
    #[inline]
    pub const fn safe() -> Self {
        Self::new(InitialFocus::Cancel)
    }

    /// Returns the configured initial focus policy.
    #[inline]
    pub const fn initial_focus(&self) -> InitialFocus {
        self.initial_focus
    }

    /// Returns `true` if the dialog opened while an input was held and is still
    /// waiting for all confirm/pointer inputs to be released before accepting a new edge.
    #[inline]
    pub const fn is_awaiting_release(&self) -> bool {
        self.awaiting_release
    }

    /// Returns `true` if a confirmation has already been committed in this open cycle.
    #[inline]
    pub const fn has_committed(&self) -> bool {
        self.committed
    }

    /// Resets the guard to its closed state.
    #[inline]
    pub fn reset(&mut self) {
        self.was_open = false;
        self.awaiting_release = false;
        self.committed = false;
    }

    /// Updates the guard for the current frame.
    ///
    /// Returns `Some(initial_focus)` on the frame the dialog transitions from closed
    /// to open, so callers can place initial focus without altering existing focus scopes.
    pub fn begin_frame(
        &mut self,
        open: bool,
        confirm_held: bool,
        pointer_down: bool,
    ) -> Option<InitialFocus> {
        if !open {
            self.reset();
            return None;
        }
        if !self.was_open {
            self.was_open = true;
            self.committed = false;
            self.awaiting_release = confirm_held || pointer_down;
            return Some(self.initial_focus);
        }
        if self.awaiting_release && !confirm_held && !pointer_down {
            self.awaiting_release = false;
        }
        None
    }

    /// Returns `true` only if a fresh confirm edge is allowed and has not yet committed.
    pub fn accept_confirm(&mut self, confirm_edge: bool) -> bool {
        if self.was_open && !self.awaiting_release && !self.committed && confirm_edge {
            self.committed = true;
            true
        } else {
            false
        }
    }
}

/// Maximum nesting depth for modal [`FocusScopeStack`] (zero-heap).
pub const MAX_FOCUS_SCOPES: usize = 8;

/// Snapshot of a single modal focus scope layer (dialog, popup, or overlay).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FocusScope {
    /// Caller-supplied identifier for this scope layer.
    pub id: u32,
    /// Active focus index inside this scope (`0..count`).
    pub focus_index: usize,
    /// Number of focusable controls inside this scope (`0` for an empty dialog).
    pub count: usize,
    /// Focus index of the control that opened this scope (restored on close if still valid).
    pub return_focus: usize,
}

/// Fixed-capacity nested focus scope stack for modal dialogs and overlays.
///
/// Traps keyboard and rotary-encoder navigation within the topmost active scope,
/// and restores focus to the triggering control (or falls back to `0` if that
/// control disappeared) when the scope closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusScopeStack {
    scopes: [FocusScope; MAX_FOCUS_SCOPES],
    depth: usize,
}

impl Default for FocusScopeStack {
    fn default() -> Self {
        Self::new()
    }
}

impl FocusScopeStack {
    const EMPTY_SCOPE: FocusScope = FocusScope {
        id: 0,
        focus_index: 0,
        count: 0,
        return_focus: 0,
    };

    /// Creates an empty focus scope stack.
    pub const fn new() -> Self {
        Self {
            scopes: [Self::EMPTY_SCOPE; MAX_FOCUS_SCOPES],
            depth: 0,
        }
    }

    /// Current nesting depth (`0` when only the background is active).
    #[inline]
    pub const fn depth(&self) -> usize {
        self.depth
    }

    /// Returns `true` when at least one modal focus scope is active.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.depth > 0
    }

    /// Returns the topmost active scope, if any.
    #[inline]
    pub const fn top(&self) -> Option<&FocusScope> {
        if self.depth == 0 {
            None
        } else {
            Some(&self.scopes[self.depth - 1])
        }
    }

    /// Returns a mutable reference to the topmost active scope, if any.
    #[inline]
    pub fn top_mut(&mut self) -> Option<&mut FocusScope> {
        if self.depth == 0 {
            None
        } else {
            Some(&mut self.scopes[self.depth - 1])
        }
    }

    /// Pushes a new modal focus scope onto the stack.
    ///
    /// Returns `false` if [`MAX_FOCUS_SCOPES`] is already reached.
    pub fn push(&mut self, id: u32, return_focus: usize, initial_focus: usize, count: usize) -> bool {
        if self.depth >= MAX_FOCUS_SCOPES {
            return false;
        }
        let clamped_focus = if count == 0 {
            0
        } else {
            initial_focus.min(count - 1)
        };
        self.scopes[self.depth] = FocusScope {
            id,
            focus_index: clamped_focus,
            count,
            return_focus,
        };
        self.depth += 1;
        true
    }

    /// Updates the focusable control count of the top scope, clamping its focus index.
    pub fn set_top_count(&mut self, count: usize) {
        if let Some(top) = self.top_mut() {
            top.count = count;
            top.focus_index = if count == 0 {
                0
            } else {
                top.focus_index.min(count - 1)
            };
        }
    }

    /// Pops the topmost scope and returns the restored focus index.
    ///
    /// If a parent scope remains active, focus is clamped to that parent's count
    /// (falling back to `0` if the saved control index is out of bounds).
    /// Otherwise, focus is clamped to `background_count` (falling back to `0`).
    pub fn pop(&mut self, background_count: usize) -> usize {
        if self.depth == 0 {
            return 0;
        }
        self.depth -= 1;
        let return_focus = self.scopes[self.depth].return_focus;
        if self.depth > 0 {
            let parent = &mut self.scopes[self.depth - 1];
            let resolved = if parent.count == 0 || return_focus >= parent.count {
                0
            } else {
                return_focus
            };
            parent.focus_index = resolved;
            resolved
        } else if background_count == 0 || return_focus >= background_count {
            0
        } else {
            return_focus
        }
    }

    /// Returns the effective focus index for the currently active layer.
    pub fn active_focus(&self, background_focus: usize, background_count: usize) -> usize {
        if let Some(top) = self.top() {
            if top.count == 0 {
                0
            } else {
                top.focus_index.min(top.count - 1)
            }
        } else if background_count == 0 {
            0
        } else {
            background_focus.min(background_count - 1)
        }
    }

    /// Steps focus by `delta` (keyboard Tab/Shift+Tab or rotary encoder).
    ///
    /// When a modal scope is active, navigation wraps strictly inside `0..top.count`
    /// and never leaks to the background. Empty scopes (`count == 0`) hold focus at `0`.
    pub fn step(
        &mut self,
        delta: isize,
        background_focus: &mut usize,
        background_count: usize,
    ) -> usize {
        if let Some(top) = self.top_mut() {
            top.focus_index = wrap_focus_index(top.focus_index, delta, top.count);
            top.focus_index
        } else {
            *background_focus = wrap_focus_index(*background_focus, delta, background_count);
            *background_focus
        }
    }
}

/// Wraps a focus index by `delta` within `0..count`, returning `0` if `count == 0`.
#[inline]
pub fn wrap_focus_index(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let len = count as isize;
    let cur = (current % count) as isize;
    ((cur + delta).rem_euclid(len)) as usize
}

/// Color theme shared across monochrome and color targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub muted_text: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub bar_bg: Color,
    pub bar_fg: Color,
    pub warning: Color,
    pub danger: Color,
}

impl Theme {
    /// High-contrast 1-bit monochrome theme for u8g2-class OLEDs (SSD1306 / SH1106 / CH1116).
    pub const MONO: Self = Self {
        bg: Color::BLACK,
        surface: Color::BLACK,
        border: Color::WHITE,
        text: Color::WHITE,
        muted_text: Color::WHITE,
        accent: Color::WHITE,
        accent_text: Color::BLACK,
        bar_bg: Color::BLACK,
        bar_fg: Color::WHITE,
        warning: Color::WHITE,
        danger: Color::WHITE,
    };

    /// Inverted daylight monochrome theme (black ink on white background).
    pub const MONO_LIGHT: Self = Self {
        bg: Color::WHITE,
        surface: Color::WHITE,
        border: Color::BLACK,
        text: Color::BLACK,
        muted_text: Color::BLACK,
        accent: Color::BLACK,
        accent_text: Color::WHITE,
        bar_bg: Color::WHITE,
        bar_fg: Color::BLACK,
        warning: Color::BLACK,
        danger: Color::BLACK,
    };

    /// Modern dark color theme for RGB565 MCUs, Linux MPUs, and desktop windows.
    pub const DARK: Self = Self {
        bg: Color::from_hex(0x10131A),
        surface: Color::from_hex(0x1C222E),
        border: Color::from_hex(0x364154),
        text: Color::from_hex(0xEEF2F7),
        muted_text: Color::from_hex(0x9AA6B8),
        accent: Color::from_hex(0x3B82F6),
        accent_text: Color::WHITE,
        bar_bg: Color::from_hex(0x252D3D),
        bar_fg: Color::from_hex(0x22C55E),
        warning: Color::from_hex(0xF59E0B),
        danger: Color::from_hex(0xEF4444),
    };

    /// Whether this theme targets a 1-bit monochrome display.
    #[inline]
    pub const fn is_mono(&self) -> bool {
        self.bg.r == self.bg.g
            && self.bg.g == self.bg.b
            && (self.bg.r == 0 || self.bg.r == 255)
            && self.accent.r == self.text.r
    }

    /// Resolves `(bg, fg, border)` colors for a semantic [`Tone`].
    pub const fn tone_colors(&self, tone: Tone) -> (Color, Color, Color) {
        if self.is_mono() {
            return match tone {
                Tone::Neutral | Tone::Info => (self.surface, self.text, self.border),
                Tone::Success | Tone::Warning | Tone::Danger => {
                    (self.accent, self.accent_text, self.border)
                }
            };
        }
        match tone {
            Tone::Neutral => (self.surface, self.text, self.border),
            Tone::Info => (
                Color::from_hex(0x1E3A5F),
                Color::from_hex(0x93C5FD),
                self.accent,
            ),
            Tone::Success => (
                Color::from_hex(0x143824),
                Color::from_hex(0x86EFAC),
                self.bar_fg,
            ),
            Tone::Warning => (
                Color::from_hex(0x3B2A11),
                Color::from_hex(0xFDE68A),
                self.warning,
            ),
            Tone::Danger => (
                Color::from_hex(0x3F181C),
                Color::from_hex(0xFCA5A5),
                self.danger,
            ),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::DARK
    }
}

/// Immediate-mode per-frame input snapshot (unifies mouse, touch, keypad, and rotary encoder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Input {
    /// Current pointer/touch position in physical pixels, if any.
    pub pointer: Option<(i32, i32)>,
    /// Pointer/touch is currently held down.
    pub pointer_down: bool,
    /// Pointer/touch was clicked/released this frame.
    pub pointer_clicked: bool,
    /// Confirm key / rotary encoder press this frame.
    pub confirm: bool,
}

/// Inline interaction result returned by widgets (CPUI immediate-mode style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Response {
    pub rect: IRect,
    pub clicked: bool,
    pub changed: bool,
    pub focused: bool,
    pub hovered: bool,
}

/// Sort direction requested or currently active for a table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Table sort specification owned by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TableSort {
    pub column: usize,
    pub direction: SortDirection,
}

impl TableSort {
    /// Returns the next sort intent when the user clicks `column`.
    #[inline]
    pub const fn toggled(self, column: usize) -> Self {
        if self.column == column {
            Self {
                column,
                direction: self.direction.toggle(),
            }
        } else {
            Self {
                column,
                direction: SortDirection::Ascending,
            }
        }
    }
}

/// Caller-supplied column descriptor for [`Ui::data_table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableColumn<'a> {
    pub header: &'a str,
    pub width: i32,
    pub sortable: bool,
}

/// Persistent view state for [`Ui::data_table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TableState {
    pub scroll_y: i32,
    pub scroll_x: i32,
    pub selected_key: Option<u64>,
    pub sort: Option<TableSort>,
}

/// On-demand data provider for [`Ui::data_table`].
pub trait TableDataSource<const COLS: usize> {
    fn row_count(&self) -> usize;
    fn row_key(&self, row: usize) -> u64;
    fn cell_text(&mut self, row: usize, col: usize) -> &str;
}

/// Layout and interaction output from [`Ui::data_table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TableOutput {
    pub rect: IRect,
    pub header_rect: IRect,
    pub body_rect: IRect,
    pub sort_request: Option<TableSort>,
    pub selected_key: Option<u64>,
    pub visible_range: (usize, usize),
}

impl Response {
    #[inline]
    pub const fn clicked(self) -> bool {
        self.clicked
    }

    #[inline]
    pub const fn changed(self) -> bool {
        self.changed
    }

    #[inline]
    pub const fn focused(self) -> bool {
        self.focused
    }
}

/// Layout axis direction for [`Style::column`] / [`Style::row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    #[default]
    Col,
    Row,
}

/// Configuration for a single panel border edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BorderSide {
    pub width: u8,
    pub color: Color,
}

impl BorderSide {
    pub const NONE: Self = Self {
        width: 0,
        color: Color::TRANSPARENT,
    };

    #[inline]
    pub const fn new(width: u8, color: Color) -> Self {
        Self { width, color }
    }
}

/// Per-side panel border widths and colors (horizontal edges own corners; no double-blending).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BorderSides {
    pub top: BorderSide,
    pub right: BorderSide,
    pub bottom: BorderSide,
    pub left: BorderSide,
}

impl BorderSides {
    pub const NONE: Self = Self {
        top: BorderSide::NONE,
        right: BorderSide::NONE,
        bottom: BorderSide::NONE,
        left: BorderSide::NONE,
    };

    #[inline]
    pub const fn all(width: u8, color: Color) -> Self {
        let s = BorderSide::new(width, color);
        Self { top: s, right: s, bottom: s, left: s }
    }

    #[inline]
    pub const fn with_top(mut self, width: u8, color: Color) -> Self {
        self.top = BorderSide::new(width, color);
        self
    }

    #[inline]
    pub const fn with_right(mut self, width: u8, color: Color) -> Self {
        self.right = BorderSide::new(width, color);
        self
    }

    #[inline]
    pub const fn with_bottom(mut self, width: u8, color: Color) -> Self {
        self.bottom = BorderSide::new(width, color);
        self
    }

    #[inline]
    pub const fn with_left(mut self, width: u8, color: Color) -> Self {
        self.left = BorderSide::new(width, color);
        self
    }

    #[inline]
    pub fn clamped_pair(a: u8, b: u8, limit: i32) -> (i32, i32) {
        if limit <= 0 {
            return (0, 0);
        }
        let a = a as i32;
        let b = b as i32;
        if a + b <= limit {
            return (a, b);
        }
        let ca = a.min(limit / 2);
        let cb = b.min(limit - ca);
        (ca, cb)
    }
}

/// Chained layout & appearance style (`Style::column().p(8).gap(4).bg(...)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub axis: Axis,
    pub pad_x: i32,
    pub pad_y: i32,
    pub gap: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub bg: Option<Color>,
    pub border: Option<Color>,
    pub border_sides: Option<BorderSides>,
    pub fg: Option<Color>,
    pub rounded: u8,
}

impl Style {
    #[inline]
    pub const fn new() -> Self {
        Self {
            axis: Axis::Col,
            pad_x: 0,
            pad_y: 0,
            gap: 0,
            width: None,
            height: None,
            bg: None,
            border: None,
            border_sides: None,
            fg: None,
            rounded: 0,
        }
    }

    #[inline]
    pub const fn border_sides(mut self, sides: BorderSides) -> Self {
        self.border_sides = Some(sides);
        self
    }

    /// Vertical column container style (matches `cpui::Style::column()`).
    #[inline]
    pub const fn column() -> Self {
        Self::new()
    }

    /// Horizontal row container style (matches `cpui::Style::row()`).
    #[inline]
    pub const fn row() -> Self {
        let mut s = Self::new();
        s.axis = Axis::Row;
        s
    }

    #[inline]
    pub const fn p(mut self, pad: i32) -> Self {
        self.pad_x = pad;
        self.pad_y = pad;
        self
    }

    #[inline]
    pub const fn px(mut self, pad_x: i32) -> Self {
        self.pad_x = pad_x;
        self
    }

    #[inline]
    pub const fn py(mut self, pad_y: i32) -> Self {
        self.pad_y = pad_y;
        self
    }

    #[inline]
    pub const fn gap(mut self, gap: i32) -> Self {
        self.gap = gap;
        self
    }

    #[inline]
    pub const fn w(mut self, width: i32) -> Self {
        self.width = Some(width);
        self
    }

    #[inline]
    pub const fn h(mut self, height: i32) -> Self {
        self.height = Some(height);
        self
    }

    #[inline]
    pub const fn bg(mut self, color: Color) -> Self {
        self.bg = Some(color);
        self
    }

    #[inline]
    pub const fn border(mut self, color: Color) -> Self {
        self.border = Some(color);
        self
    }

    #[inline]
    pub const fn fg(mut self, color: Color) -> Self {
        self.fg = Some(color);
        self
    }

    /// Pixel chamfer corner radius (`0` = sharp, `>= 1` = crisp 1px pixel-art rounded corners).
    #[inline]
    pub const fn rounded(mut self, radius: u8) -> Self {
        self.rounded = radius;
        self
    }
}

/// Maximum explicit keys tracked per frame for zero-heap duplicate-key diagnostics.
const MAX_SEEN_KEYS: usize = 32;

/// Immediate-mode UI builder bound to a [`Canvas`] (strip, OLED page, or full surface).
pub struct Ui<'a, C: Canvas + ?Sized> {
    canvas: &'a mut C,
    anim: Option<&'a mut (dyn AnimContext + 'static)>,
    font: &'static dyn TextFont,
    bounds: IRect,
    cursor_x: i32,
    cursor_y: i32,
    direction: Axis,
    gap: i32,
    has_child: bool,
    theme: Theme,
    input: Input,
    focus_index: usize,
    focus_cursor: usize,
    adjust_delta: i32,
    anim_seq: usize,
    anim_scope: AnimKey,
    explicit_key: Option<AnimKey>,
    focus_key: Option<AnimKey>,
    pressed_key: Option<AnimKey>,
    duplicate_keys: usize,
    seen_keys: [u64; MAX_SEEN_KEYS],
    seen_key_count: usize,
}

impl<'a, C: Canvas + ?Sized> Ui<'a, C> {
    /// Creates a root UI context covering `screen` (vertical column layout by default).
    pub fn new(canvas: &'a mut C, screen: IRect, theme: Theme, input: Input) -> Self {
        Self {
            canvas,
            anim: None,
            font: &FONT_5X7,
            bounds: screen,
            cursor_x: screen.x0,
            cursor_y: screen.y0,
            direction: Axis::Col,
            gap: 0,
            has_child: false,
            theme,
            input,
            focus_index: 0,
            focus_cursor: 0,
            adjust_delta: 0,
            anim_seq: 0,
            anim_scope: AnimKey::ROOT,
            explicit_key: None,
            focus_key: None,
            pressed_key: None,
            duplicate_keys: 0,
            seen_keys: [0; MAX_SEEN_KEYS],
            seen_key_count: 0,
        }
    }

    /// Selects the active [`TextFont`] (e.g. [`crate::FONT_CJK_12_1BPP`], [`crate::FONT_CJK_15_4BPP`], [`crate::FONT_CJK_20_4BPP`]).
    #[inline]
    pub fn with_font(mut self, font: &'static dyn TextFont) -> Self {
        self.font = font;
        self
    }

    /// Dynamically switches the active [`TextFont`] for subsequent widgets in this container.
    #[inline]
    pub fn set_font(&mut self, font: &'static dyn TextFont) {
        self.font = font;
    }

    /// Active [`TextFont`] reference.
    #[inline]
    pub fn font(&self) -> &'static dyn TextFont {
        self.font
    }

    /// Temporarily overrides [`Self::font`] inside `f`, restoring the previous font afterwards.
    pub fn with_scoped_font(&mut self, font: &'static dyn TextFont, f: impl FnOnce(&mut Self)) {
        let prev = self.font;
        self.font = font;
        f(self);
        self.font = prev;
    }

    /// Attaches a zero-heap [`crate::Animator`] enabling automatic widget & custom animations.
    #[inline]
    pub fn with_animator(mut self, anim: &'a mut (dyn AnimContext + 'static)) -> Self {
        self.anim = Some(anim);
        self
    }

    /// Sets the currently focused interactive widget index (for keypad/encoder navigation).
    #[inline]
    pub fn with_focus(mut self, focus_index: usize) -> Self {
        self.focus_index = focus_index;
        self
    }

    /// Attaches an encoder/arrow value adjustment delta for focused sliders, selects & steppers.
    #[inline]
    pub fn with_adjust(mut self, delta: i32) -> Self {
        self.adjust_delta = delta;
        self
    }

    /// Current theme.
    #[inline]
    pub const fn theme(&self) -> Theme {
        self.theme
    }

    /// Underlying canvas reference.
    #[inline]
    pub fn canvas_mut(&mut self) -> &mut C {
        self.canvas
    }

    /// Total interactive widgets visited so far (useful for wrapping rotary encoder focus).
    #[inline]
    pub const fn focusable_count(&self) -> usize {
        self.focus_cursor
    }

    /// Remaining layout area inside this container.
    #[inline]
    pub const fn available_rect(&self) -> IRect {
        IRect {
            x0: self.cursor_x,
            y0: self.cursor_y,
            x1: self.bounds.x1,
            y1: self.bounds.y1,
        }
    }

    fn next_widget_key(&mut self, tag: &[u8]) -> AnimKey {
        if let Some(k) = self.explicit_key {
            return k.combine(AnimKey::from_bytes(tag));
        }
        let seq = self.anim_seq;
        self.anim_seq = self.anim_seq.wrapping_add(1);
        AnimKey::from_bytes(tag).with_index(seq)
    }

    fn record_explicit_key(&mut self, key: AnimKey) {
        let mut i = 0;
        while i < self.seen_key_count {
            if self.seen_keys[i] == key.0 {
                self.duplicate_keys = self.duplicate_keys.saturating_add(1);
                return;
            }
            i += 1;
        }
        if self.seen_key_count < MAX_SEEN_KEYS {
            self.seen_keys[self.seen_key_count] = key.0;
            self.seen_key_count += 1;
        }
    }

    /// Sets the currently focused stable business key (follows items across reorders/inserts).
    #[inline]
    pub fn with_focus_key(mut self, key: impl Into<AnimKey>) -> Self {
        self.focus_key = Some(key.into());
        self
    }

    /// Sets the currently pressed stable business key (follows items across reorders/inserts).
    #[inline]
    pub fn with_pressed_key(mut self, key: impl Into<AnimKey>) -> Self {
        self.pressed_key = Some(key.into());
        self
    }

    /// Runs `f` with a child animation scope combined with the current parent scope.
    pub fn with_key_scope(&mut self, scope: impl Into<AnimKey>, f: impl FnOnce(&mut Self)) {
        let prev_scope = self.anim_scope;
        self.anim_scope = prev_scope.combine(scope.into());
        f(self);
        self.anim_scope = prev_scope;
    }

    /// Runs `f` with an explicit business key combined with the current parent scope.
    ///
    /// Duplicate combined keys within the same frame increment [`Self::duplicate_key_count`].
    pub fn with_key(&mut self, key: impl Into<AnimKey>, f: impl FnOnce(&mut Self)) {
        let prev_key = self.explicit_key;
        let combined = self.anim_scope.combine(key.into());
        self.record_explicit_key(combined);
        self.explicit_key = Some(combined);
        f(self);
        self.explicit_key = prev_key;
    }

    /// Number of duplicate explicit keys detected in this frame.
    #[inline]
    pub const fn duplicate_key_count(&self) -> usize {
        self.duplicate_keys
    }

    /// Returns `true` if `key` (combined with the current scope) matches the focused key.
    #[inline]
    pub fn is_key_focused(&self, key: impl Into<AnimKey>) -> bool {
        let combined = self.anim_scope.combine(key.into());
        self.focus_key == Some(combined)
    }

    /// Returns `true` if `key` (combined with the current scope) matches the pressed key.
    #[inline]
    pub fn is_key_pressed(&self, key: impl Into<AnimKey>) -> bool {
        let combined = self.anim_scope.combine(key.into());
        self.pressed_key == Some(combined)
    }

    /// Eases a scalar value toward `target` using [`Motion::DEFAULT`] (`120 ms` `EaseOut`, matches `cpui::Ui::animate`).
    ///
    /// Automatically marks the current container bounds dirty while the transition is in flight.
    pub fn animate(&mut self, key: impl Into<AnimKey>, target: f32) -> f32 {
        self.animate_with(key, target, Motion::DEFAULT)
    }

    /// Eases a scalar value toward `target` with custom [`Motion`] (`seconds` + [`crate::Easing`], matches `cpui::Ui::animate_with`).
    pub fn animate_with(&mut self, key: impl Into<AnimKey>, target: f32, motion: Motion) -> f32 {
        let dirty = self.bounds;
        match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key.into(), 0, target, motion, Some(dirty)),
            None => target,
        }
    }

    /// Eases a boolean state between `0.0` (`false`) and `1.0` (`true`) with `motion`.
    pub fn animate_bool(&mut self, key: impl Into<AnimKey>, on: bool, motion: Motion) -> f32 {
        self.animate_with(key, if on { 1.0 } else { 0.0 }, motion)
    }

    /// Eases a pixel coordinate or length toward `target` where the whole move takes `motion.seconds`.
    pub fn animate_length(&mut self, key: impl Into<AnimKey>, target: f32, motion: Motion) -> f32 {
        let dirty = self.bounds;
        match self.anim.as_deref_mut() {
            Some(a) => a.step_length(key.into(), 0, target, motion, Some(dirty)),
            None => target,
        }
    }

    fn alloc_rect(&mut self, w: i32, h: i32) -> IRect {
        if self.has_child {
            match self.direction {
                Axis::Col => self.cursor_y = self.cursor_y.saturating_add(self.gap),
                Axis::Row => self.cursor_x = self.cursor_x.saturating_add(self.gap),
            }
        }
        let rect = IRect::new(self.cursor_x, self.cursor_y, w.max(0), h.max(0));
        match self.direction {
            Axis::Col => self.cursor_y = rect.y1,
            Axis::Row => self.cursor_x = rect.x1,
        }
        self.has_child = true;
        rect
    }

    fn paint_box_with_sides(
        &mut self,
        rect: IRect,
        bg: Option<Color>,
        border: Option<Color>,
        border_sides: Option<BorderSides>,
        rounded: u8,
    ) {
        if let Some(sides) = border_sides {
            if let Some(bg_c) = bg {
                self.canvas.fill_rect(rect, bg_c);
            }
            let (ct, cb) = BorderSides::clamped_pair(sides.top.width, sides.bottom.width, rect.height());
            let (cl, cr) = BorderSides::clamped_pair(sides.left.width, sides.right.width, rect.width());
            if ct > 0 {
                self.canvas.fill_rect(IRect::new(rect.x0, rect.y0, rect.width(), ct), sides.top.color);
            }
            if cb > 0 {
                self.canvas.fill_rect(IRect::new(rect.x0, rect.y1 - cb, rect.width(), cb), sides.bottom.color);
            }
            let inner_y0 = rect.y0 + ct;
            let inner_h = rect.height() - ct - cb;
            if inner_h > 0 {
                if cl > 0 {
                    self.canvas.fill_rect(IRect::new(rect.x0, inner_y0, cl, inner_h), sides.left.color);
                }
                if cr > 0 {
                    self.canvas.fill_rect(IRect::new(rect.x1 - cr, inner_y0, cr, inner_h), sides.right.color);
                }
            }
        } else {
            self.paint_box(rect, bg, border, rounded);
        }
    }

    fn paint_box(&mut self, rect: IRect, bg: Option<Color>, border: Option<Color>, rounded: u8) {
        if rect.is_empty() {
            return;
        }
        let w = rect.width();
        let h = rect.height();
        if rounded == 0 || w < 4 || h < 4 {
            match (bg, border) {
                (Some(bg_c), Some(bd_c)) => {
                    if w > 2 && h > 2 {
                        self.canvas
                            .fill_rect(IRect::new(rect.x0 + 1, rect.y0 + 1, w - 2, h - 2), bg_c);
                    }
                    self.canvas.stroke_rect(rect, 1, bd_c);
                }
                (Some(bg_c), None) => {
                    self.canvas.fill_rect(rect, bg_c);
                }
                (None, Some(bd_c)) => {
                    self.canvas.stroke_rect(rect, 1, bd_c);
                }
                (None, None) => {}
            }
        } else {
            match (bg, border) {
                (Some(bg_c), Some(bd_c)) => {
                    self.canvas
                        .fill_rect(IRect::new(rect.x0 + 1, rect.y0 + 1, w - 2, h - 2), bg_c);
                    self.canvas.draw_hline(rect.x0 + 1, rect.y0, w - 2, bd_c);
                    self.canvas
                        .draw_hline(rect.x0 + 1, rect.y1 - 1, w - 2, bd_c);
                    self.canvas.draw_vline(rect.x0, rect.y0 + 1, h - 2, bd_c);
                    self.canvas
                        .draw_vline(rect.x1 - 1, rect.y0 + 1, h - 2, bd_c);
                }
                (Some(bg_c), None) => {
                    self.canvas.draw_hline(rect.x0 + 1, rect.y0, w - 2, bg_c);
                    self.canvas
                        .fill_rect(IRect::new(rect.x0, rect.y0 + 1, w, h - 2), bg_c);
                    self.canvas
                        .draw_hline(rect.x0 + 1, rect.y1 - 1, w - 2, bg_c);
                }
                (None, Some(bd_c)) => {
                    self.canvas.draw_hline(rect.x0 + 1, rect.y0, w - 2, bd_c);
                    self.canvas
                        .draw_hline(rect.x0 + 1, rect.y1 - 1, w - 2, bd_c);
                    self.canvas.draw_vline(rect.x0, rect.y0 + 1, h - 2, bd_c);
                    self.canvas
                        .draw_vline(rect.x1 - 1, rect.y0 + 1, h - 2, bd_c);
                }
                (None, None) => {}
            }
        }
    }

    fn build_container(
        &mut self,
        direction: Axis,
        style: Style,
        f: impl FnOnce(&mut Ui<'_, C>),
    ) -> IRect {
        let avail = self.available_rect();
        let w = style.width.unwrap_or_else(|| avail.width());
        let h = style.height.unwrap_or_else(|| avail.height());
        let outer = self.alloc_rect(w, h);

        self.paint_box(outer, style.bg, style.border, style.rounded);

        let inner = IRect {
            x0: outer.x0 + style.pad_x,
            y0: outer.y0 + style.pad_y,
            x1: (outer.x1 - style.pad_x).max(outer.x0 + style.pad_x),
            y1: (outer.y1 - style.pad_y).max(outer.y0 + style.pad_y),
        };

        let mut child = Ui {
            canvas: self.canvas,
            anim: self.anim.as_deref_mut(),
            font: self.font,
            bounds: inner,
            cursor_x: inner.x0,
            cursor_y: inner.y0,
            direction,
            gap: style.gap,
            has_child: false,
            theme: self.theme,
            input: self.input,
            focus_index: self.focus_index,
            focus_cursor: self.focus_cursor,
            adjust_delta: self.adjust_delta,
            anim_seq: self.anim_seq,
            anim_scope: self.anim_scope,
            explicit_key: self.explicit_key,
            focus_key: self.focus_key,
            pressed_key: self.pressed_key,
            duplicate_keys: self.duplicate_keys,
            seen_keys: self.seen_keys,
            seen_key_count: self.seen_key_count,
        };
        f(&mut child);
        self.focus_cursor = child.focus_cursor;
        self.anim_seq = child.anim_seq;
        self.duplicate_keys = child.duplicate_keys;
        self.seen_keys = child.seen_keys;
        self.seen_key_count = child.seen_key_count;
        outer
    }

    /// Places a sub-UI directly at absolute physical coordinates `rect` (used by Visual UI Designer
    /// layouts and free-form HUD overlays while sharing focus, input, font, and [`crate::Animator`]).
    pub fn at(&mut self, rect: IRect, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        let mut child = Ui {
            canvas: self.canvas,
            anim: self.anim.as_deref_mut(),
            font: self.font,
            bounds: rect,
            cursor_x: rect.x0,
            cursor_y: rect.y0,
            direction: Axis::Col,
            gap: 2,
            has_child: false,
            theme: self.theme,
            input: self.input,
            focus_index: self.focus_index,
            focus_cursor: self.focus_cursor,
            adjust_delta: self.adjust_delta,
            anim_seq: self.anim_seq,
            anim_scope: self.anim_scope,
            explicit_key: self.explicit_key,
            focus_key: self.focus_key,
            pressed_key: self.pressed_key,
            duplicate_keys: self.duplicate_keys,
            seen_keys: self.seen_keys,
            seen_key_count: self.seen_key_count,
        };
        f(&mut child);
        self.focus_cursor = child.focus_cursor;
        self.anim_seq = child.anim_seq;
        self.duplicate_keys = child.duplicate_keys;
        self.seen_keys = child.seen_keys;
        self.seen_key_count = child.seen_key_count;
        rect
    }

    /// Generic container using `style.axis` (`Style::column()` or `Style::row()`, matches `cpui`).
    pub fn container(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(style.axis, style, f)
    }

    /// Vertical stack container (`col`).
    pub fn col(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(Axis::Col, style, f)
    }

    /// Horizontal stack container (`row`).
    pub fn row(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(Axis::Row, style, f)
    }

    /// Elevated surface card container (`surface` fill + `1px` border + padding).
    pub fn card(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        let s = Style {
            bg: Some(style.bg.unwrap_or(self.theme.surface)),
            border: Some(style.border.unwrap_or(self.theme.border)),
            pad_x: if style.pad_x == 0 { 6 } else { style.pad_x },
            pad_y: if style.pad_y == 0 { 5 } else { style.pad_y },
            gap: if style.gap == 0 { 4 } else { style.gap },
            ..style
        };
        self.build_container(s.axis, s, f)
    }

    /// Advances layout cursor by `size` pixels along the current axis.
    pub fn spacer(&mut self, size: i32) {
        if size <= 0 {
            return;
        }
        match self.direction {
            Axis::Col => self.cursor_y = self.cursor_y.saturating_add(size),
            Axis::Row => self.cursor_x = self.cursor_x.saturating_add(size),
        }
    }

    /// Draws a 1-pixel separator line spanning the available cross-axis dimension.
    pub fn divider(&mut self) -> IRect {
        let avail = self.available_rect();
        let rect = match self.direction {
            Axis::Col => self.alloc_rect(avail.width(), 1),
            Axis::Row => self.alloc_rect(1, avail.height()),
        };
        self.canvas.fill_rect(rect, self.theme.border);
        rect
    }

    /// Vector icon from [`cpui_icons::IconName`] rendered at `size × size` physical pixels (matches `cpui::Ui::icon`).
    #[inline]
    pub fn icon(&mut self, name: IconName, size: i32, color: Color) -> Response {
        let rect = self.alloc_rect(size, size);
        draw_shapes_rotated(self.canvas, &name.shapes(), rect.x0, rect.y0, size, 0.0, color);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Rotated vector icon (`angle_deg` clockwise) — great for spinning `Loader`/`Refresh` or disclosure chevrons.
    #[inline]
    pub fn icon_rotated(
        &mut self,
        name: IconName,
        size: i32,
        angle_deg: f32,
        color: Color,
    ) -> Response {
        let rect = self.alloc_rect(size, size);
        draw_shapes_rotated(
            self.canvas,
            &name.shapes(),
            rect.x0,
            rect.y0,
            size,
            angle_deg,
            color,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Emphasized section heading with subtle accent underline bar (matches `cpui::Ui::heading`).
    pub fn heading(&mut self, text: &str) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let rect = self.alloc_rect(tw, th + 3);
        draw_text_line(self.font, self.canvas, rect.x0, rect.y0, text, self.theme.text, None);
        self.canvas
            .draw_hline(rect.x0, rect.y0 + th + 1, tw.min(32), self.theme.accent);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Renders a text label using the active [`TextFont`].
    pub fn label(&mut self, text: &str) -> Response {
        self.label_with(text, Style::new())
    }

    /// Secondary muted text label.
    pub fn muted(&mut self, text: &str) -> Response {
        self.label_with(text, Style::new().fg(self.theme.muted_text))
    }

    /// Renders a single-line text label with an explicit [`TextFont`] (e.g. `12px`/`15px`/`20px` CJK AA font).
    pub fn text_sized(
        &mut self,
        text: &str,
        font: &'static dyn TextFont,
        color: Color,
    ) -> Response {
        let (tw, th) = font.measure_line(text);
        let rect = self.alloc_rect(tw, th);
        draw_text_line(font, self.canvas, rect.x0, rect.y0, text, color, None);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Renders a read-only adaptive key/value description list.
    ///
    /// Short labels in the same group share a capped width (`options.max_label_width`).
    /// When the remaining width for values falls below `options.min_value_width`, the
    /// entire group switches to [`DescriptionOrientation::Stacked`]. Read-only values
    /// never allocate or consume input focus.
    pub fn description_list(
        &mut self,
        items: &[DescriptionItem<'_>],
        options: DescriptionListOptions,
    ) -> DescriptionListLayout {
        let avail_w = self.available_rect().width().max(0);
        if items.is_empty() {
            let rect = self.alloc_rect(avail_w, 0);
            return DescriptionListLayout {
                rect,
                orientation: DescriptionOrientation::Stacked,
                label_width: 0,
                value_width: avail_w,
                item_count: 0,
            };
        }

        let max_label_cap = options.max_label_width.max(0);
        let col_gap = options.column_gap.max(0);
        let row_gap = options.row_gap.max(0);
        let stack_gap = options.stack_gap.max(0);

        let mut shared_label_w = 0i32;
        for item in items {
            let (lw, _) = self.font.measure_line(item.label);
            if lw > shared_label_w {
                shared_label_w = lw;
            }
        }
        if shared_label_w > max_label_cap {
            shared_label_w = max_label_cap;
        }

        let remaining_w = avail_w.saturating_sub(shared_label_w).saturating_sub(col_gap);
        let (orientation, label_w, value_w) =
            if avail_w > 0 && remaining_w >= options.min_value_width.max(0) {
                (DescriptionOrientation::Horizontal, shared_label_w, remaining_w)
            } else {
                (DescriptionOrientation::Stacked, avail_w, avail_w)
            };

        let mut total_h = 0i32;
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                total_h = total_h.saturating_add(row_gap);
            }
            let val_text = if item.value.is_empty() {
                options.empty_placeholder
            } else {
                item.value
            };
            let (_, lh) = measure_text_wrapped(self.font, item.label, label_w.max(1));
            let (_, vh) = measure_text_wrapped(self.font, val_text, value_w.max(1));
            let item_h = match orientation {
                DescriptionOrientation::Horizontal => lh.max(vh),
                DescriptionOrientation::Stacked => lh.saturating_add(stack_gap).saturating_add(vh),
            };
            total_h = total_h.saturating_add(item_h);
        }

        let rect = self.alloc_rect(avail_w, total_h);
        if !rect.intersect(self.canvas.clip_rect()).is_empty() {
            let mut y = rect.y0;
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    y = y.saturating_add(row_gap);
                }
                let is_empty = item.value.is_empty();
                let val_text = if is_empty {
                    options.empty_placeholder
                } else {
                    item.value
                };
                let val_color = if is_empty {
                    self.theme.muted_text
                } else {
                    self.theme.text
                };
                let (_, lh) = measure_text_wrapped(self.font, item.label, label_w.max(1));
                let (_, vh) = measure_text_wrapped(self.font, val_text, value_w.max(1));
                match orientation {
                    DescriptionOrientation::Horizontal => {
                        draw_text_wrapped(
                            self.font,
                            self.canvas,
                            rect.x0,
                            y,
                            label_w.max(1),
                            item.label,
                            self.theme.muted_text,
                        );
                        draw_text_wrapped(
                            self.font,
                            self.canvas,
                            rect.x0.saturating_add(label_w).saturating_add(col_gap),
                            y,
                            value_w.max(1),
                            val_text,
                            val_color,
                        );
                        y = y.saturating_add(lh.max(vh));
                    }
                    DescriptionOrientation::Stacked => {
                        draw_text_wrapped(
                            self.font,
                            self.canvas,
                            rect.x0,
                            y,
                            label_w.max(1),
                            item.label,
                            self.theme.muted_text,
                        );
                        let vy = y.saturating_add(lh).saturating_add(stack_gap);
                        draw_text_wrapped(
                            self.font,
                            self.canvas,
                            rect.x0,
                            vy,
                            value_w.max(1),
                            val_text,
                            val_color,
                        );
                        y = vy.saturating_add(vh);
                    }
                }
            }
        }

        DescriptionListLayout {
            rect,
            orientation,
            label_width: label_w,
            value_width: value_w,
            item_count: items.len(),
        }
    }

    /// Multi-line auto-wrapped paragraph supporting mixed Chinese CJK + English word wrapping!
    pub fn paragraph(&mut self, text: &str, max_width: Option<i32>) -> IRect {
        let avail_w = max_width.unwrap_or_else(|| self.available_rect().width()).max(12);
        let (_, total_h) = measure_text_wrapped(self.font, text, avail_w);
        let rect = self.alloc_rect(avail_w, total_h);
        if !rect.intersect(self.canvas.clip_rect()).is_empty() {
            draw_text_wrapped(
                self.font,
                self.canvas,
                rect.x0,
                rect.y0,
                avail_w,
                text,
                self.theme.text,
            );
        }
        rect
    }

    /// Renders a styled text label.
    pub fn label_with(&mut self, text: &str, style: Style) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let w = style.width.unwrap_or(tw + style.pad_x * 2);
        let h = style.height.unwrap_or(th + style.pad_y * 2);
        let rect = self.alloc_rect(w, h);
        self.paint_box(rect, style.bg, style.border, style.rounded);
        let fg = style.fg.unwrap_or(self.theme.text);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + style.pad_x,
            rect.y0 + style.pad_y,
            text,
            fg,
            None,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Semantic pill/chip status badge (matches `cpui::Badge` + `cpui::Tone`).
    pub fn badge(&mut self, text: &str, tone: Tone) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let (bg, fg, border) = self.theme.tone_colors(tone);
        let rect = self.alloc_rect(tw + 8, th + 4);
        self.paint_box(rect, Some(bg), Some(border), 1);
        draw_text_line(self.font, self.canvas, rect.x0 + 4, rect.y0 + 2, text, fg, None);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Compact user / node avatar chip with live [`StatusState`] corner dot (matches `cpui::Avatar`).
    pub fn avatar(&mut self, initials: &str, status: StatusState) -> Response {
        let fh = self.font.line_height();
        let h = (fh + 6).max(13);
        let w = (h + 3).max(16);
        let rect = self.alloc_rect(w, h);
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.border), 1);
        let mut short = FixedText::<8>::new();
        for ch in initials.chars().take(2) {
            let _ = short.push_str(ch.encode_utf8(&mut [0; 4]));
        }
        let (tw, th) = self.font.measure_line(short.as_str());
        let tx = rect.x0 + (rect.width() - tw).max(0) / 2;
        let ty = rect.y0 + (rect.height() - th).max(0) / 2;
        draw_text_line(
            self.font,
            self.canvas,
            tx,
            ty,
            short.as_str(),
            self.theme.text,
            None,
        );

        let dot_color = if self.theme.is_mono() {
            match status {
                StatusState::Offline => self.theme.bg,
                _ => self.theme.accent,
            }
        } else {
            match status {
                StatusState::Online => self.theme.bar_fg,
                StatusState::Busy => self.theme.danger,
                StatusState::Warning => self.theme.warning,
                StatusState::Offline => self.theme.muted_text,
            }
        };
        let dot = IRect::new(rect.x1 - 4, rect.y1 - 4, 3, 3);
        self.canvas.fill_rect(dot, dot_color);
        if status == StatusState::Offline {
            self.canvas.stroke_rect(dot, 1, self.theme.border);
        }
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Animated sweeping shimmer placeholder bar for loading states (matches `cpui::Ui::skeleton`).
    pub fn skeleton(&mut self, width: i32, height: i32, phase: u32) -> IRect {
        let rect = self.alloc_rect(width, height);
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.border), 1);
        let inner_w = (width - 4).max(1);
        let band_w = (inner_w / 3).max(4);
        let travel = (inner_w + band_w) as u32;
        let pos = ((phase * 3) % travel.max(1)) as i32 - band_w;
        let x0 = (rect.x0 + 2 + pos).clamp(rect.x0 + 1, rect.x1 - 1);
        let x1 = (rect.x0 + 2 + pos + band_w).clamp(rect.x0 + 1, rect.x1 - 1);
        if x1 > x0 && rect.height() > 2 {
            let shimmer_c = if self.theme.is_mono() {
                self.theme.accent
            } else {
                self.theme.surface.lerp(self.theme.border, 0.75)
            };
            self.canvas.fill_rect(
                IRect {
                    x0,
                    y0: rect.y0 + 1,
                    x1,
                    y1: rect.y1 - 1,
                },
                shimmer_c,
            );
        }
        rect
    }

    /// Keycap shortcut indicator (`[UP]`, `[OK]`, `[TAB]`, matches `cpui::Kbd`).
    pub fn kbd(&mut self, key: &str) -> Response {
        let (tw, th) = self.font.measure_line(key);
        let rect = self.alloc_rect(tw + 6, th + 4);
        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 3,
            rect.y0 + 2,
            key,
            self.theme.muted_text,
            None,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Callout alert banner with left accent stripe and automatic multi-line CJK/word wrapping (matches `cpui::Alert`).
    pub fn alert(&mut self, tone: Tone, title: &str, message: &str) -> IRect {
        let (bg, fg, border) = self.theme.tone_colors(tone);
        let avail_w = self.available_rect().width();
        let fh = self.font.line_height();
        let has_msg = !message.is_empty();
        let inner_txt_w = (avail_w - 10).max(12);
        let msg_h = if has_msg {
            measure_text_wrapped(self.font, message, inner_txt_w).1
        } else {
            0
        };
        let h = if has_msg {
            (fh + msg_h + 9).max(24)
        } else {
            (fh + 6).max(13)
        };
        let rect = self.alloc_rect(avail_w, h);
        self.canvas.fill_rect(rect, bg);
        self.canvas.stroke_rect(rect, 1, border);
        self.canvas
            .fill_rect(IRect::new(rect.x0, rect.y0, 3, rect.height()), border);
        draw_text_line(self.font, self.canvas, rect.x0 + 6, rect.y0 + 3, title, fg, None);
        if has_msg {
            draw_text_wrapped(
                self.font,
                self.canvas,
                rect.x0 + 6,
                rect.y0 + fh + 6,
                inner_txt_w,
                message,
                self.theme.text,
            );
        }
        rect
    }

    /// Renders an opaque horizontal progress bar compatible with [`IRect::bar_damage`].
    pub fn bar(&mut self, width: i32, height: i32, filled_px: u32) -> Response {
        let key = self.next_widget_key(b"bar");
        let rect = self.alloc_rect(width, height);
        let shown_px = match self.anim.as_deref_mut() {
            Some(a) => {
                (a.step_length(key, 0, filled_px as f32, Motion::REVEAL, Some(rect)) + 0.5) as u32
            }
            None => filled_px,
        };
        self.canvas
            .draw_bar(rect, shown_px, self.theme.bar_fg, self.theme.bar_bg);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Renders a 1px-framed opaque horizontal progress bar compatible with [`IRect::bar_damage`].
    pub fn bar_framed(
        &mut self,
        width: i32,
        height: i32,
        filled_px: u32,
        border: Color,
    ) -> Response {
        let key = self.next_widget_key(b"bar_framed");
        let outer = self.alloc_rect(width, height);
        self.canvas.stroke_rect(outer, 1, border);
        let inner = IRect {
            x0: outer.x0 + 1,
            y0: outer.y0 + 1,
            x1: (outer.x1 - 1).max(outer.x0 + 1),
            y1: (outer.y1 - 1).max(outer.y0 + 1),
        };
        let shown_px = match self.anim.as_deref_mut() {
            Some(a) => {
                (a.step_length(key, 0, filled_px as f32, Motion::REVEAL, Some(inner)) + 0.5) as u32
            }
            None => filled_px,
        };
        self.canvas
            .draw_bar(inner, shown_px, self.theme.bar_fg, self.theme.bar_bg);
        Response {
            rect: inner,
            ..Response::default()
        }
    }

    /// Percentage progress component (`0..=100`, smoothly eases when [`crate::Animator`] is attached).
    pub fn progress(&mut self, width: i32, height: i32, percent: u8) -> Response {
        let pct = percent.min(100) as i32;
        let inner_w = (width - 2).max(0);
        let filled = ((inner_w * pct) / 100).max(0) as u32;
        self.bar_framed(width, height, filled, self.theme.border)
    }

    fn next_focus_hit(&mut self, rect: IRect) -> (bool, bool, bool) {
        let my_idx = self.focus_cursor;
        self.focus_cursor += 1;
        let hovered = self
            .input
            .pointer
            .is_some_and(|(px, py)| rect.contains(px, py));
        let focused = if let (Some(k), Some(fk)) = (self.explicit_key, self.focus_key) {
            k == fk
        } else {
            my_idx == self.focus_index
        };
        let clicked = (hovered && self.input.pointer_clicked) || (focused && self.input.confirm);
        (focused, hovered, clicked)
    }

    /// Interactive button returning inline [`Response`] (`clicked()`, `focused()`).
    pub fn button(&mut self, text: &str, style: Style) -> Response {
        self.button_variant(text, ButtonVariant::Secondary, style)
    }

    /// Interactive button with semantic [`ButtonVariant`] (`Primary`, `Secondary`, `Outline`, `Ghost`, `Danger`).
    pub fn button_variant(
        &mut self,
        text: &str,
        variant: ButtonVariant,
        style: Style,
    ) -> Response {
        let key = self.next_widget_key(b"btn");
        let (tw, th) = self.font.measure_line(text);
        let pad_x = if style.pad_x == 0 { 4 } else { style.pad_x };
        let pad_y = if style.pad_y == 0 { 2 } else { style.pad_y };
        let w = style.width.unwrap_or(tw + pad_x * 2);
        let h = style.height.unwrap_or(th + pad_y * 2);
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let hot = focused || hovered;
        let hot_t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if hot { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if hot {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (base_bg, base_fg, base_bd) = match variant {
            ButtonVariant::Primary => (
                Some(self.theme.accent),
                self.theme.accent_text,
                Some(self.theme.accent),
            ),
            ButtonVariant::Secondary => (
                Some(style.bg.unwrap_or(self.theme.surface)),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Outline => (
                Some(self.theme.bg),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Ghost => (None, style.fg.unwrap_or(self.theme.text), None),
            ButtonVariant::Danger => (
                Some(self.theme.danger),
                Color::WHITE,
                Some(self.theme.danger),
            ),
        };

        let (bg, fg, border) = if self.theme.is_mono() {
            if hot {
                (
                    Some(self.theme.accent),
                    self.theme.accent_text,
                    Some(self.theme.border),
                )
            } else {
                (base_bg, base_fg, base_bd)
            }
        } else if hot_t > 0.01 {
            let from_bg = base_bg.unwrap_or(self.theme.bg);
            (
                Some(from_bg.lerp(self.theme.accent, hot_t)),
                base_fg.lerp(self.theme.accent_text, hot_t),
                Some(
                    base_bd
                        .unwrap_or(self.theme.border)
                        .lerp(self.theme.border, hot_t),
                ),
            )
        } else {
            (base_bg, base_fg, base_bd)
        };

        self.paint_box(rect, bg, border, style.rounded);

        let text_x = rect.x0 + (rect.width() - tw) / 2;
        let text_y = rect.y0 + (rect.height() - th) / 2;
        draw_text_line(self.font, self.canvas, text_x, text_y, text, fg, None);

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Button with leading [`IconName`] vector icon and optional text label (matches `cpui::Button::icon`).
    #[inline]
    pub fn icon_button(
        &mut self,
        icon: IconName,
        text: &str,
        variant: ButtonVariant,
        style: Style,
    ) -> Response {
        self.icon_shapes_button(&icon.shapes(), text, variant, style)
    }

    fn icon_shapes_button(
        &mut self,
        icon_shapes: &[Shape],
        text: &str,
        variant: ButtonVariant,
        style: Style,
    ) -> Response {
        let key = self.next_widget_key(b"ibtn");
        let (tw, th) = self.font.measure_line(text);
        let icon_sz = if style.height.unwrap_or(13) >= 18 {
            12
        } else {
            9
        };
        let inner_gap = if text.is_empty() { 0 } else { 3 };
        let pad_x = if style.pad_x == 0 { 3 } else { style.pad_x };
        let pad_y = if style.pad_y == 0 { 2 } else { style.pad_y };
        let content_w = icon_sz + inner_gap + tw;
        let w = style.width.unwrap_or(content_w + pad_x * 2);
        let h = style.height.unwrap_or(icon_sz.max(th) + pad_y * 2);
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let hot = focused || hovered;
        let hot_t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if hot { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if hot {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (base_bg, base_fg, base_bd) = match variant {
            ButtonVariant::Primary => (
                Some(self.theme.accent),
                self.theme.accent_text,
                Some(self.theme.accent),
            ),
            ButtonVariant::Secondary => (
                Some(style.bg.unwrap_or(self.theme.surface)),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Outline => (
                Some(self.theme.bg),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Ghost => (None, style.fg.unwrap_or(self.theme.text), None),
            ButtonVariant::Danger => (
                Some(self.theme.danger),
                Color::WHITE,
                Some(self.theme.danger),
            ),
        };

        let (bg, fg, border) = if self.theme.is_mono() {
            if hot {
                (
                    Some(self.theme.accent),
                    self.theme.accent_text,
                    Some(self.theme.border),
                )
            } else {
                (base_bg, base_fg, base_bd)
            }
        } else if hot_t > 0.01 {
            (
                Some(base_bg.unwrap_or(self.theme.bg).lerp(self.theme.accent, hot_t)),
                base_fg.lerp(self.theme.accent_text, hot_t),
                Some(
                    base_bd
                        .unwrap_or(self.theme.border)
                        .lerp(self.theme.border, hot_t),
                ),
            )
        } else {
            (base_bg, base_fg, base_bd)
        };

        self.paint_box(rect, bg, border, style.rounded);
        let start_x = rect.x0 + (rect.width() - content_w).max(0) / 2;
        let icon_y = rect.y0 + (rect.height() - icon_sz) / 2;
        draw_shapes_rotated(self.canvas, icon_shapes, start_x, icon_y, icon_sz, 0.0, fg);
        if !text.is_empty() {
            let text_y = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                start_x + icon_sz + inner_gap,
                text_y,
                text,
                fg,
                None,
            );
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Stateful press-toggle button (matches `cpui::Toggle`).
    pub fn toggle(&mut self, text: &str, active: &mut bool, style: Style) -> Response {
        let variant = if *active {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Outline
        };
        let mut resp = self.button_variant(text, variant, style);
        if resp.clicked {
            *active = !*active;
            resp.changed = true;
        } else {
            resp.changed = false;
        }
        resp
    }

    /// Pill toggle switch (`[  |##]` -> `[##|  ]`) with smooth sliding knob & color transition (matches `cpui::Switch`).
    pub fn switch(&mut self, label: &str, on: &mut bool) -> Response {
        let key = self.next_widget_key(b"switch");
        let (tw, th) = self.font.measure_line(label);
        let sw_w = 18;
        let sw_h = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let rect = self.alloc_rect(sw_w + gap + tw + 4, sw_h.max(th) + 2);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked {
            *on = !*on;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *on { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *on {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (row_bg, row_fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, row_bg);

        let track_y = rect.y0 + (rect.height() - sw_h) / 2;
        let track = IRect::new(rect.x0 + 2, track_y, sw_w, sw_h);
        let track_fill = if focused || hovered || self.theme.is_mono() {
            self.theme.surface
        } else {
            self.theme.surface.lerp(self.theme.bar_fg, t)
        };
        self.canvas.fill_rect(track, track_fill);
        self.canvas.stroke_rect(track, 1, row_fg);

        let travel = (sw_w - 9) as f32; // track.x0 + 2 .. track.x1 - 7
        let knob_x = track.x0 + 2 + (travel * t + 0.5) as i32;
        let knob_color = if !self.theme.is_mono() && t > 0.5 && !(focused || hovered) {
            Color::WHITE
        } else {
            row_fg
        };
        self.canvas
            .fill_rect(IRect::new(knob_x, track.y0 + 2, 5, sw_h - 4), knob_color);

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(self.font, self.canvas, track.x1 + gap, ty, label, row_fg, None);
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Interactive boolean checkbox (`[x] Label` / `[ ] Label`) with animated center check growth (matches `cpui::Checkbox`).
    pub fn checkbox(&mut self, label: &str, checked: &mut bool) -> Response {
        let key = self.next_widget_key(b"chk");
        let (tw, th) = self.font.measure_line(label);
        let box_size = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let w = box_size + gap + tw + 4;
        let h = box_size.max(th) + 2;
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked {
            *checked = !*checked;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *checked { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *checked {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let box_y = rect.y0 + (rect.height() - box_size) / 2;
        let box_rect = IRect::new(rect.x0 + 2, box_y, box_size, box_size);
        self.canvas.stroke_rect(box_rect, 1, fg);
        let fill_sz = (((box_size - 4) as f32) * t + 0.5) as i32;
        if fill_sz > 0 {
            let offset = (box_size - fill_sz) / 2;
            self.canvas.fill_rect(
                IRect::new(box_rect.x0 + offset, box_rect.y0 + offset, fill_sz, fill_sz),
                fg,
            );
        }

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(self.font, self.canvas, box_rect.x1 + gap, ty, label, fg, None);
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Interactive tri-state checkbox (`[x]` / `[-]` / `[ ]`).
    ///
    /// Renders distinct monochrome graphics for each semantic state:
    /// - `CheckState::Unchecked`: hollow box outline
    /// - `CheckState::Mixed`: hollow box outline with a centered horizontal bar
    /// - `CheckState::Checked`: hollow box outline with a filled inner square
    ///
    /// Confirming once emits at most one bulk intent (`Option<bool>`):
    /// `Unchecked` and `Mixed` promote to `Some(true)`; `Checked` clears to `Some(false)`.
    pub fn checkbox_tristate(
        &mut self,
        label: &str,
        state: &mut CheckState,
    ) -> (Response, Option<bool>) {
        let (tw, th) = self.font.measure_line(label);
        let box_size = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let w = box_size + gap + tw + 4;
        let h = box_size.max(th) + 2;
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let intent = if clicked {
            let target = state.next_on_confirm();
            *state = if target {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            };
            Some(target)
        } else {
            None
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let box_y = rect.y0 + (rect.height() - box_size) / 2;
        let box_rect = IRect::new(rect.x0 + 2, box_y, box_size, box_size);
        self.canvas.stroke_rect(box_rect, 1, fg);
        match *state {
            CheckState::Unchecked => {}
            CheckState::Mixed => {
                let bar_w = box_size - 4;
                let bar_h = 2;
                let bar_x = box_rect.x0 + (box_size - bar_w) / 2;
                let bar_y = box_rect.y0 + (box_size - bar_h) / 2;
                self.canvas
                    .fill_rect(IRect::new(bar_x, bar_y, bar_w, bar_h), fg);
            }
            CheckState::Checked => {
                let fill_sz = box_size - 4;
                let offset = (box_size - fill_sz) / 2;
                self.canvas.fill_rect(
                    IRect::new(box_rect.x0 + offset, box_rect.y0 + offset, fill_sz, fill_sz),
                    fg,
                );
            }
        }

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(self.font, self.canvas, box_rect.x1 + gap, ty, label, fg, None);
        }

        (
            Response {
                rect,
                clicked,
                changed: clicked,
                focused,
                hovered,
            },
            intent,
        )
    }

    /// Exclusive radio option (`(*) Label` / `( ) Label`) with animated center dot (matches `cpui::Radio`).
    pub fn radio<T: Copy + PartialEq>(
        &mut self,
        label: &str,
        current: &mut T,
        value: T,
    ) -> Response {
        let key = self.next_widget_key(b"radio");
        let (tw, th) = self.font.measure_line(label);
        let d = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let rect = self.alloc_rect(d + gap + tw + 4, d.max(th) + 2);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let mut changed = false;
        if clicked && *current != value {
            *current = value;
            changed = true;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *current == value { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *current == value {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let cy = rect.y0 + (rect.height() - d) / 2;
        let circle = IRect::new(rect.x0 + 2, cy, d, d);
        self.paint_box(circle, None, Some(fg), 1);
        let dot_sz = (3.0 * t + 0.5) as i32;
        if dot_sz > 0 {
            let off = (d - dot_sz) / 2;
            self.canvas
                .fill_rect(IRect::new(circle.x0 + off, circle.y0 + off, dot_sz, dot_sz), fg);
        }

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(self.font, self.canvas, circle.x1 + gap, ty, label, fg, None);
        }

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Segmented control (`[ A | B | C ]`) with smooth gliding selection pill and per-glyph dynamic contrast (matches `cpui::Segmented`).
    pub fn segmented(
        &mut self,
        options: &[&str],
        selected: &mut usize,
        width: i32,
        height: i32,
    ) -> Response {
        let key = self.next_widget_key(b"seg");
        let count = options.len().max(1) as i32;
        let outer = self.alloc_rect(width, height);
        self.canvas.fill_rect(outer, self.theme.surface);
        self.canvas.stroke_rect(outer, 1, self.theme.border);

        let seg_w = (width - 2) / count;
        let mut any_clicked = false;
        let mut changed = false;
        let mut any_focused = false;
        let mut any_hovered = false;
        let mut focused_idx = None;
        let mut hovered_idx = None;

        for idx in 0..options.len() {
            let x0 = outer.x0 + 1 + (idx as i32) * seg_w;
            let x1 = if idx + 1 == options.len() {
                outer.x1 - 1
            } else {
                x0 + seg_w
            };
            let cell = IRect {
                x0,
                y0: outer.y0 + 1,
                x1,
                y1: outer.y1 - 1,
            };
            let (focused, hovered, clicked) = self.next_focus_hit(cell);
            any_focused |= focused;
            any_hovered |= hovered;
            if focused {
                focused_idx = Some(idx);
            }
            if hovered {
                hovered_idx = Some(idx);
            }
            if clicked {
                any_clicked = true;
                if *selected != idx {
                    *selected = idx;
                    changed = true;
                }
            }
        }

        let sel = (*selected).min(options.len().saturating_sub(1));
        let sel_x0 = outer.x0 + 1 + (sel as i32) * seg_w;
        let sel_x1 = if sel + 1 == options.len() {
            outer.x1 - 1
        } else {
            sel_x0 + seg_w
        };
        let target_x = sel_x0 as f32;
        let target_w = (sel_x1 - sel_x0) as f32;

        let (pill_x, pill_w) = match self.anim.as_deref_mut() {
            Some(a) => {
                let px = a.step_length(key, 0, target_x, Motion::REVEAL, Some(outer));
                let pw = a.step_length(key, 1, target_w, Motion::REVEAL, Some(outer));
                ((px + 0.5) as i32, (pw + 0.5) as i32)
            }
            None => (sel_x0, sel_x1 - sel_x0),
        };

        let pill = IRect::new(pill_x, outer.y0 + 1, pill_w, outer.height() - 2);
        if !outer.intersect(self.canvas.clip_rect()).is_empty() {
            self.canvas.fill_rect(pill, self.theme.accent);

            for (idx, &label) in options.iter().enumerate() {
                let x0 = outer.x0 + 1 + (idx as i32) * seg_w;
                let x1 = if idx + 1 == options.len() {
                    outer.x1 - 1
                } else {
                    x0 + seg_w
                };
                let cell = IRect {
                    x0,
                    y0: outer.y0 + 1,
                    x1,
                    y1: outer.y1 - 1,
                };
                let is_focus_or_hover = focused_idx == Some(idx) || hovered_idx == Some(idx);
                if is_focus_or_hover && sel != idx {
                    self.canvas.stroke_rect(cell, 1, self.theme.accent);
                }
                let (tw, th) = self.font.measure_line(label);
                let mut cx = cell.x0 + (cell.width() - tw) / 2;
                let ty = cell.y0 + (cell.height() - th) / 2;
                for ch in label.chars() {
                    let adv = self.font.char_advance(ch);
                    let mid_x = cx + adv / 2;
                    let over_pill = mid_x >= pill.x0 && mid_x < pill.x1;
                    let fg = if over_pill {
                        self.theme.accent_text
                    } else if is_focus_or_hover {
                        self.theme.text
                    } else {
                        self.theme.muted_text
                    };
                    let mut buf = [0u8; 4];
                    draw_text_line(
                        self.font,
                        self.canvas,
                        cx,
                        ty,
                        ch.encode_utf8(&mut buf),
                        fg,
                        None,
                    );
                    cx += adv;
                }
            }
        }

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: any_hovered,
        }
    }

    /// Top navigation tab bar with smoothly gliding active bottom indicator (matches `cpui::Tabs`).
    pub fn tabs(
        &mut self,
        titles: &[&str],
        selected: &mut usize,
        width: i32,
        height: i32,
    ) -> Response {
        self.tabs_inner(titles, selected, None, width, height)
    }

    /// Top navigation tab bar with an optional horizontal viewport and minimum tab width.
    ///
    /// When all tabs fit within `width` at least `min_tab_width` pixels wide, the layout is
    /// identical to [`Ui::tabs`] and `*scroll_x` is reset to `0`. When tabs overflow, each tab
    /// keeps at least `min_tab_width` pixels, `*scroll_x` is clamped to keep the active tab
    /// visible, and scrolling alone never switches the active tab.
    pub fn tabs_scrollable(
        &mut self,
        titles: &[&str],
        selected: &mut usize,
        scroll_x: &mut i32,
        min_tab_width: i32,
        width: i32,
        height: i32,
    ) -> Response {
        self.tabs_inner(titles, selected, Some((scroll_x, min_tab_width)), width, height)
    }

    fn tabs_inner(
        &mut self,
        titles: &[&str],
        selected: &mut usize,
        scroll: Option<(&mut i32, i32)>,
        width: i32,
        height: i32,
    ) -> Response {
        let key = self.next_widget_key(b"tabs");
        let outer = self.alloc_rect(width, height);
        self.canvas
            .draw_hline(outer.x0, outer.y1 - 1, outer.width(), self.theme.border);

        if titles.is_empty() {
            if let Some((scroll_x, _)) = scroll {
                *scroll_x = 0;
            }
            return Response {
                rect: outer,
                clicked: false,
                changed: false,
                focused: false,
                hovered: false,
            };
        }

        let sel_in = (*selected).min(titles.len() - 1);
        let (tab_w, scroll_offset, overflowing) = match scroll {
            Some((scroll_x, min_tab_width)) => {
                let (tw, sx, ov) =
                    compute_tab_layout(titles.len(), sel_in, *scroll_x, min_tab_width, width);
                *scroll_x = sx;
                (tw, sx, ov)
            }
            None => (width / (titles.len() as i32), 0, false),
        };

        let mut any_clicked = false;
        let mut changed = false;
        let mut any_focused = false;
        let mut any_hovered = false;

        let vis_tabs = !outer.intersect(self.canvas.clip_rect()).is_empty();
        for (idx, &title) in titles.iter().enumerate() {
            let x0 = outer.x0 + (idx as i32) * tab_w - scroll_offset;
            let x1 = if !overflowing && idx + 1 == titles.len() {
                outer.x1
            } else {
                x0 + tab_w
            };
            let cell = IRect {
                x0,
                y0: outer.y0,
                x1,
                y1: outer.y1 - 1,
            };
            let vis_cell = cell.intersect(outer);
            if vis_cell.is_empty() {
                continue;
            }
            let (focused, hovered, clicked) = self.next_focus_hit(vis_cell);
            any_focused |= focused;
            any_hovered |= hovered;
            if clicked {
                any_clicked = true;
                if *selected != idx {
                    *selected = idx;
                    changed = true;
                }
            }

            if vis_tabs {
                let is_sel = *selected == idx;
                let (bg, fg) = if focused || hovered {
                    (self.theme.accent, self.theme.accent_text)
                } else if is_sel {
                    (self.theme.surface, self.theme.text)
                } else {
                    (self.theme.bg, self.theme.muted_text)
                };
                self.canvas.fill_rect(vis_cell, bg);
                let (tw, th) = self.font.measure_line(title);
                let tx = vis_cell.x0 + (vis_cell.width() - tw) / 2;
                let ty = vis_cell.y0 + (vis_cell.height() - th) / 2;
                draw_text_line(self.font, self.canvas, tx, ty, title, fg, None);
            }
        }

        // Gliding 2px bottom indicator bar (matches upstream `tabs::slide`!)
        let sel = (*selected).min(titles.len() - 1);
        let sel_x0 = outer.x0 + (sel as i32) * tab_w - scroll_offset;
        let sel_x1 = if !overflowing && sel + 1 == titles.len() {
            outer.x1
        } else {
            sel_x0 + tab_w
        };
        let (ind_x, ind_w) = match self.anim.as_deref_mut() {
            Some(a) => {
                let ix = a.step_length(key, 0, sel_x0 as f32, Motion::REVEAL, Some(outer));
                let iw = a.step_length(
                    key,
                    1,
                    (sel_x1 - sel_x0) as f32,
                    Motion::REVEAL,
                    Some(outer),
                );
                ((ix + 0.5) as i32, (iw + 0.5) as i32)
            }
            None => (sel_x0, sel_x1 - sel_x0),
        };
        let ind_rect = IRect::new(ind_x, outer.y1 - 2, ind_w, 2).intersect(outer);
        if !ind_rect.is_empty() {
            self.canvas.fill_rect(ind_rect, self.theme.accent);
        }

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: any_hovered,
        }
    }

    /// Top navigation tab bar with separate `focused` and `active` state and configurable
    /// [`TabActivation`] policy (APG automatic vs manual activation).
    pub fn tabs_with_state(
        &mut self,
        titles: &[&str],
        state: &mut TabsState,
        width: i32,
        height: i32,
    ) -> Response {
        let key = self.next_widget_key(b"tabs");
        let len = titles.len();
        let count = len.max(1) as i32;
        let outer = self.alloc_rect(width, height);
        self.canvas
            .draw_hline(outer.x0, outer.y1 - 1, outer.width(), self.theme.border);

        let mut changed = state.reconcile(len);
        let tab_w = width / count;
        let mut any_clicked = false;
        let mut any_focused = false;
        let mut any_hovered = false;

        let vis_tabs = !outer.intersect(self.canvas.clip_rect()).is_empty();
        for (idx, &title) in titles.iter().enumerate() {
            let x0 = outer.x0 + (idx as i32) * tab_w;
            let x1 = if idx + 1 == len {
                outer.x1
            } else {
                x0 + tab_w
            };
            let cell = IRect {
                x0,
                y0: outer.y0,
                x1,
                y1: outer.y1 - 1,
            };
            let (focused, hovered, clicked) = self.next_focus_hit(cell);
            any_focused |= focused;
            any_hovered |= hovered;
            if focused {
                changed |= state.focus(idx, len);
            }
            if clicked {
                any_clicked = true;
                state.focused = idx;
                changed |= state.confirm(len);
            }

            if vis_tabs {
                let is_sel = state.active == idx;
                let (bg, fg) = if focused || hovered {
                    (self.theme.accent, self.theme.accent_text)
                } else if is_sel {
                    (self.theme.surface, self.theme.text)
                } else {
                    (self.theme.bg, self.theme.muted_text)
                };
                self.canvas.fill_rect(cell, bg);
                let (tw, th) = self.font.measure_line(title);
                let tx = cell.x0 + (cell.width() - tw) / 2;
                let ty = cell.y0 + (cell.height() - th) / 2;
                draw_text_line(self.font, self.canvas, tx, ty, title, fg, None);
            }
        }

        // Gliding 2px bottom indicator bar tracks `state.active` (not `state.focused`).
        let sel = state.active.min(len.saturating_sub(1));
        let sel_x0 = outer.x0 + (sel as i32) * tab_w;
        let sel_x1 = if sel + 1 == len {
            outer.x1
        } else {
            sel_x0 + tab_w
        };
        let (ind_x, ind_w) = match self.anim.as_deref_mut() {
            Some(a) => {
                let ix = a.step_length(key, 0, sel_x0 as f32, Motion::REVEAL, Some(outer));
                let iw = a.step_length(
                    key,
                    1,
                    (sel_x1 - sel_x0) as f32,
                    Motion::REVEAL,
                    Some(outer),
                );
                ((ix + 0.5) as i32, (iw + 0.5) as i32)
            }
            None => (sel_x0, sel_x1 - sel_x0),
        };
        self.canvas
            .fill_rect(IRect::new(ind_x, outer.y1 - 2, ind_w, 2), self.theme.accent);

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: any_hovered,
        }
    }

    /// Interactive horizontal slider with smooth thumb glide, supporting pointer drag/click,
    /// `Adjust` delta, and `Confirm` +10% cycling (matches `cpui::Slider`).
    pub fn slider(
        &mut self,
        width: i32,
        value: &mut i32,
        range: RangeInclusive<i32>,
    ) -> Response {
        let key = self.next_widget_key(b"slider");
        let min = *range.start();
        let max = (*range.end()).max(min + 1);
        let span = (max - min) as i64;
        *value = (*value).clamp(min, max);

        let h = 11;
        let rect = self.alloc_rect(width, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);

        let mut changed = false;
        let mut dragging = false;
        let track_x0 = rect.x0 + 3;
        let track_w = (rect.width() - 6).max(1);

        if (self.input.pointer_down || self.input.pointer_clicked)
            && let Some((px, py)) = self.input.pointer
            && rect.contains(px, py)
        {
            dragging = true;
            let rel = (px - track_x0).clamp(0, track_w) as i64;
            let new_val = min + ((rel * span + (track_w as i64 / 2)) / (track_w as i64)) as i32;
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if focused && self.adjust_delta != 0 {
            let new_val = (*value + self.adjust_delta).clamp(min, max);
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if clicked {
            let step = ((max - min) / 10).max(1);
            let next = if *value >= max {
                min
            } else {
                (*value + step).min(max)
            };
            *value = next;
            changed = true;
        }

        if focused || hovered {
            self.canvas.stroke_rect(rect, 1, self.theme.accent);
        }

        let track_y = rect.y0 + h / 2 - 1;
        let target_w = ((((*value - min) as i64) * (track_w as i64)) / span) as i32;
        let filled_w = match self.anim.as_deref_mut() {
            Some(a) if !dragging => {
                (a.step_length(key, 0, target_w as f32, Motion::DEFAULT, Some(rect)) + 0.5) as i32
            }
            Some(a) => {
                let _ = a.step_length(key, 0, target_w as f32, Motion::new(0.01), Some(rect));
                target_w
            }
            None => target_w,
        };

        self.canvas
            .fill_rect(IRect::new(track_x0, track_y, track_w, 3), self.theme.bar_bg);
        self.canvas
            .stroke_rect(IRect::new(track_x0, track_y, track_w, 3), 1, self.theme.border);
        if filled_w > 0 {
            self.canvas.fill_rect(
                IRect::new(track_x0, track_y, filled_w, 3),
                self.theme.bar_fg,
            );
        }

        let knob_x = (track_x0 + filled_w - 2).clamp(rect.x0 + 1, rect.x1 - 6);
        let knob_color = if focused || hovered {
            self.theme.accent
        } else {
            self.theme.text
        };
        self.canvas
            .fill_rect(IRect::new(knob_x, rect.y0 + 1, 5, h - 2), knob_color);

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Interactive horizontal slider with shared tick projection and an active-thumb value tip.
    ///
    /// Reference ticks are drawn directly on the canvas (no per-tick widget nodes) and
    /// merged when multiple values project to the same pixel column. The endpoint value
    /// `max` is always included even when `(max - min) % tick_step != 0`.
    pub fn slider_with_ticks(
        &mut self,
        width: i32,
        value: &mut i32,
        range: RangeInclusive<i32>,
        tick_step: i32,
    ) -> Response {
        let key = self.next_widget_key(b"slider_ticks");
        let min = *range.start();
        let max = (*range.end()).max(min + 1);
        let span = (max - min) as i64;
        *value = (*value).clamp(min, max);

        let h = 15;
        let rect = self.alloc_rect(width, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);

        let mut changed = false;
        let mut dragging = false;
        let track_x0 = rect.x0 + 3;
        let track_w = (rect.width() - 6).max(1);

        if (self.input.pointer_down || self.input.pointer_clicked)
            && let Some((px, py)) = self.input.pointer
            && rect.contains(px, py)
        {
            dragging = true;
            let rel = (px - track_x0).clamp(0, track_w) as i64;
            let new_val = min + ((rel * span + (track_w as i64 / 2)) / (track_w as i64)) as i32;
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if focused && self.adjust_delta != 0 {
            let new_val = (*value + self.adjust_delta).clamp(min, max);
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if clicked {
            let step = ((max - min) / 10).max(1);
            let next = if *value >= max {
                min
            } else {
                (*value + step).min(max)
            };
            *value = next;
            changed = true;
        }

        if focused || hovered {
            self.canvas.stroke_rect(rect, 1, self.theme.accent);
        }

        let track_y = rect.y0 + 4;
        let target_w = ((((*value - min) as i64) * (track_w as i64)) / span) as i32;
        let filled_w = match self.anim.as_deref_mut() {
            Some(a) if !dragging => {
                (a.step_length(key, 0, target_w as f32, Motion::DEFAULT, Some(rect)) + 0.5) as i32
            }
            Some(a) => {
                let _ = a.step_length(key, 0, target_w as f32, Motion::new(0.01), Some(rect));
                target_w
            }
            None => target_w,
        };

        // Shared tick projection: merged by column, always includes `max`.
        if tick_step > 0 {
            let mut ticks = [SliderTickMark { value: 0, x: 0 }; 64];
            let count = project_slider_ticks(min..=max, tick_step, track_x0, track_w, &mut ticks);
            let tick_y = track_y + 4;
            for tick in &ticks[..count] {
                self.canvas
                    .fill_rect(IRect::new(tick.x, tick_y, 1, 2), self.theme.muted_text);
            }
        }

        self.canvas
            .fill_rect(IRect::new(track_x0, track_y, track_w, 3), self.theme.bar_bg);
        self.canvas
            .stroke_rect(IRect::new(track_x0, track_y, track_w, 3), 1, self.theme.border);
        if filled_w > 0 {
            self.canvas.fill_rect(
                IRect::new(track_x0, track_y, filled_w, 3),
                self.theme.bar_fg,
            );
        }

        let knob_x = (track_x0 + filled_w - 2).clamp(rect.x0 + 1, rect.x1 - 6);
        let knob_color = if focused || hovered {
            self.theme.accent
        } else {
            self.theme.text
        };
        self.canvas
            .fill_rect(IRect::new(knob_x, rect.y0 + 1, 5, 9), knob_color);

        // Single value tip for the active endpoint, clamped inside widget bounds.
        if focused || hovered || dragging {
            let mut buf = [0u8; 12];
            let text = format_slider_value(*value, &mut buf);
            let tip_w = self.font.measure_line(text).0.max(8) + 4;
            let tip_h = self.font.line_height().max(8);
            let tip_rect = place_slider_tip(knob_x + 2, rect, tip_w, tip_h, rect.y0);
            self.canvas.fill_rect(tip_rect, self.theme.bg);
            self.canvas
                .stroke_rect(tip_rect, 1, self.theme.accent);
            draw_text_line(
                self.font,
                self.canvas,
                tip_rect.x0 + 2,
                tip_rect.y0,
                text,
                self.theme.text,
                None,
            );
        }

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Compact embedded selector (`Label [< Value >]`) supporting click, `Confirm` cycle, and `Adjust` arrows (matches `cpui::Select`).
    pub fn select(
        &mut self,
        label: &str,
        options: &[&str],
        selected: &mut usize,
        width: i32,
    ) -> Response {
        let key = self.next_widget_key(b"sel");
        let h = (self.font.line_height() + 4).max(13);
        let rect = self.alloc_rect(width, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);

        let n = options.len().max(1);
        *selected = (*selected).min(n - 1);
        let mut changed = false;

        if focused && self.adjust_delta != 0 {
            let next = ((*selected as i32 + self.adjust_delta).rem_euclid(n as i32)) as usize;
            if next != *selected {
                *selected = next;
                changed = true;
            }
        } else if clicked {
            // Left half of box steps backward on pointer click; right half / Confirm key steps forward.
            let step_back = self
                .input
                .pointer
                .is_some_and(|(px, _)| self.input.pointer_clicked && px < rect.x0 + rect.width() / 2);
            let next = if step_back {
                (*selected + n - 1) % n
            } else {
                (*selected + 1) % n
            };
            if next != *selected {
                *selected = next;
                changed = true;
            }
        }

        let hot = focused || hovered;
        let (lbl_w, th) = if label.is_empty() {
            (0, self.font.line_height())
        } else {
            let (w0, h0) = self.font.measure_line(label);
            (w0 + 4, h0)
        };
        if !label.is_empty() {
            let ty = rect.y0 + (h - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                rect.x0,
                ty,
                label,
                self.theme.muted_text,
                None,
            );
        }

        let box_rect = IRect::new(rect.x0 + lbl_w, rect.y0, (width - lbl_w).max(24), h);
        let (bg, fg, bd) = if hot {
            (self.theme.accent, self.theme.accent_text, self.theme.border)
        } else {
            (self.theme.surface, self.theme.text, self.theme.border)
        };
        self.paint_box(box_rect, Some(bg), Some(bd), 1);

        // Animated slide-in micro-offset whenever selected index changes
        let anim_idx = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key, 0, *selected as f32, Motion::DEFAULT, Some(box_rect)),
            None => *selected as f32,
        };
        let slide_dx = (((*selected as f32) - anim_idx) * 6.0) as i32;

        let ty = box_rect.y0 + (h - th) / 2;
        draw_text_line(self.font, self.canvas, box_rect.x0 + 3, ty, "<", fg, None);
        draw_text_line(self.font, self.canvas, box_rect.x1 - 9, ty, ">", fg, None);

        if let Some(&opt) = options.get(*selected) {
            let (ow, _) = self.font.measure_line(opt);
            let ox = (box_rect.x0 + (box_rect.width() - ow) / 2 + slide_dx)
                .clamp(box_rect.x0 + 10, (box_rect.x1 - 10 - ow).max(box_rect.x0 + 10));
            draw_text_line(self.font, self.canvas, ox, ty, opt, fg, None);
        }

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Compact page switcher (`[<] 1 [2] 3 [>]`) with animated active page pill (matches `cpui::Pagination`).
    pub fn pagination(
        &mut self,
        current_page: &mut usize,
        total_pages: usize,
        width: i32,
    ) -> Response {
        let key = self.next_widget_key(b"page");
        let total = total_pages.max(1);
        *current_page = (*current_page).min(total - 1);
        let h = 12;
        let outer = self.alloc_rect(width, h);

        let btn_w = 13;
        let prev_rect = IRect::new(outer.x0, outer.y0, btn_w, h);
        let next_rect = IRect::new(outer.x1 - btn_w, outer.y0, btn_w, h);
        let (p_foc, p_hov, p_clk) = self.next_focus_hit(prev_rect);
        let (n_foc, n_hov, n_clk) = self.next_focus_hit(next_rect);

        let mut changed = false;
        if p_clk && *current_page > 0 {
            *current_page -= 1;
            changed = true;
        }
        if n_clk && *current_page + 1 < total {
            *current_page += 1;
            changed = true;
        }

        for (r, hot, sym) in [
            (prev_rect, p_foc || p_hov, "<"),
            (next_rect, n_foc || n_hov, ">"),
        ] {
            let (bg, fg) = if hot {
                (self.theme.accent, self.theme.accent_text)
            } else {
                (self.theme.surface, self.theme.text)
            };
            self.paint_box(r, Some(bg), Some(self.theme.border), 1);
            let (sw, sh) = self.font.measure_line(sym);
            draw_text_line(
                self.font,
                self.canvas,
                r.x0 + (r.width() - sw) / 2,
                r.y0 + (r.height() - sh) / 2,
                sym,
                fg,
                None,
            );
        }

        let mid_x0 = prev_rect.x1 + 2;
        let mid_w = (next_rect.x0 - 2 - mid_x0).max(12);
        let shown_pages = total.min(4);
        let start_page = (*current_page)
            .saturating_sub(shown_pages / 2)
            .min(total - shown_pages);
        let cell_w = mid_w / (shown_pages as i32);

        let rel_sel = (*current_page - start_page) as i32;
        let target_px = (mid_x0 + rel_sel * cell_w) as f32;
        let pill_x = match self.anim.as_deref_mut() {
            Some(a) => (a.step_length(key, 0, target_px, Motion::REVEAL, Some(outer)) + 0.5) as i32,
            None => mid_x0 + rel_sel * cell_w,
        };
        let pill = IRect::new(pill_x, outer.y0, cell_w, h);
        self.paint_box(pill, Some(self.theme.accent), Some(self.theme.border), 1);

        for i in 0..shown_pages {
            let p_idx = start_page + i;
            let cx0 = mid_x0 + (i as i32) * cell_w;
            let cell = IRect::new(cx0, outer.y0, cell_w, h);
            if self.input.pointer_clicked
                && self
                    .input
                    .pointer
                    .is_some_and(|(px, py)| cell.contains(px, py))
                && *current_page != p_idx
            {
                *current_page = p_idx;
                changed = true;
            }
            let mut num = FixedText::<6>::new();
            num.push_u32((p_idx + 1) as u32);
            let (tw, th) = self.font.measure_line(num.as_str());
            let tx = cx0 + (cell_w - tw) / 2;
            let ty = outer.y0 + (h - th) / 2;
            let mid = tx + tw / 2;
            let fg = if mid >= pill.x0 && mid < pill.x1 {
                self.theme.accent_text
            } else {
                self.theme.muted_text
            };
            draw_text_line(self.font, self.canvas, tx, ty, num.as_str(), fg, None);
        }

        Response {
            rect: outer,
            clicked: p_clk || n_clk || changed,
            changed,
            focused: p_foc || n_foc,
            hovered: p_hov || n_hov,
        }
    }

    /// Collapsible disclosure section with smoothly rotating chevron (`0° -> 90°`) and smoothly
    /// expanding/collapsing clipped body height (`0..=body_height`, matches `cpui::Collapsible`).
    pub fn collapsible(
        &mut self,
        title: &str,
        open: &mut bool,
        body_height: i32,
        f: impl FnOnce(&mut Ui<'_, ClippedCanvas<'_, C>>),
    ) -> Response {
        let key = self.next_widget_key(b"coll");
        let avail_w = self.available_rect().width();
        let hdr_h = (self.font.line_height() + 4).max(12);
        let hdr_rect = self.alloc_rect(avail_w, hdr_h);

        let (focused, hovered, clicked) = self.next_focus_hit(hdr_rect);
        if clicked {
            *open = !*open;
        }

        let dirty_est = IRect::new(hdr_rect.x0, hdr_rect.y0, avail_w, hdr_h + body_height + 2);
        let turn = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *open { 1.0 } else { 0.0 },
                Motion::REVEAL,
                Some(dirty_est),
            ),
            None => {
                if *open {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.surface, self.theme.text)
        };
        self.paint_box(hdr_rect, Some(bg), Some(self.theme.border), 1);

        draw_shapes_rotated(
            self.canvas,
            &IconName::ChevronRight.shapes(),
            hdr_rect.x0 + 2,
            hdr_rect.y0 + (hdr_h - 8) / 2,
            8,
            turn * 90.0,
            fg,
        );
        let (_, th) = self.font.measure_line(title);
        draw_text_line(
            self.font,
            self.canvas,
            hdr_rect.x0 + 13,
            hdr_rect.y0 + (hdr_h - th) / 2,
            title,
            fg,
            None,
        );

        let vis_h = ((body_height as f32) * turn + 0.5) as i32;
        if vis_h > 0 {
            // Allocate animated height without adding extra parent gap between header and body.
            let body_outer = IRect::new(hdr_rect.x0, self.cursor_y, avail_w, vis_h);
            self.cursor_y = body_outer.y1;
            self.canvas.fill_rect(body_outer, self.theme.bg);
            self.canvas.stroke_rect(body_outer, 1, self.theme.border);

            let inner_clip = IRect {
                x0: body_outer.x0 + 3,
                y0: body_outer.y0 + 2,
                x1: (body_outer.x1 - 3).max(body_outer.x0 + 3),
                y1: (body_outer.y1 - 1).max(body_outer.y0 + 2),
            };
            let full_virtual = IRect::new(
                inner_clip.x0,
                inner_clip.y0,
                inner_clip.width(),
                (body_height - 3).max(1),
            );
            let mut clipped = ClippedCanvas::new(self.canvas, inner_clip);
            let child_input = if *open { self.input } else { Input::default() };
            let mut child_ui = Ui {
                canvas: &mut clipped,
                anim: self.anim.as_deref_mut(),
                font: self.font,
                bounds: full_virtual,
                cursor_x: full_virtual.x0,
                cursor_y: full_virtual.y0,
                direction: Axis::Col,
                gap: 2,
                has_child: false,
                theme: self.theme,
                input: child_input,
                focus_index: if *open { self.focus_index } else { usize::MAX },
                focus_cursor: self.focus_cursor,
                adjust_delta: if *open { self.adjust_delta } else { 0 },
                anim_seq: self.anim_seq,
                anim_scope: self.anim_scope,
                explicit_key: self.explicit_key,
                focus_key: self.focus_key,
                pressed_key: self.pressed_key,
                duplicate_keys: self.duplicate_keys,
                seen_keys: self.seen_keys,
                seen_key_count: self.seen_key_count,
            };
            f(&mut child_ui);
            if *open {
                self.focus_cursor = child_ui.focus_cursor;
            }
            self.anim_seq = child_ui.anim_seq;
            self.duplicate_keys = child_ui.duplicate_keys;
            self.seen_keys = child_ui.seen_keys;
            self.seen_key_count = child_ui.seen_key_count;
        }

        Response {
            rect: hdr_rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Accordion section where opening `index` automatically closes any other open section in sync (matches `cpui::Accordion`).
    pub fn accordion_item(
        &mut self,
        index: usize,
        active: &mut Option<usize>,
        title: &str,
        body_height: i32,
        f: impl FnOnce(&mut Ui<'_, ClippedCanvas<'_, C>>),
    ) -> Response {
        let mut is_open = *active == Some(index);
        let resp = self.collapsible(title, &mut is_open, body_height, f);
        if resp.changed {
            *active = if is_open { Some(index) } else { None };
        }
        resp
    }

    /// Hierarchical tree node row with indentation, animated disclosure arrow, and folder/file icon (matches `cpui::Tree`).
    pub fn tree_item(
        &mut self,
        depth: usize,
        label: &str,
        has_children: bool,
        expanded: &mut bool,
        selected: bool,
    ) -> Response {
        let key = self.next_widget_key(b"tree");
        let avail_w = self.available_rect().width();
        let h = (self.font.line_height() + 3).max(11);
        let rect = self.alloc_rect(avail_w, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked && has_children {
            *expanded = !*expanded;
        }

        let turn = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *expanded { 1.0 } else { 0.0 },
                Motion::REVEAL,
                Some(rect),
            ),
            None => {
                if *expanded {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered || selected {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let indent = rect.x0 + 2 + (depth as i32) * 8;
        let iy = rect.y0 + (h - 9).max(0) / 2;
        if has_children {
            draw_shapes_rotated(
                self.canvas,
                &IconName::ChevronRight.shapes(),
                indent,
                iy,
                8,
                turn * 90.0,
                fg,
            );
            let folder_shapes = if *expanded {
                IconName::FolderOpen.shapes()
            } else {
                IconName::Folder.shapes()
            };
            draw_shapes_rotated(self.canvas, &folder_shapes, indent + 9, iy, 9, 0.0, fg);
        } else {
            draw_shapes_rotated(
                self.canvas,
                &IconName::FileCode.shapes(),
                indent + 6,
                iy,
                9,
                0.0,
                fg,
            );
        }

        let text_x = indent + if has_children { 20 } else { 17 };
        let (_, th) = self.font.measure_line(label);
        draw_text_line(
            self.font,
            self.canvas,
            text_x,
            rect.y0 + (h - th) / 2,
            label,
            fg,
            None,
        );

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Stepper number input (`[-] 42 [+]`, matches `cpui::NumberInput`).
    pub fn number_input(
        &mut self,
        value: &mut i32,
        range: RangeInclusive<i32>,
        step: i32,
    ) -> Response {
        let min = *range.start();
        let max = *range.end();
        let step = step.max(1);
        *value = (*value).clamp(min, max);

        let mut changed = false;
        let mut any_clicked = false;
        let mut any_focused = false;
        let outer = self.row(Style::row().gap(2).h(13).w(66), |ui| {
            let dec = ui.button("-", Style::new().w(15).h(13));
            let mut num = FixedText::<12>::new();
            num.push_i32(*value);
            ui.label_with(
                num.as_str(),
                Style::new()
                    .w(32)
                    .h(13)
                    .px(3)
                    .py(3)
                    .bg(ui.theme.surface)
                    .border(ui.theme.border),
            );
            let inc = ui.button("+", Style::new().w(15).h(13));
            if dec.clicked() && *value > min {
                *value = (*value - step).max(min);
                changed = true;
            }
            if inc.clicked() && *value < max {
                *value = (*value + step).min(max);
                changed = true;
            }
            any_clicked = dec.clicked() || inc.clicked();
            any_focused = dec.focused() || inc.focused();
        });

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: false,
        }
    }

    /// Stepper number input (`[-] 42 [+]`) backed by a staged [`NumberInputDraft`].
    ///
    /// While `draft.is_editing()` is true, the staged text (including temporary `"-"` or `"."`)
    /// is displayed without mutating `*value`. Stepper clicks cancel any active draft.
    pub fn number_input_staged<const N: usize>(
        &mut self,
        value: &mut i32,
        range: RangeInclusive<i32>,
        step: i32,
        draft: &mut NumberInputDraft<N>,
    ) -> Response {
        let min = *range.start();
        let max = *range.end();
        let step = step.max(1);
        *value = (*value).clamp(min, max);

        let mut changed = false;
        let mut any_clicked = false;
        let mut any_focused = false;
        let outer = self.row(Style::row().gap(2).h(13).w(66), |ui| {
            let dec = ui.button("-", Style::new().w(15).h(13));
            let mut num = FixedText::<16>::new();
            if draft.is_editing() {
                num.push_str(draft.as_str());
            } else {
                num.push_i32(*value);
            }
            let border = if draft.last_error().is_some() {
                ui.theme.danger
            } else if draft.is_editing() {
                ui.theme.accent
            } else {
                ui.theme.border
            };
            ui.label_with(
                num.as_str(),
                Style::new()
                    .w(32)
                    .h(13)
                    .px(3)
                    .py(3)
                    .bg(ui.theme.surface)
                    .border(border),
            );
            let inc = ui.button("+", Style::new().w(15).h(13));
            if dec.clicked() && *value > min {
                draft.cancel();
                *value = (*value - step).max(min);
                changed = true;
            }
            if inc.clicked() && *value < max {
                draft.cancel();
                *value = (*value + step).min(max);
                changed = true;
            }
            any_clicked = dec.clicked() || inc.clicked();
            any_focused = dec.focused() || inc.focused();
        });

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: false,
        }
    }

    /// Compact 8-phase animated activity indicator (matches `cpui::Spinner`).
    ///
    /// When the attached [`AnimContext`] reports `reduced_motion() == true`, renders a static
    /// phase-0 indicator so advancing `phase` does not cause continuous visual churn.
    pub fn spinner(&mut self, phase: u32) -> IRect {
        let rect = self.alloc_rect(11, 11);
        const DOTS: [(i32, i32); 8] = [
            (4, 1),
            (7, 2),
            (8, 5),
            (7, 8),
            (4, 9),
            (1, 8),
            (0, 5),
            (1, 2),
        ];
        let reduced = self.anim.as_deref().is_some_and(AnimContext::reduced_motion);
        let head = if reduced { 0 } else { (phase % 8) as usize };
        for (i, &(dx, dy)) in DOTS.iter().enumerate() {
            let active = i == head || (i + 1) % 8 == head || (i + 2) % 8 == head;
            let c = if active {
                self.theme.accent
            } else {
                self.theme.border
            };
            let sz = if i == head { 2 } else { 1 };
            self.canvas
                .fill_rect(IRect::new(rect.x0 + dx, rect.y0 + dy, sz, sz), c);
        }
        rect
    }

    /// Animated 240° circular arc dial gauge (`0..=100%`) with spring-eased needle and digital readout.
    pub fn gauge(&mut self, size: i32, percent: u8, label: &str) -> IRect {
        let key = self.next_widget_key(b"gauge");
        let sz = size.max(24);
        let rect = self.alloc_rect(sz, sz);
        if rect.intersect(self.canvas.clip_rect()).is_empty() {
            return rect;
        }

        let pct = percent.min(100) as f32;
        let shown_pct = match self.anim.as_deref_mut() {
            Some(a) => a
                .step_length(key, 0, pct, Motion::SPRING, Some(rect))
                .clamp(0.0, 105.0),
            None => pct,
        };

        let cx = rect.x0 as f32 + (sz as f32) * 0.5;
        let cy = rect.y0 as f32 + (sz as f32) * 0.52;
        let r = (sz as f32) * 0.42;

        // Track arc (150° .. 390° = 240° sweep)
        draw_gauge_arc(self.canvas, rect, (cx, cy), r, 150.0, 390.0, self.theme.border);
        let active_end = 150.0 + 240.0 * (shown_pct / 100.0).clamp(0.0, 1.0);
        if active_end > 151.0 {
            draw_gauge_arc(
                self.canvas,
                rect,
                (cx, cy),
                r - 1.0,
                150.0,
                active_end,
                self.theme.bar_fg,
            );
        }

        // Needle from center toward `active_end`
        let rad = active_end * (PI / 180.0);
        let nx = cx + (r - 3.0) * libm::cosf(rad);
        let ny = cy + (r - 3.0) * libm::sinf(rad);
        draw_gauge_line(self.canvas, rect, (cx, cy), (nx, ny), self.theme.accent);
        self.canvas
            .fill_rect(IRect::new(cx as i32 - 1, cy as i32 - 1, 3, 3), self.theme.text);

        if !label.is_empty() {
            let (tw, th) = self.font.measure_line(label);
            let tx = rect.x0 + (sz - tw) / 2;
            let ty = (rect.y1 - th - 1).max(rect.y0);
            draw_text_line(self.font, self.canvas, tx, ty, label, self.theme.text, None);
        }
        rect
    }

    /// Split static-scale / dynamic-needle gauge renderer with optional zero-heap scale cache.
    ///
    /// When `cache` is `Some` and large enough (`>= size * size` pixels), the static background
    /// track arc is rasterized once into the cache buffer. Subsequent frames only restore the
    /// previous dynamic region from the cache and redraw the dynamic active arc, needle, hub,
    /// and label, returning the tight invalidated bounding box in [`GaugeFrame::dirty`].
    /// When `cache` is `None` (or too small), it falls back transparently to a full redraw.
    pub fn gauge_cached(
        &mut self,
        size: i32,
        percent: u8,
        label: &str,
        cache: Option<&mut GaugeScaleCache<'_>>,
    ) -> GaugeFrame {
        let key = self.next_widget_key(b"gauge");
        let sz = size.max(24);
        let rect = self.alloc_rect(sz, sz);
        let clip = rect.intersect(self.canvas.clip_rect());
        if clip.is_empty() {
            return GaugeFrame {
                rect,
                dirty: IRect::EMPTY,
                scale_redrawn: false,
                prev_needle_bounds: None,
                needle_bounds: IRect::EMPTY,
            };
        }

        let pct = percent.min(100) as f32;
        let shown_pct = match self.anim.as_deref_mut() {
            Some(a) => a
                .step_length(key, 0, pct, Motion::SPRING, Some(rect))
                .clamp(0.0, 105.0),
            None => pct,
        };

        let cx = rect.x0 as f32 + (sz as f32) * 0.5;
        let cy = rect.y0 as f32 + (sz as f32) * 0.52;
        let r = (sz as f32) * 0.42;
        let active_end = 150.0 + 240.0 * (shown_pct / 100.0).clamp(0.0, 1.0);
        let rad = active_end * (PI / 180.0);
        let nx = cx + (r - 3.0) * libm::cosf(rad);
        let ny = cy + (r - 3.0) * libm::sinf(rad);
        let cur_needle = gauge_needle_bounds(rect, (cx, cy), (nx, ny));
        let need = (sz as usize).saturating_mul(sz as usize);

        let mut scale_redrawn = false;
        let mut prev_needle_bounds = None;
        let dirty;

        match cache {
            Some(c) if c.buf.len() >= need => {
                let valid = c.valid
                    && c.rect == rect
                    && c.border == self.theme.border
                    && c.bg == self.theme.bg;
                if !valid {
                    let mut sc = SliceCanvas {
                        buf: &mut c.buf[..need],
                        rect,
                    };
                    sc.clear(self.theme.bg);
                    draw_gauge_arc(&mut sc, rect, (cx, cy), r, 150.0, 390.0, self.theme.border);
                    c.rect = rect;
                    c.border = self.theme.border;
                    c.bg = self.theme.bg;
                    c.valid = true;
                    c.scale_draws = c.scale_draws.saturating_add(1);
                    c.last_needle = None;
                    scale_redrawn = true;
                    dirty = rect;
                    blit_slice_region(self.canvas, rect, &c.buf[..need], rect);
                } else {
                    prev_needle_bounds = c.last_needle;
                    let restore = match c.last_needle {
                        Some(prev) => prev.union(cur_needle).intersect(rect),
                        None => cur_needle,
                    };
                    dirty = restore;
                    blit_slice_region(self.canvas, rect, &c.buf[..need], restore);
                }
                c.last_needle = Some(cur_needle);
            }
            _ => {
                // Cache-less fallback: redraw static track arc every frame.
                self.canvas.fill_rect(rect, self.theme.bg);
                draw_gauge_arc(self.canvas, rect, (cx, cy), r, 150.0, 390.0, self.theme.border);
                scale_redrawn = true;
                dirty = rect;
            }
        }

        if active_end > 151.0 {
            draw_gauge_arc(
                self.canvas,
                rect,
                (cx, cy),
                r - 1.0,
                150.0,
                active_end,
                self.theme.bar_fg,
            );
        }
        draw_gauge_line(self.canvas, rect, (cx, cy), (nx, ny), self.theme.accent);
        self.canvas
            .fill_rect(IRect::new(cx as i32 - 1, cy as i32 - 1, 3, 3), self.theme.text);

        if !label.is_empty() {
            let (tw, th) = self.font.measure_line(label);
            let tx = rect.x0 + (sz - tw) / 2;
            let ty = (rect.y1 - th - 1).max(rect.y0);
            draw_text_line(self.font, self.canvas, tx, ty, label, self.theme.text, None);
        }

        GaugeFrame {
            rect,
            dirty,
            scale_redrawn,
            prev_needle_bounds,
            needle_bounds: cur_needle,
        }
    }

    /// Horizontal step progress indicator (`[1]--[2]--[3]`, matches `cpui::Steps`).
    pub fn steps(&mut self, labels: &[&str], current: usize, width: i32) -> IRect {
        let key = self.next_widget_key(b"steps");
        let rect = self.alloc_rect(width, 11);
        if labels.is_empty() {
            return rect;
        }
        let anim_cur = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key, 0, current as f32, Motion::REVEAL, Some(rect)),
            None => current as f32,
        };
        let n = labels.len() as i32;
        let slot_w = width / n;
        for (i, &lbl) in labels.iter().enumerate() {
            let x0 = rect.x0 + (i as i32) * slot_w;
            let lit = ((anim_cur + 1.0) - (i as f32)).clamp(0.0, 1.0);
            let (bg, fg) = if self.theme.is_mono() {
                if i <= current {
                    (self.theme.accent, self.theme.accent_text)
                } else {
                    (self.theme.surface, self.theme.muted_text)
                }
            } else {
                (
                    self.theme.surface.lerp(self.theme.accent, lit),
                    self.theme.muted_text.lerp(self.theme.accent_text, lit),
                )
            };
            let pill_w = (slot_w - 3).max(8);
            let pill_h = (self.font.line_height() + 4).max(11);
            let pill = IRect::new(x0, rect.y0, pill_w, pill_h);
            self.canvas.fill_rect(pill, bg);
            self.canvas.stroke_rect(pill, 1, self.theme.border);
            let (tw, th) = self.font.measure_line(lbl);
            let tx = pill.x0 + (pill.width() - tw).max(0) / 2;
            let ty = pill.y0 + (pill.height() - th) / 2;
            draw_text_line(self.font, self.canvas, tx, ty, lbl, fg, None);
        }
        rect
    }

    /// Compact data table with header and row dividers (matches `cpui::Table`).
    pub fn table<const COLS: usize>(
        &mut self,
        headers: &[&str; COLS],
        rows: &[[&str; COLS]],
        width: i32,
        row_height: i32,
    ) -> IRect {
        let total_rows = 1 + rows.len() as i32;
        let h = total_rows * row_height + 1;
        let rect = self.alloc_rect(width, h);
        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let col_w = (width - 2) / (COLS.max(1) as i32);
        let max_cell_px = (col_w - 5).max(0);
        let fh = self.font.line_height();
        let hdr_rect = IRect::new(rect.x0 + 1, rect.y0 + 1, width - 2, row_height - 1);
        self.canvas.fill_rect(hdr_rect, self.theme.bg);
        for (c, &h_txt) in headers.iter().enumerate() {
            let cx = rect.x0 + 3 + (c as i32) * col_w;
            let cy = hdr_rect.y0 + (hdr_rect.height() - fh).max(0) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                cx,
                cy,
                clip_text_px(self.font, h_txt, max_cell_px),
                self.theme.muted_text,
                None,
            );
        }
        self.canvas
            .draw_hline(rect.x0 + 1, rect.y0 + row_height, width - 2, self.theme.border);

        let clip = self.canvas.clip_rect();
        for (r_idx, row) in rows.iter().enumerate() {
            let ry = rect.y0 + 1 + ((r_idx as i32) + 1) * row_height;
            let r_rect = IRect::new(rect.x0 + 1, ry, width - 2, row_height - 1);
            if !r_rect.intersect(clip).is_empty() {
                for (c, &cell) in row.iter().enumerate() {
                    let cx = rect.x0 + 3 + (c as i32) * col_w;
                    let cy = r_rect.y0 + (r_rect.height() - fh).max(0) / 2;
                    draw_text_line(
                        self.font,
                        self.canvas,
                        cx,
                        cy,
                        clip_text_px(self.font, cell, max_cell_px),
                        self.theme.text,
                        None,
                    );
                }
            }
        }
        rect
    }

    /// Fixed-header, virtualized data table with caller-owned sorting and shared horizontal scroll.
    ///
    /// Only rows intersecting the visible body viewport are queried from `source`, so large tables
    /// (e.g., 10,000+ rows) require zero heap allocation and no full-data copy. Clicking a sortable
    /// header emits a single [`TableSort`] intent in [`TableOutput::sort_request`]; selection is
    /// tracked by stable row key (`TableState::selected_key`) so it survives re-sorting.
    pub fn data_table<const COLS: usize, S: TableDataSource<COLS>>(
        &mut self,
        columns: &[TableColumn<'_>; COLS],
        source: &mut S,
        state: &mut TableState,
        width: i32,
        viewport_height: i32,
        row_height: i32,
    ) -> TableOutput {
        let row_h = row_height.max(1);
        let h = viewport_height.max(row_h + 2);
        let rect = self.alloc_rect(width, h);
        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let inner_x = rect.x0 + 1;
        let inner_w = (rect.width() - 2).max(0);
        let hdr_rect = IRect::new(inner_x, rect.y0 + 1, inner_w, (row_h - 1).max(0));
        let body_y = rect.y0 + row_h + 1;
        let body_h = (rect.y1 - 1 - body_y).max(0);
        let body_rect = IRect::new(inner_x, body_y, inner_w, body_h);

        let fh = self.font.line_height();
        let scroll_x = state.scroll_x.max(0);
        let mut sort_request = None;

        // Draw fixed header (independent of vertical scroll_y).
        self.canvas.fill_rect(hdr_rect, self.theme.bg);
        let mut col_x = inner_x - scroll_x;
        let hdr_clip = hdr_rect.intersect(self.canvas.clip_rect());
        for (c, col) in columns.iter().enumerate() {
            let cw = col.width.max(0);
            let cell_rect = IRect::new(col_x, hdr_rect.y0, cw, hdr_rect.height());
            let vis_cell = cell_rect.intersect(hdr_clip);
            if !vis_cell.is_empty() {
                if col.sortable
                    && self.input.pointer_clicked
                    && let Some((px, py)) = self.input.pointer
                    && vis_cell.contains(px, py)
                {
                    sort_request = Some(match state.sort {
                        Some(s) => s.toggled(c),
                        None => TableSort {
                            column: c,
                            direction: SortDirection::Ascending,
                        },
                    });
                }
                let indicator = match state.sort {
                    Some(s) if s.column == c => match s.direction {
                        SortDirection::Ascending => " ^",
                        SortDirection::Descending => " v",
                    },
                    _ => "",
                };
                let max_px = (cw - 5).max(0);
                let tx = (cell_rect.x0 + 3).max(vis_cell.x0);
                let ty = hdr_rect.y0 + (hdr_rect.height() - fh).max(0) / 2;
                let drawn = clip_text_px(self.font, col.header, max_px);
                draw_text_line(self.font, self.canvas, tx, ty, drawn, self.theme.muted_text, None);
                if !indicator.is_empty() {
                    let (dw, _) = self.font.measure_line(drawn);
                    let ix = tx + dw;
                    if ix < vis_cell.x1 {
                        draw_text_line(
                            self.font,
                            self.canvas,
                            ix,
                            ty,
                            clip_text_px(self.font, indicator, vis_cell.x1 - ix),
                            self.theme.accent,
                            None,
                        );
                    }
                }
            }
            col_x = col_x.saturating_add(cw);
        }
        self.canvas
            .draw_hline(inner_x, rect.y0 + row_h, inner_w, self.theme.border);

        // Virtualized body: query only rows overlapping body_rect.
        let row_count = source.row_count();
        let scroll_y = state.scroll_y.max(0);
        let first_row = (scroll_y / row_h) as usize;
        let sub_scroll = scroll_y % row_h;
        let max_vis_rows = if body_h > 0 {
            ((body_h + sub_scroll + row_h - 1) / row_h) as usize
        } else {
            0
        };
        let last_row = first_row.saturating_add(max_vis_rows).min(row_count);
        let body_clip = body_rect.intersect(self.canvas.clip_rect());

        if row_count > 0 && !body_clip.is_empty() {
            for r in first_row..last_row {
                let ry = body_rect.y0 + ((r - first_row) as i32) * row_h - sub_scroll;
                let r_rect = IRect::new(inner_x, ry, inner_w, row_h);
                let vis_row = r_rect.intersect(body_clip);
                if vis_row.is_empty() {
                    continue;
                }
                let key = source.row_key(r);
                if self.input.pointer_clicked
                    && let Some((px, py)) = self.input.pointer
                    && vis_row.contains(px, py)
                {
                    state.selected_key = Some(key);
                }
                let is_selected = state.selected_key == Some(key);
                if is_selected {
                    self.canvas.fill_rect(vis_row, self.theme.accent);
                }
                let fg = if is_selected {
                    self.theme.accent_text
                } else {
                    self.theme.text
                };

                let mut cx = inner_x - scroll_x;
                for (c, col) in columns.iter().enumerate() {
                    let cw = col.width.max(0);
                    let cell_rect = IRect::new(cx, r_rect.y0, cw, r_rect.height());
                    let vis_cell = cell_rect.intersect(vis_row);
                    if !vis_cell.is_empty() {
                        let cell_txt = source.cell_text(r, c);
                        let max_px = (cw - 5).max(0);
                        let tx = (cell_rect.x0 + 3).max(vis_cell.x0);
                        let ty = r_rect.y0 + (r_rect.height() - fh).max(0) / 2;
                        draw_text_line(
                            self.font,
                            self.canvas,
                            tx,
                            ty,
                            clip_text_px(self.font, cell_txt, max_px),
                            fg,
                            None,
                        );
                    }
                    cx = cx.saturating_add(cw);
                }
            }
        }

        TableOutput {
            rect,
            header_rect: hdr_rect,
            body_rect,
            sort_request,
            selected_key: state.selected_key,
            visible_range: (first_row.min(row_count), last_row),
        }
    }

    /// Custom immediate-mode drawing area (waveforms, gauges, charts; matches `cpui::Ui::canvas`).
    pub fn canvas_area(
        &mut self,
        width: i32,
        height: i32,
        paint: impl FnOnce(&mut C, IRect, Theme),
    ) -> IRect {
        let rect = self.alloc_rect(width, height);
        if !rect.intersect(self.canvas.clip_rect()).is_empty() {
            paint(self.canvas, rect, self.theme);
        }
        rect
    }

    /// Custom immediate-mode drawing area that also passes the visible clip rectangle
    /// inverse-transformed into local `(0..width, 0..height)` coordinates so callers can
    /// skip irrelevant tiles or image blocks before decoding.
    pub fn canvas_area_damaged(
        &mut self,
        width: i32,
        height: i32,
        paint: impl FnOnce(&mut C, IRect, IRect, Theme),
    ) -> IRect {
        let rect = self.alloc_rect(width, height);
        let local_clip = crate::canvas_local_clip(rect, self.canvas.clip_rect());
        if !local_clip.is_empty() {
            paint(self.canvas, rect, local_clip, self.theme);
        }
        rect
    }

    /// Virtualized scrollable list with automatic smooth pixel-gliding scroll & selection bar
    /// when [`crate::Animator`] is attached, plus automatic right-edge scrollbar thumb!
    pub fn list(
        &mut self,
        items: &[&str],
        scroll_offset: usize,
        selected: usize,
        visible_rows: usize,
        item_height: i32,
        width: Option<i32>,
    ) -> (Response, Option<usize>) {
        self.list_with(
            items.len(),
            scroll_offset,
            selected,
            visible_rows,
            item_height,
            width,
            |idx| items[idx],
        )
    }

    /// Virtualized scrollable list backed by an index-based callback so large data sources
    /// (Flash logs, sensor ring buffers, etc.) only materialize rows inside the visible viewport.
    ///
    /// Automatically clamps `scroll_offset` and `selected` when `item_count` shrinks between frames.
    #[allow(clippy::too_many_arguments)]
    pub fn list_with<'b, F>(
        &mut self,
        item_count: usize,
        scroll_offset: usize,
        selected: usize,
        visible_rows: usize,
        item_height: i32,
        width: Option<i32>,
        mut item_text: F,
    ) -> (Response, Option<usize>)
    where
        F: FnMut(usize) -> &'b str,
    {
        let key = self.next_widget_key(b"list");
        let avail = self.available_rect();
        let w = width.unwrap_or_else(|| avail.width());
        let h = (visible_rows as i32) * item_height;
        let rect = self.alloc_rect(w, h);

        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let item_h = item_height.max(1);
        let max_scroll_rows = item_count.saturating_sub(visible_rows);
        let clamped_scroll = scroll_offset.min(max_scroll_rows);
        let clamped_selected = if item_count == 0 {
            0
        } else {
            selected.min(item_count - 1)
        };
        let target_scroll_px = clamped_scroll
            .saturating_mul(item_h as usize)
            .min(i32::MAX as usize) as i32;
        let target_sel_px = clamped_selected
            .saturating_mul(item_h as usize)
            .min(i32::MAX as usize) as i32;

        let (scroll_px, sel_px) = match self.anim.as_deref_mut() {
            Some(a) => {
                let sp = a.step_length(key, 0, target_scroll_px as f32, Motion::GLIDE, Some(rect));
                let sl = a.step_length(key, 1, target_sel_px as f32, Motion::DEFAULT, Some(rect));
                ((sp + 0.5) as i32, (sl + 0.5) as i32)
            }
            None => (target_scroll_px, target_sel_px),
        };

        let inner = IRect {
            x0: rect.x0 + 1,
            y0: rect.y0 + 1,
            x1: (rect.x1 - 1).max(rect.x0 + 1),
            y1: (rect.y1 - 1).max(rect.y0 + 1),
        };
        let has_scrollbar = item_count > visible_rows && inner.width() > 16;
        let content_w = if has_scrollbar {
            inner.width() - 3
        } else {
            inner.width()
        };

        let mut clicked_item = None;
        let first_idx = (scroll_px / item_h).max(0) as usize;
        let last_idx = (((scroll_px as i64 + inner.height() as i64 + item_h as i64 - 1)
            / item_h as i64)
            .max(0) as usize)
            .min(item_count);

        let mut clipped = ClippedCanvas::new(self.canvas, inner);

        // Draw gliding selection highlight bar inside clipped viewport
        if item_count > 0 {
            let sel_bar = IRect::new(
                inner.x0,
                inner.y0 + sel_px - scroll_px,
                content_w,
                item_h - 1,
            );
            clipped.fill_rect(sel_bar, self.theme.accent);

            for idx in first_idx..last_idx {
                let row_y = inner.y0 + (idx as i32) * item_h - scroll_px;
                let row_rect = IRect::new(inner.x0, row_y, content_w, item_h - 1);
                let hit_rect = row_rect.intersect(inner);
                if self.input.pointer_clicked
                    && !hit_rect.is_empty()
                    && self
                        .input
                        .pointer
                        .is_some_and(|(px, py)| hit_rect.contains(px, py))
                {
                    clicked_item = Some(idx);
                }
                if row_rect.intersect(clipped.clip_rect()).is_empty() {
                    continue;
                }
                let raw_item = item_text(idx);
                let mid_y = row_y + (item_h - 1) / 2;
                let over_sel = mid_y >= sel_bar.y0 && mid_y < sel_bar.y1;
                let fg = if over_sel {
                    self.theme.accent_text
                } else {
                    self.theme.text
                };
                let ty = row_rect.y0 + (row_rect.height() - self.font.line_height()).max(0) / 2;
                let max_text_w = (row_rect.width() - 6).max(0);
                let clipped_item = clip_text_px(self.font, raw_item, max_text_w);
                draw_text_line(self.font, &mut clipped, row_rect.x0 + 3, ty, clipped_item, fg, None);
            }
        }

        if has_scrollbar {
            let total_px = ((item_count as i64) * (item_h as i64)).max(1);
            let track_h = inner.height().max(4) as i64;
            let thumb_h = ((track_h * track_h) / total_px).clamp(4, track_h);
            let max_scroll = (total_px - track_h).max(1);
            let thumb_y = inner.y0
                + (((scroll_px as i64).clamp(0, max_scroll) * (track_h - thumb_h)) / max_scroll)
                    as i32;
            self.canvas.fill_rect(
                IRect::new(inner.x1 - 2, thumb_y, 2, thumb_h as i32),
                self.theme.border,
            );
        }

        (
            Response {
                rect,
                clicked: clicked_item.is_some(),
                changed: clicked_item.is_some(),
                focused: false,
                hovered: false,
            },
            clicked_item,
        )
    }

    /// Virtualized grouped list with pinned and push-off sticky section headers.
    ///
    /// Tracks only the active (pinned / being pushed out) header and the next header entering
    /// the viewport. Items occluded by the sticky header do not receive pointer clicks, and
    /// `StickyHeaderState::header_damage` reports the extra screen-space region drawn by the
    /// header overlay.
    #[allow(clippy::too_many_arguments)]
    pub fn grouped_list(
        &mut self,
        sections: &[ListSection<'_>],
        scroll_px: i32,
        selected: Option<(usize, usize)>,
        header_height: i32,
        item_height: i32,
        viewport_height: i32,
        width: Option<i32>,
    ) -> (Response, Option<(usize, usize)>, StickyHeaderState) {
        let _key = self.next_widget_key(b"grouped_list");
        let avail = self.available_rect();
        let w = width.unwrap_or_else(|| avail.width());
        let h = viewport_height.max(1);
        let rect = self.alloc_rect(w, h);

        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let inner = IRect {
            x0: rect.x0 + 1,
            y0: rect.y0 + 1,
            x1: (rect.x1 - 1).max(rect.x0 + 1),
            y1: (rect.y1 - 1).max(rect.y0 + 1),
        };
        let header_h = header_height.max(1);
        let item_h = item_height.max(1);
        let scroll = scroll_px.max(0);

        let mut total_px = 0i32;
        for sec in sections {
            total_px = total_px
                .saturating_add(header_h)
                .saturating_add((sec.items.len() as i32).saturating_mul(item_h));
        }

        let has_scrollbar = total_px > inner.height() && inner.width() > 16;
        let content_w = if has_scrollbar {
            inner.width() - 3
        } else {
            inner.width()
        };
        let content_inner = IRect::new(inner.x0, inner.y0, content_w, inner.height());

        let sticky = compute_sticky_headers(
            sections,
            scroll,
            inner.height(),
            header_h,
            item_h,
            content_inner,
        );

        let mut clipped = ClippedCanvas::new(self.canvas, content_inner);
        let mut clicked_item = None;

        // First pass: draw visible rows and in-flow headers (skipping active/next which are
        // drawn exclusively by the sticky header pass so headers are never duplicated).
        let mut sec_y = 0i32;
        for (sec_idx, sec) in sections.iter().enumerate() {
            let sec_end = sec_y
                .saturating_add(header_h)
                .saturating_add((sec.items.len() as i32).saturating_mul(item_h));

            if sec_end <= scroll {
                sec_y = sec_end;
                continue;
            }
            if sec_y >= scroll.saturating_add(inner.height()) {
                break;
            }

            let is_sticky_managed =
                sticky.active_section == Some(sec_idx) || sticky.next_section == Some(sec_idx);
            if !is_sticky_managed {
                let hdr_rect = IRect::new(content_inner.x0, content_inner.y0 + sec_y - scroll, content_w, header_h);
                if !hdr_rect.intersect(content_inner).is_empty() {
                    clipped.fill_rect(hdr_rect, self.theme.bg);
                    let ty = hdr_rect.y0 + (hdr_rect.height() - self.font.line_height()).max(0) / 2;
                    let text = clip_text_px(self.font, sec.title, (hdr_rect.width() - 6).max(0));
                    draw_text_line(self.font, &mut clipped, hdr_rect.x0 + 3, ty, text, self.theme.text, None);
                }
            }

            let items_start_y = sec_y.saturating_add(header_h);
            for (row_idx, &raw_item) in sec.items.iter().enumerate() {
                let row_y_abs = items_start_y.saturating_add((row_idx as i32).saturating_mul(item_h));
                let row_y = content_inner.y0 + row_y_abs - scroll;
                let row_rect = IRect::new(content_inner.x0, row_y, content_w, item_h - 1);
                let hit_rect = row_rect.intersect(content_inner);
                if hit_rect.is_empty() {
                    continue;
                }

                // Occluded region under sticky header must not receive clicks.
                if self.input.pointer_clicked
                    && self.input.pointer.is_some_and(|(px, py)| {
                        hit_rect.contains(px, py) && !sticky.header_damage.contains(px, py)
                    })
                {
                    clicked_item = Some((sec_idx, row_idx));
                }

                let is_sel = selected == Some((sec_idx, row_idx));
                if is_sel {
                    clipped.fill_rect(row_rect, self.theme.accent);
                }
                let fg = if is_sel {
                    self.theme.accent_text
                } else {
                    self.theme.text
                };
                let ty = row_rect.y0 + (row_rect.height() - self.font.line_height()).max(0) / 2;
                let text = clip_text_px(self.font, raw_item, (row_rect.width() - 6).max(0));
                draw_text_line(self.font, &mut clipped, row_rect.x0 + 3, ty, text, fg, None);
            }

            sec_y = sec_end;
        }

        // Second pass: draw active sticky header and next header (if visible).
        if let Some(active_idx) = sticky.active_section {
            let sec = &sections[active_idx];
            let hdr_rect = IRect::new(
                content_inner.x0,
                content_inner.y0 + sticky.active_y_offset,
                content_w,
                header_h,
            );
            clipped.fill_rect(hdr_rect, self.theme.bg);
            let ty = hdr_rect.y0 + (hdr_rect.height() - self.font.line_height()).max(0) / 2;
            let text = clip_text_px(self.font, sec.title, (hdr_rect.width() - 6).max(0));
            draw_text_line(self.font, &mut clipped, hdr_rect.x0 + 3, ty, text, self.theme.text, None);
        }

        if let (Some(next_idx), Some(next_y_off)) = (sticky.next_section, sticky.next_y_offset) {
            let sec = &sections[next_idx];
            let hdr_rect = IRect::new(
                content_inner.x0,
                content_inner.y0 + next_y_off,
                content_w,
                header_h,
            );
            clipped.fill_rect(hdr_rect, self.theme.bg);
            let ty = hdr_rect.y0 + (hdr_rect.height() - self.font.line_height()).max(0) / 2;
            let text = clip_text_px(self.font, sec.title, (hdr_rect.width() - 6).max(0));
            draw_text_line(self.font, &mut clipped, hdr_rect.x0 + 3, ty, text, self.theme.text, None);
        }

        if has_scrollbar {
            let track_h = inner.height().max(4);
            let thumb_h = ((track_h * track_h) / total_px.max(1)).clamp(4, track_h);
            let max_scroll = (total_px - track_h).max(1);
            let thumb_y = inner.y0
                + ((scroll.clamp(0, max_scroll) * (track_h - thumb_h)) / max_scroll);
            self.canvas.fill_rect(
                IRect::new(inner.x1 - 2, thumb_y, 2, thumb_h),
                self.theme.border,
            );
        }

        (
            Response {
                rect,
                clicked: clicked_item.is_some(),
                changed: clicked_item.is_some(),
                focused: false,
                hovered: false,
            },
            clicked_item,
            sticky,
        )
    }

    /// Floating notification toast overlay that smoothly slides in from the bottom edge of `screen`
    /// (`Motion::SPRING`) while `open == true` and slides back out when dismissed (matches `cpui::Toasts`).
    pub fn toast(&mut self, open: bool, tone: Tone, title: &str, screen: IRect) -> IRect {
        let key = self.next_widget_key(b"toast");
        let fh = self.font.line_height();
        let h = (fh + 6).max(14);
        let margin_x = if screen.width() <= 132 { 3 } else { 12 };
        let w = (screen.width() - margin_x * 2).clamp(48, 220);
        let x0 = screen.x0 + (screen.width() - w) / 2;
        let rest_y = screen.y1 - h - 2;
        let full_travel_rect = IRect::new(x0, rest_y - 3, w, h + 6);

        let shown = match self.anim.as_deref_mut() {
            Some(a) => a.fade(key, 0, open, Motion::SPRING, Some(full_travel_rect)),
            None => {
                if open {
                    1.0
                } else {
                    0.0
                }
            }
        };
        if !open && shown <= 0.01 {
            return IRect::EMPTY;
        }

        let slide_off = (((h + 3) as f32) * (1.0 - shown) + 0.5) as i32;
        let rect = IRect::new(x0, rest_y + slide_off, w, h);
        let (bg, fg, border) = self.theme.tone_colors(tone);
        self.paint_box(rect, Some(bg), Some(border), 1);
        self.canvas
            .fill_rect(IRect::new(rect.x0, rect.y0, 3, rect.height()), border);

        let icon_shapes = match tone {
            Tone::Success => IconName::Check.shapes(),
            Tone::Warning => IconName::Warning.shapes(),
            Tone::Danger => IconName::Error.shapes(),
            Tone::Info | Tone::Neutral => IconName::Bell.shapes(),
        };
        draw_shapes_rotated(
            self.canvas,
            &icon_shapes,
            rect.x0 + 5,
            rect.y0 + (h - 8) / 2,
            8,
            0.0,
            fg,
        );

        let max_w = (rect.width() - 18).max(0);
        let clipped_txt = clip_text_px(self.font, title, max_w);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 16,
            rect.y0 + (h - fh).max(0) / 2,
            clipped_txt,
            fg,
            None,
        );
        rect
    }

    /// Centered modal confirmation dialog overlay with animated pop-in reveal and `[NO]` / `[OK]` actions (matches `cpui::Ui::dialog`).
    pub fn dialog(
        &mut self,
        open: &mut bool,
        title: &str,
        message: &str,
        screen: IRect,
    ) -> DialogAction {
        self.dialog_with_labels(open, title, message, "NO", "OK", screen)
    }

    /// Centered modal confirmation dialog with customizable action labels.
    ///
    /// When the combined minimum width and gap of both buttons exceeds the
    /// available action-row width, both actions switch together to a stacked
    /// vertical layout (similar to Flutter's `OverflowBar`) while keeping the
    /// cancel/confirm focus order and business identity stable.
    pub fn dialog_with_labels(
        &mut self,
        open: &mut bool,
        title: &str,
        message: &str,
        cancel_label: &str,
        ok_label: &str,
        screen: IRect,
    ) -> DialogAction {
        let key = self.next_widget_key(b"dlg");
        let w = (screen.width() - 12).clamp(80, 210);
        let fh = self.font.line_height();
        let btn_h = (fh + 4).max(11);
        let btn_gap = 4;
        let side_pad = 4;
        let bottom_pad = 3;
        let btn_pad_x = 10;
        let cancel_w = (self.font.measure_line(cancel_label).0 + btn_pad_x).max(30);
        let ok_w = (self.font.measure_line(ok_label).0 + btn_pad_x).max(30);
        let avail_w = (w - side_pad * 2).max(1);
        let base_h = if screen.height() <= 68 { 46 } else { 62 };
        let stacked = cancel_w.saturating_add(btn_gap).saturating_add(ok_w) > avail_w;
        let min_stacked_h = fh + 8 + btn_h * 2 + btn_gap + bottom_pad;
        let h = if stacked {
            base_h.max(min_stacked_h).min(screen.height().max(base_h))
        } else {
            base_h
        };
        let x0 = screen.x0 + (screen.width() - w) / 2;
        let rest_y = screen.y0 + (screen.height() - h) / 2;
        let dirty_zone = IRect::new(x0 - 2, rest_y - 2, w + 4, h + 10);

        let shown = match self.anim.as_deref_mut() {
            Some(a) => a.fade(key, 0, *open, Motion::REVEAL, Some(dirty_zone)),
            None => {
                if *open {
                    1.0
                } else {
                    0.0
                }
            }
        };
        if !*open && shown <= 0.01 {
            return DialogAction::None;
        }

        let dy = (6.0 * (1.0 - shown) + 0.5) as i32;
        let rect = IRect::new(x0, rest_y + dy, w, h);

        // Drop shadow + modal card frame
        self.canvas.fill_rect(
            IRect::new(rect.x0 + 2, rect.y0 + 2, rect.width(), rect.height()),
            self.theme.bg,
        );
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.accent), 1);

        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + 3,
            title,
            self.theme.text,
            None,
        );
        self.canvas
            .draw_hline(rect.x0 + 3, rect.y0 + fh + 5, rect.width() - 6, self.theme.border);
        draw_text_wrapped(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + fh + 8,
            (rect.width() - 10).max(16),
            message,
            self.theme.muted_text,
        );

        let mut action = DialogAction::None;
        let content_rect = IRect::new(
            rect.x0 + side_pad,
            rect.y0 + fh + 6,
            (rect.width() - side_pad * 2).max(1),
            (rect.height() - fh - 6 - bottom_pad).max(1),
        );
        let layout = layout_dialog_actions(content_rect, cancel_w, ok_w, btn_h, btn_gap);

        if *open {
            let (c_foc, c_hov, c_clk) = self.next_focus_hit(layout.cancel_rect);
            let (o_foc, o_hov, o_clk) = self.next_focus_hit(layout.ok_rect);

            for (r, hot, primary, txt) in [
                (layout.cancel_rect, c_foc || c_hov, false, cancel_label),
                (layout.ok_rect, o_foc || o_hov, true, ok_label),
            ] {
                let (bg, fg) = if hot || primary {
                    (self.theme.accent, self.theme.accent_text)
                } else {
                    (self.theme.bg, self.theme.text)
                };
                self.paint_box(r, Some(bg), Some(self.theme.border), 1);
                let (tw, th) = self.font.measure_line(txt);
                draw_text_line(
                    self.font,
                    self.canvas,
                    r.x0 + (r.width() - tw) / 2,
                    r.y0 + (r.height() - th) / 2,
                    txt,
                    fg,
                    None,
                );
            }

            if c_clk {
                *open = false;
                action = DialogAction::Cancelled;
            } else if o_clk {
                *open = false;
                action = DialogAction::Confirmed;
            }
        }
        action
    }

    /// Modal confirmation dialog with safe initial focus and release-before-confirm guarding.
    ///
    /// Unlike [`Ui::dialog`], this variant uses [`ConfirmGuard`] to:
    /// - place initial focus according to `guard.initial_focus()` (default: [`InitialFocus::Cancel`])
    /// - ignore confirm/touch edges until any input held when the dialog opened is released
    /// - commit at most once per open cycle
    pub fn dialog_guarded(
        &mut self,
        open: &mut bool,
        title: &str,
        message: &str,
        screen: IRect,
        guard: &mut ConfirmGuard,
    ) -> DialogAction {
        let _initial = guard.begin_frame(*open, self.input.confirm, self.input.pointer_down);
        let key = self.next_widget_key(b"dlg_g");
        let w = (screen.width() - 12).clamp(80, 210);
        let h = if screen.height() <= 68 { 46 } else { 62 };
        let x0 = screen.x0 + (screen.width() - w) / 2;
        let rest_y = screen.y0 + (screen.height() - h) / 2;
        let dirty_zone = IRect::new(x0 - 2, rest_y - 2, w + 4, h + 10);

        let shown = match self.anim.as_deref_mut() {
            Some(a) => a.fade(key, 0, *open, Motion::REVEAL, Some(dirty_zone)),
            None => {
                if *open {
                    1.0
                } else {
                    0.0
                }
            }
        };
        if !*open && shown <= 0.01 {
            return DialogAction::None;
        }

        let dy = (6.0 * (1.0 - shown) + 0.5) as i32;
        let rect = IRect::new(x0, rest_y + dy, w, h);

        self.canvas.fill_rect(
            IRect::new(rect.x0 + 2, rect.y0 + 2, rect.width(), rect.height()),
            self.theme.bg,
        );
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.accent), 1);

        let fh = self.font.line_height();
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + 3,
            title,
            self.theme.text,
            None,
        );
        self.canvas
            .draw_hline(rect.x0 + 3, rect.y0 + fh + 5, rect.width() - 6, self.theme.border);
        draw_text_wrapped(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + fh + 8,
            (rect.width() - 10).max(16),
            message,
            self.theme.muted_text,
        );

        let mut action = DialogAction::None;
        let btn_h = (fh + 4).max(11);
        let btn_y = rect.y1 - btn_h - 3;
        let btn_w = (self.font.measure_line("确认").0 + 10).max(30);
        let cancel_r = IRect::new(rect.x1 - btn_w * 2 - 8, btn_y, btn_w, btn_h);
        let ok_r = IRect::new(rect.x1 - btn_w - 4, btn_y, btn_w, btn_h);

        if *open {
            let (c_foc, c_hov, c_clk) = self.next_focus_hit(cancel_r);
            let (o_foc, o_hov, o_clk) = self.next_focus_hit(ok_r);
            let safe_default = guard.initial_focus() == InitialFocus::Cancel;

            for (r, hot, primary, txt) in [
                (cancel_r, c_foc || c_hov, safe_default, "NO"),
                (ok_r, o_foc || o_hov, !safe_default, "OK"),
            ] {
                let (bg, fg) = if hot || primary {
                    (self.theme.accent, self.theme.accent_text)
                } else {
                    (self.theme.bg, self.theme.text)
                };
                self.paint_box(r, Some(bg), Some(self.theme.border), 1);
                let (tw, th) = self.font.measure_line(txt);
                draw_text_line(
                    self.font,
                    self.canvas,
                    r.x0 + (r.width() - tw) / 2,
                    r.y0 + (r.height() - th) / 2,
                    txt,
                    fg,
                    None,
                );
            }

            if c_clk && !guard.is_awaiting_release() {
                *open = false;
                guard.reset();
                action = DialogAction::Cancelled;
            } else if o_clk && guard.accept_confirm(true) {
                *open = false;
                action = DialogAction::Confirmed;
            }
        }
        action
    }

    /// Modal confirmation dialog with a nested [`FocusScopeStack`] trap.
    ///
    /// Focus for the dialog's `NO` (`0`) and `OK` (`1`) buttons is isolated from
    /// background widgets while `*open` is `true`, and restored (or clamped to `0`
    /// if the triggering widget disappeared) when the dialog closes.
    #[allow(clippy::too_many_arguments)]
    pub fn dialog_scoped(
        &mut self,
        open: &mut bool,
        title: &str,
        message: &str,
        screen: IRect,
        scopes: &mut FocusScopeStack,
        scope_id: u32,
        background_focus: &mut usize,
        background_count: usize,
    ) -> DialogAction {
        if !*open {
            if scopes.top().is_some_and(|s| s.id == scope_id) {
                *background_focus = scopes.pop(background_count);
            }
            return self.dialog(open, title, message, screen);
        }

        if scopes.top().is_none_or(|s| s.id != scope_id) {
            let return_focus = scopes.active_focus(*background_focus, background_count);
            let _ = scopes.push(scope_id, return_focus, 0, 2);
        } else {
            scopes.set_top_count(2);
        }

        let prev_focus = self.focus_index;
        let prev_cursor = self.focus_cursor;
        self.focus_index = scopes.active_focus(*background_focus, background_count);
        self.focus_cursor = 0;

        let action = self.dialog(open, title, message, screen);

        self.focus_index = prev_focus;
        self.focus_cursor = prev_cursor;

        if !*open && scopes.top().is_some_and(|s| s.id == scope_id) {
            let restored = scopes.pop(background_count);
            if !scopes.is_active() {
                *background_focus = restored;
            }
        }
        action
    }
}

/// Result of rendering a split static-scale / dynamic-needle gauge via [`Ui::gauge_cached`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GaugeFrame {
    /// Outer gauge bounding box.
    pub rect: IRect,
    /// Bounding box invalidated by this frame (`prev_needle | cur_needle` on cache hit,
    /// or `rect` on cache miss / fallback).
    pub dirty: IRect,
    /// `true` if the static background track arc was rasterized on this call.
    pub scale_redrawn: bool,
    /// Previous frame's needle bounding box, when available.
    pub prev_needle_bounds: Option<IRect>,
    /// Current frame's needle bounding box (includes the center hub).
    pub needle_bounds: IRect,
}

/// Optional zero-heap static-scale cache for [`Ui::gauge_cached`].
///
/// Backed by a caller-provided slice of at least `size * size` [`Color`] pixels.
/// Keeps track of how many times the static scale arc was rasterized via
/// [`GaugeScaleCache::scale_draws`].
pub struct GaugeScaleCache<'a> {
    buf: &'a mut [Color],
    rect: IRect,
    border: Color,
    bg: Color,
    valid: bool,
    last_needle: Option<IRect>,
    scale_draws: u32,
}

impl<'a> GaugeScaleCache<'a> {
    /// Creates an empty cache backed by `buf` (needs `size * size` pixels to activate).
    #[inline]
    pub fn new(buf: &'a mut [Color]) -> Self {
        Self {
            buf,
            rect: IRect::EMPTY,
            border: Color::BLACK,
            bg: Color::BLACK,
            valid: false,
            last_needle: None,
            scale_draws: 0,
        }
    }

    /// Invalidates the cached scale so the next call re-rasterizes it.
    #[inline]
    pub fn invalidate(&mut self) {
        self.valid = false;
        self.last_needle = None;
    }

    /// Number of times the static scale arc has been rasterized into this cache.
    #[inline]
    pub fn scale_draws(&self) -> u32 {
        self.scale_draws
    }

    /// Extra memory bytes backed by this cache's pixel buffer.
    #[inline]
    pub fn buffer_bytes(&self) -> usize {
        self.buf.len().saturating_mul(core::mem::size_of::<Color>())
    }
}

struct SliceCanvas<'a> {
    buf: &'a mut [Color],
    rect: IRect,
}

impl Canvas for SliceCanvas<'_> {
    #[inline]
    fn clip_rect(&self) -> IRect {
        self.rect
    }

    #[inline]
    fn clear(&mut self, color: Color) {
        self.buf.fill(color);
    }

    #[inline]
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        if !self.rect.contains(x, y) {
            return;
        }
        let w = self.rect.width().max(0) as usize;
        let idx = (y - self.rect.y0) as usize * w + (x - self.rect.x0) as usize;
        if let Some(slot) = self.buf.get_mut(idx) {
            *slot = color;
        }
    }
}

fn blit_slice_region<C: Canvas + ?Sized>(
    canvas: &mut C,
    src_rect: IRect,
    src: &[Color],
    region: IRect,
) {
    let target = region.intersect(src_rect).intersect(canvas.clip_rect());
    if target.is_empty() {
        return;
    }
    let w = src_rect.width().max(0) as usize;
    for y in target.y0..target.y1 {
        let row_off = (y - src_rect.y0) as usize * w;
        for x in target.x0..target.x1 {
            let idx = row_off + (x - src_rect.x0) as usize;
            if let Some(&color) = src.get(idx) {
                canvas.set_pixel(x, y, color);
            }
        }
    }
}

fn gauge_needle_bounds(bounds: IRect, p0: (f32, f32), p1: (f32, f32)) -> IRect {
    let x0 = (p0.0 + 0.5) as i32;
    let y0 = (p0.1 + 0.5) as i32;
    let x1 = (p1.0 + 0.5) as i32;
    let y1 = (p1.1 + 0.5) as i32;
    let hub_x0 = p0.0 as i32 - 1;
    let hub_y0 = p0.1 as i32 - 1;
    let hub_x1 = hub_x0 + 3;
    let hub_y1 = hub_y0 + 3;
    let min_x = x0.min(x1).min(hub_x0) - 1;
    let min_y = y0.min(y1).min(hub_y0) - 1;
    let max_x = x0.max(x1).max(hub_x1) + 2;
    let max_y = y0.max(y1).max(hub_y1) + 2;
    IRect::new(min_x, min_y, (max_x - min_x).max(0), (max_y - min_y).max(0)).intersect(bounds)
}

/// Result of laying out dialog action buttons (cancel + confirm).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogActionsLayout {
    /// True when both actions switched to a stacked vertical layout.
    pub stacked: bool,
    /// Bounding rect of the cancel action button.
    pub cancel_rect: IRect,
    /// Bounding rect of the confirm (primary) action button.
    pub ok_rect: IRect,
}

/// Computes horizontal or vertically-stacked bounds for dialog action buttons.
///
/// Mirrors Flutter's `OverflowBar`: if both buttons plus `gap` do not fit within
/// `content_rect.width()`, both switch together to a full-width vertical stack
/// aligned to the bottom of `content_rect` (cancel above, confirm below).
pub fn layout_dialog_actions(
    content_rect: IRect,
    cancel_w: i32,
    ok_w: i32,
    btn_h: i32,
    gap: i32,
) -> DialogActionsLayout {
    let min_cancel_w = cancel_w.max(1);
    let min_ok_w = ok_w.max(1);
    let avail_w = content_rect.width().max(1);
    let needed_row_w = min_cancel_w.saturating_add(gap).saturating_add(min_ok_w);

    if needed_row_w <= avail_w {
        let btn_y = content_rect.y1 - btn_h;
        let ok_r = IRect::new(content_rect.x1 - min_ok_w, btn_y, min_ok_w, btn_h);
        let cancel_r = IRect::new(ok_r.x0 - gap - min_cancel_w, btn_y, min_cancel_w, btn_h);
        DialogActionsLayout {
            stacked: false,
            cancel_rect: cancel_r,
            ok_rect: ok_r,
        }
    } else {
        let ok_r = IRect::new(content_rect.x0, content_rect.y1 - btn_h, avail_w, btn_h);
        let cancel_r = IRect::new(content_rect.x0, ok_r.y0 - gap - btn_h, avail_w, btn_h);
        DialogActionsLayout {
            stacked: true,
            cancel_rect: cancel_r,
            ok_rect: ok_r,
        }
    }
}

fn draw_gauge_line<C: Canvas + ?Sized>(
    canvas: &mut C,
    bounds: IRect,
    p0: (f32, f32),
    p1: (f32, f32),
    color: Color,
) {
    let shape = Shape::Line { from: p0, to: p1 };
    if let Shape::Line { from, to } = shape {
        let mut x0 = (from.0 + 0.5) as i32;
        let mut y0 = (from.1 + 0.5) as i32;
        let x1 = (to.0 + 0.5) as i32;
        let y1 = (to.1 + 0.5) as i32;
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let clip = bounds.intersect(canvas.clip_rect());
        loop {
            if clip.contains(x0, y0) {
                canvas.set_pixel(x0, y0, color);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

fn draw_gauge_arc<C: Canvas + ?Sized>(
    canvas: &mut C,
    bounds: IRect,
    center: (f32, f32),
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    color: Color,
) {
    let steps = (((end_deg - start_deg).abs() * 0.16) as i32).clamp(8, 32);
    let step_rad = ((end_deg - start_deg) / (steps as f32)) * (PI / 180.0);
    let start_rad = start_deg * (PI / 180.0);
    let mut vx = radius * libm::cosf(start_rad);
    let mut vy = radius * libm::sinf(start_rad);
    let cos_s = libm::cosf(step_rad);
    let sin_s = libm::sinf(step_rad);

    let mut prev = (center.0 + vx, center.1 + vy);
    for _ in 0..steps {
        let nx = vx * cos_s - vy * sin_s;
        let ny = vx * sin_s + vy * cos_s;
        vx = nx;
        vy = ny;
        let cur = (center.0 + vx, center.1 + vy);
        draw_gauge_line(canvas, bounds, prev, cur, color);
        prev = cur;
    }
}

/// Tail-follow and history-protection state for streaming or ring-buffered logs.
///
/// Tracks whether the viewport stays anchored to the newest row, accumulates
/// unread rows while the user browses history, and keeps `scroll_offset` valid
/// when a ring buffer evicts its oldest entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LogFollowState {
    scroll_offset: usize,
    visible_rows: usize,
    len: usize,
    evicted_total: u64,
    following: bool,
    unread_count: usize,
}

impl LogFollowState {
    /// Creates a new tail-following log state with the given viewport height in rows.
    pub const fn new(visible_rows: usize) -> Self {
        Self {
            scroll_offset: 0,
            visible_rows,
            len: 0,
            evicted_total: 0,
            following: true,
            unread_count: 0,
        }
    }

    /// Current top row index within the live window (`0..len`).
    #[inline]
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Returns `true` when the viewport automatically tracks newly appended rows.
    #[inline]
    pub const fn following(&self) -> bool {
        self.following
    }

    /// Number of rows appended while tail-following was paused.
    #[inline]
    pub const fn unread_count(&self) -> usize {
        self.unread_count
    }

    /// Configured viewport height in rows.
    #[inline]
    pub const fn visible_rows(&self) -> usize {
        self.visible_rows
    }

    /// Maximum valid `scroll_offset` for `len` live rows and `visible_rows` viewport height.
    #[inline]
    pub const fn max_scroll(len: usize, visible_rows: usize) -> usize {
        len.saturating_sub(visible_rows)
    }

    /// Updates the viewport height in rows, keeping the offset anchored or clamped.
    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows;
        let max = Self::max_scroll(self.len, self.visible_rows);
        if self.following || self.scroll_offset > max {
            self.scroll_offset = max;
        }
    }

    /// Synchronizes state with the backing log window.
    ///
    /// - `len`: current number of live rows available in the buffer.
    /// - `evicted_total`: cumulative number of oldest rows evicted so far.
    pub fn sync(&mut self, len: usize, evicted_total: u64) {
        let evicted_delta = evicted_total.saturating_sub(self.evicted_total);
        let prev_total = (self.len as u64).saturating_add(self.evicted_total);
        let curr_total = (len as u64).saturating_add(evicted_total);
        let appended = curr_total.saturating_sub(prev_total);

        self.len = len;
        self.evicted_total = evicted_total;

        let max = Self::max_scroll(len, self.visible_rows);
        if self.following {
            self.scroll_offset = max;
            self.unread_count = 0;
        } else {
            let evicted_usize = evicted_delta.min(usize::MAX as u64) as usize;
            let appended_usize = appended.min(usize::MAX as u64) as usize;
            self.scroll_offset = self.scroll_offset.saturating_sub(evicted_usize).min(max);
            self.unread_count = self.unread_count.saturating_add(appended_usize);
        }
    }

    /// Scrolls the viewport by `delta` rows (negative scrolls up into history).
    ///
    /// Any upward scroll immediately disables tail-following. Scrolling down to
    /// the bottom re-enables tail-following and clears unread count.
    pub fn scroll_by(&mut self, delta: isize) {
        let max = Self::max_scroll(self.len, self.visible_rows);
        if delta < 0 {
            self.following = false;
            let step = delta.unsigned_abs();
            self.scroll_offset = self.scroll_offset.saturating_sub(step).min(max);
        } else if delta > 0 {
            let next = self
                .scroll_offset
                .saturating_add(delta as usize)
                .min(max);
            self.scroll_offset = next;
            if next == max {
                self.following = true;
                self.unread_count = 0;
            }
        }
    }

    /// Moves the viewport to `offset`, clamped to the valid live window.
    ///
    /// Moving above the bottom disables tail-following; moving to the bottom
    /// re-enables tail-following and clears unread count.
    pub fn scroll_to(&mut self, offset: usize) {
        let max = Self::max_scroll(self.len, self.visible_rows);
        let next = offset.min(max);
        self.scroll_offset = next;
        if next < max {
            self.following = false;
        } else {
            self.following = true;
            self.unread_count = 0;
        }
    }

    /// Explicitly jumps to the bottom, re-enabling tail-following and clearing unread count.
    pub fn jump_to_bottom(&mut self) {
        self.following = true;
        self.unread_count = 0;
        self.scroll_offset = Self::max_scroll(self.len, self.visible_rows);
    }
}

fn clip_text_px<'a>(font: &dyn TextFont, s: &'a str, max_px: i32) -> &'a str {
    if max_px <= 0 {
        return "";
    }
    let mut w = 0i32;
    for (byte_idx, ch) in s.char_indices() {
        let adv = font.char_advance(ch);
        if w + adv > max_px {
            return &s[..byte_idx];
        }
        w += adv;
    }
    s
}

/// Integer-clock phase scheduler for discrete [`Ui::spinner`] indicators.
///
/// Computes the next visible phase transition timestamp from the phase count
/// and cycle period so a main loop can coalesce wakeups instead of redrawing
/// identical frames at the display refresh rate.
///
/// Uses an integer monotonic millisecond clock, never catches up missed steps
/// when resuming from occlusion or a late wakeup, and allows immediate
/// completion without waiting for the next scheduled phase transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpinnerClock {
    phases: u32,
    period_ms: u32,
    epoch_ms: u64,
    last_phase: Option<u32>,
    visible: bool,
    active: bool,
}

impl SpinnerClock {
    /// Default phase count matching [`Ui::spinner`] (8 dots).
    pub const DEFAULT_PHASES: u32 = 8;

    /// Creates a new scheduler with `phases` discrete steps per `period_ms`
    /// millisecond cycle. `phases` and `period_ms` are clamped to at least 1.
    #[inline]
    pub const fn new(phases: u32, period_ms: u32) -> Self {
        Self {
            phases: if phases == 0 { 1 } else { phases },
            period_ms: if period_ms == 0 { 1 } else { period_ms },
            epoch_ms: 0,
            last_phase: None,
            visible: true,
            active: true,
        }
    }

    /// Creates a scheduler configured for `steps_per_sec` discrete transitions
    /// per second across `phases` steps (e.g. `8` phases, `8` steps/s => 1000 ms period).
    #[inline]
    pub const fn from_steps_per_sec(phases: u32, steps_per_sec: u32) -> Self {
        let p = if phases == 0 { 1 } else { phases };
        let sps = if steps_per_sec == 0 { 1 } else { steps_per_sec };
        let period_ms = ((p as u64).saturating_mul(1000) / (sps as u64)) as u32;
        Self::new(p, if period_ms == 0 { 1 } else { period_ms })
    }

    /// Resets the clock epoch to `now_ms`, clears the last rendered phase, and
    /// marks the spinner active.
    #[inline]
    pub fn reset(&mut self, now_ms: u64) {
        self.epoch_ms = now_ms;
        self.last_phase = None;
        self.active = true;
    }

    /// Updates visibility. When hidden, no wakeups are scheduled. When
    /// becoming visible again, the epoch re-anchors to `now_ms` so missed
    /// phases are never replayed.
    #[inline]
    pub fn set_visible(&mut self, visible: bool, now_ms: u64) {
        if visible && !self.visible {
            self.epoch_ms = now_ms;
            self.last_phase = None;
        }
        self.visible = visible;
    }

    /// Marks the spinner as completed/stopped so the caller can redraw
    /// immediately without waiting for the next phase wakeup.
    #[inline]
    pub fn complete(&mut self) {
        self.active = false;
    }

    /// Returns whether the spinner is still active (not completed).
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Returns the number of discrete phases per cycle.
    #[inline]
    pub const fn phases(&self) -> u32 {
        self.phases
    }

    /// Returns the full cycle period in milliseconds.
    #[inline]
    pub const fn period_ms(&self) -> u32 {
        self.period_ms
    }

    /// Returns the monotonic step index at `now_ms`.
    #[inline]
    pub fn step_at(&self, now_ms: u64) -> u64 {
        let elapsed = now_ms.saturating_sub(self.epoch_ms);
        elapsed.saturating_mul(self.phases as u64) / (self.period_ms as u64)
    }

    /// Returns the discrete phase (`0..phases`) at `now_ms`.
    #[inline]
    pub fn phase_at(&self, now_ms: u64) -> u32 {
        (self.step_at(now_ms) % (self.phases as u64)) as u32
    }

    /// Returns the next monotonic timestamp (ms) when the phase will change,
    /// or `None` when hidden or completed.
    #[inline]
    pub fn next_wake_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.active || !self.visible {
            return None;
        }
        let next_step = self.step_at(now_ms).saturating_add(1);
        let num = next_step.saturating_mul(self.period_ms as u64);
        let den = self.phases as u64;
        // Ceiling division so we never wake strictly before the phase changes.
        let offset = num.saturating_add(den - 1) / den;
        Some(self.epoch_ms.saturating_add(offset))
    }

    /// Polls at `now_ms`. Returns `(phase, changed, next_wake_ms)`.
    ///
    /// `changed` is `true` only on the first visible poll or when the discrete
    /// phase actually changes, avoiding redundant screen writes.
    #[inline]
    pub fn poll(&mut self, now_ms: u64) -> (u32, bool, Option<u64>) {
        let phase = self.phase_at(now_ms);
        if !self.active || !self.visible {
            return (phase, false, None);
        }
        let changed = self.last_phase != Some(phase);
        if changed {
            self.last_phase = Some(phase);
        }
        (phase, changed, self.next_wake_ms(now_ms))
    }
}

/// A projected slider reference tick mark mapped to a pixel column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliderTickMark {
    /// Logical value represented by this tick.
    pub value: i32,
    /// Projected horizontal pixel coordinate along the slider track.
    pub x: i32,
}

/// Projects slider tick values onto track pixel columns with zero heap allocation.
///
/// - Steps from `range.start()` by `step.max(1)`.
/// - Always includes `range.end()` even when `(max - min) % step != 0`
///   (e.g., `0..=10` with step `3` emits `0, 3, 6, 9, 10`).
/// - Merges ticks that land on the same pixel column `x`, keeping the later value
///   so the upper endpoint `max` is preserved when dense ticks collide at the edge.
///
/// Returns the number of marks written into `out`.
pub fn project_slider_ticks(
    range: RangeInclusive<i32>,
    step: i32,
    track_x0: i32,
    track_w: i32,
    out: &mut [SliderTickMark],
) -> usize {
    if out.is_empty() {
        return 0;
    }
    let min = *range.start();
    let max = (*range.end()).max(min + 1);
    let span = (max - min) as i64;
    let width = track_w.max(1) as i64;
    let step = step.max(1) as i64;

    let mut count = 0usize;
    let mut push = |value: i32| {
        let rel = (((value - min) as i64) * width + span / 2) / span;
        let x = track_x0 + rel.clamp(0, width) as i32;
        if count > 0 && out[count - 1].x == x {
            out[count - 1].value = value;
        } else if count < out.len() {
            out[count] = SliderTickMark { value, x };
            count += 1;
        }
    };

    let mut cur = min as i64;
    let max64 = max as i64;
    while cur < max64 {
        push(cur as i32);
        cur += step;
    }
    push(max);
    count
}

/// Computes a clamped bounding rectangle for the single active slider endpoint tip.
///
/// Centers horizontally on `anchor_x` and clamps inside `bounds` so edge thumbs
/// never clip off the left or right boundary.
pub fn place_slider_tip(anchor_x: i32, bounds: IRect, tip_w: i32, tip_h: i32, y: i32) -> IRect {
    let w = tip_w.max(1).min(bounds.width().max(1));
    let h = tip_h.max(1);
    let max_x0 = (bounds.x1 - w).max(bounds.x0);
    let x0 = (anchor_x - w / 2).clamp(bounds.x0, max_x0);
    IRect::new(x0, y, w, h)
}

/// Formats an `i32` slider value into a stack buffer with zero heap allocation.
pub fn format_slider_value(value: i32, buf: &mut [u8; 12]) -> &str {
    let neg = value < 0;
    let mut n = value.unsigned_abs();
    let mut i = buf.len();
    if n == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while n > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    if neg {
        i -= 1;
        buf[i] = b'-';
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("0")
}

#[cfg(test)]
mod slider_tick_tests {
    use super::*;

    #[test]
    fn ticks_include_endpoint_when_step_does_not_divide_span() {
        let mut ticks = [SliderTickMark { value: 0, x: 0 }; 16];
        let count = project_slider_ticks(0..=10, 3, 10, 100, &mut ticks);
        assert_eq!(count, 5);
        assert_eq!(ticks[0].value, 0);
        assert_eq!(ticks[1].value, 3);
        assert_eq!(ticks[2].value, 6);
        assert_eq!(ticks[3].value, 9);
        assert_eq!(ticks[4].value, 10);
        assert_eq!(ticks[0].x, 10);
        assert_eq!(ticks[4].x, 110);
    }

    #[test]
    fn dense_ticks_merge_same_column_and_preserve_max() {
        let mut ticks = [SliderTickMark { value: 0, x: 0 }; 16];
        let count = project_slider_ticks(0..=10, 1, 0, 4, &mut ticks);
        assert!(count <= 5);
        assert_eq!(ticks[count - 1].value, 10);
        for pair in ticks[..count].windows(2) {
            assert!(pair[0].x < pair[1].x, "columns must be strictly increasing");
        }
    }
}

#[cfg(test)]
mod number_input_draft_tests {
    use super::{NumberInputDraft, NumberValidationError};

    fn type_str<const N: usize>(draft: &mut NumberInputDraft<N>, s: &str) {
        for ch in s.chars() {
            assert!(draft.push_char(ch), "expected '{ch}' to be accepted");
        }
    }
}

#[cfg(test)]
mod slider_tip_tests {
    use super::*;

    #[test]
    fn tip_clamps_to_left_and_right_bounds() {
        let bounds = IRect::new(10, 0, 100, 15);
        let left = place_slider_tip(10, bounds, 20, 8, 0);
        assert_eq!(left.x0, 10);
        assert_eq!(left.width(), 20);

        let right = place_slider_tip(110, bounds, 20, 8, 0);
        assert_eq!(right.x1, 110);
        assert_eq!(right.x0, 90);
    }

    #[test]
    fn format_slider_value_handles_extremes() {
        let mut buf = [0u8; 12];
        assert_eq!(format_slider_value(0, &mut buf), "0");
        assert_eq!(format_slider_value(10, &mut buf), "10");
        assert_eq!(format_slider_value(-42, &mut buf), "-42");
        assert_eq!(format_slider_value(i32::MIN, &mut buf), "-2147483648");
    }
}

/// Layout mode for a scroll container's scrollbar slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScrollbarMode {
    /// Draws over the content edge; reserves `0` px in layout so fading never re-wraps text.
    #[default]
    Overlay,
    /// Reserves a stable gutter of [`ScrollbarSpec::gutter_width`] px regardless of visibility.
    Reserved,
}

/// Geometry and timing parameters for a scrollbar, separating visual, hit, and reserved widths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbarSpec {
    /// Visual bar thickness in pixels.
    pub bar_width: i32,
    /// Pointer interaction/grab width in pixels.
    pub hit_width: i32,
    /// Stable layout width reserved when [`ScrollbarMode::Reserved`] is active.
    pub gutter_width: i32,
    /// Minimum thumb length in pixels for very long content.
    pub min_thumb: i32,
    /// Time in milliseconds to keep the bar visible after activity stops.
    pub hide_delay_ms: u32,
    /// Overlay vs. reserved gutter mode.
    pub mode: ScrollbarMode,
}

impl Default for ScrollbarSpec {
    fn default() -> Self {
        Self {
            bar_width: 4,
            hit_width: 10,
            gutter_width: 10,
            min_thumb: 12,
            hide_delay_ms: 600,
            mode: ScrollbarMode::Overlay,
        }
    }
}

/// Computed thumb geometry and visibility state for an overflowing scroll container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbarMetrics {
    pub viewport_px: i32,
    pub content_px: i32,
    pub max_offset: i32,
    pub offset_px: i32,
    pub thumb_pos: i32,
    pub thumb_len: i32,
    pub visible: bool,
    pub needs_wake: bool,
}

/// Tracks scroll offset, auto-hide deadline, and wake state with zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ScrollbarState {
    pub offset_px: i32,
    pub visible: bool,
    pub last_activity_ms: u32,
    pub needs_wake: bool,
}

impl ScrollbarState {
    /// Returns the stable content width for a viewport width under `spec`.
    /// Neither mode depends on scrollbar visibility or overflow, preventing text re-wrapping.
    #[must_use]
    pub const fn content_width(viewport_width: i32, spec: ScrollbarSpec) -> i32 {
        match spec.mode {
            ScrollbarMode::Overlay => viewport_width,
            ScrollbarMode::Reserved => {
                let gutter = if spec.gutter_width > 0 {
                    spec.gutter_width
                } else {
                    0
                };
                let w = viewport_width - gutter;
                if w > 0 { w } else { 0 }
            }
        }
    }

    /// Updates visibility, clamped offset, and thumb metrics for the current frame.
    ///
    /// Returns `None` when content fits within the viewport (`content_px <= viewport_px`),
    /// resetting `offset_px` to `0` and clearing any pending hide wake-up.
    pub fn update(
        &mut self,
        viewport_px: i32,
        content_px: i32,
        activity: bool,
        now_ms: u32,
        spec: ScrollbarSpec,
    ) -> Option<ScrollbarMetrics> {
        let track_len = viewport_px.max(0);
        let max_offset = (content_px - track_len).max(0);
        if max_offset == 0 {
            self.offset_px = 0;
            self.visible = false;
            self.needs_wake = false;
            return None;
        }

        self.offset_px = self.offset_px.clamp(0, max_offset);
        if activity {
            self.last_activity_ms = now_ms;
            self.visible = true;
            self.needs_wake = spec.hide_delay_ms > 0;
        } else if self.visible {
            let elapsed = now_ms.wrapping_sub(self.last_activity_ms);
            if elapsed >= spec.hide_delay_ms {
                self.visible = false;
                self.needs_wake = false;
            } else {
                self.needs_wake = true;
            }
        } else {
            self.needs_wake = false;
        }

        let min_thumb = spec.min_thumb.max(1).min(track_len);
        let proportional = ((track_len as i64) * (track_len as i64) / (content_px.max(1) as i64))
            as i32;
        let thumb_len = proportional.clamp(min_thumb, track_len);
        let travel = (track_len - thumb_len).max(0);
        let thumb_pos = if travel == 0 {
            0
        } else {
            ((self.offset_px as i64) * (travel as i64) / (max_offset as i64)) as i32
        };

        Some(ScrollbarMetrics {
            viewport_px: track_len,
            content_px,
            max_offset,
            offset_px: self.offset_px,
            thumb_pos: thumb_pos.clamp(0, travel),
            thumb_len,
            visible: self.visible,
            needs_wake: self.needs_wake,
        })
    }

    /// Remaining milliseconds until the scrollbar auto-hides, or `None` if no wake is needed.
    #[must_use]
    pub const fn next_wake_ms(&self, now_ms: u32, spec: ScrollbarSpec) -> Option<u32> {
        if self.needs_wake && self.visible {
            let elapsed = now_ms.wrapping_sub(self.last_activity_ms);
            Some(spec.hide_delay_ms.saturating_sub(elapsed))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod scrollbar_tests {
    use super::*;

    #[test]
    fn exact_fit_resets_offset_and_cancels_wake() {
        let spec = ScrollbarSpec::default();
        let mut state = ScrollbarState {
            offset_px: 42,
            visible: true,
            last_activity_ms: 100,
            needs_wake: true,
        };
        assert_eq!(state.update(120, 120, true, 150, spec), None);
        assert_eq!(state.offset_px, 0);
        assert!(!state.visible);
        assert!(!state.needs_wake);
        assert_eq!(state.next_wake_ms(150, spec), None);
    }

    #[test]
    fn one_pixel_overflow_shows_scrollbar_within_track() {
        let spec = ScrollbarSpec::default();
        let mut state = ScrollbarState::default();
        let m = state.update(100, 101, true, 0, spec).expect("overflows by 1 px");
        assert_eq!(m.max_offset, 1);
        assert!(m.visible);
        assert!(m.needs_wake);
        assert_eq!(m.thumb_pos + m.thumb_len, 100 - (100 - m.thumb_len));
        assert!(m.thumb_len >= spec.min_thumb && m.thumb_len <= 100);
        assert_eq!(state.next_wake_ms(200, spec), Some(400));
    }

    #[test]
    fn long_content_clamps_thumb_to_min_thumb() {
        let spec = ScrollbarSpec {
            min_thumb: 14,
            ..ScrollbarSpec::default()
        };
        let mut state = ScrollbarState {
            offset_px: 5000,
            ..ScrollbarState::default()
        };
        let m = state.update(100, 10_000, true, 10, spec).expect("long content");
        assert_eq!(m.thumb_len, 14);
        assert_eq!(m.offset_px, 5000);
        assert!(m.thumb_pos >= 0 && m.thumb_pos + m.thumb_len <= 100);
    }

    #[test]
    fn content_width_is_stable_across_visibility_and_modes() {
        let overlay = ScrollbarSpec {
            mode: ScrollbarMode::Overlay,
            gutter_width: 10,
            ..ScrollbarSpec::default()
        };
        let reserved = ScrollbarSpec {
            mode: ScrollbarMode::Reserved,
            gutter_width: 10,
            ..ScrollbarSpec::default()
        };
        assert_eq!(ScrollbarState::content_width(128, overlay), 128);
        assert_eq!(ScrollbarState::content_width(128, reserved), 118);

        let mut state = ScrollbarState::default();
        let _ = state.update(100, 200, true, 0, reserved);
        assert!(state.visible);
        let w_visible = ScrollbarState::content_width(128, reserved);
        let _ = state.update(100, 200, false, reserved.hide_delay_ms, reserved);
        assert!(!state.visible);
        assert!(!state.needs_wake);
        let w_hidden = ScrollbarState::content_width(128, reserved);
        assert_eq!(w_visible, w_hidden);
    }
}

/// Computes `(tab_width, clamped_scroll_x, overflowing)` for a tab bar viewport.
///
/// When `min_tab_width <= 0` or all tabs fit at least `min_tab_width` pixels wide inside `width`,
/// returns the equal-share width with `scroll_x = 0` and `overflowing = false`.
pub(crate) fn compute_tab_layout(
    count: usize,
    selected: usize,
    scroll_x: i32,
    min_tab_width: i32,
    width: i32,
) -> (i32, i32, bool) {
    if count == 0 || width <= 0 {
        return (0, 0, false);
    }
    let equal_w = width / (count as i32);
    if min_tab_width <= 0 || equal_w >= min_tab_width {
        return (equal_w, 0, false);
    }
    let tab_w = min_tab_width;
    let total_w = tab_w.saturating_mul(count as i32);
    let max_scroll = (total_w - width).max(0);
    let sel = selected.min(count - 1);
    let mut sx = scroll_x.clamp(0, max_scroll);
    let sel_x0 = (sel as i32).saturating_mul(tab_w);
    let sel_x1 = sel_x0.saturating_add(tab_w);
    if sel_x0 < sx {
        sx = sel_x0;
    } else if sel_x1 > sx.saturating_add(width) {
        sx = sel_x1 - width;
    }
    (tab_w, sx.clamp(0, max_scroll), true)
}

#[cfg(test)]
mod tabs_layout_tests {
    use super::compute_tab_layout;

    #[test]
    fn keeps_legacy_layout_when_tabs_fit() {
        assert_eq!(compute_tab_layout(3, 1, 20, 40, 120), (40, 0, false));
        assert_eq!(compute_tab_layout(2, 0, 50, 40, 120), (60, 0, false));
        assert_eq!(compute_tab_layout(5, 2, 10, 0, 120), (24, 0, false));
    }

    #[test]
    fn enforces_min_width_and_keeps_active_tab_visible() {
        // 5 tabs * 40px = 200px in a 128px viewport -> max_scroll = 72
        assert_eq!(compute_tab_layout(5, 0, 0, 40, 128), (40, 0, true));
        // Selecting last tab scrolls to reveal [160, 200] -> scroll_x = 72
        assert_eq!(compute_tab_layout(5, 4, 0, 40, 128), (40, 72, true));
        // Scrolling right while tab 0 is active pulls scroll_x back to keep tab 0 visible
        assert_eq!(compute_tab_layout(5, 0, 72, 40, 128), (40, 0, true));
        // Dynamic tab deletion: selected=4 with count=3 clamps to idx 2 ([80, 120])
        assert_eq!(compute_tab_layout(3, 4, 0, 48, 100), (48, 44, true));
        // Empty or zero-width viewport is safe
        assert_eq!(compute_tab_layout(0, 0, 10, 40, 128), (0, 0, false));
        assert_eq!(compute_tab_layout(3, 1, 10, 40, 0), (0, 0, false));
    }
}

/// Result of a side-effect-free dry layout measurement (inspired by Flutter's `getDryLayout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DrySize {
    /// Exact `(width, height)` in physical pixels under the supplied constraints.
    Exact(i32, i32),
    /// Size cannot be estimated without dynamic layout or runtime state.
    #[default]
    Unknown,
}

impl DrySize {
    /// Returns `Some((width, height))` when exact dimensions are known.
    #[inline]
    pub const fn size(self) -> Option<(i32, i32)> {
        match self {
            Self::Exact(w, h) => Some((w, h)),
            Self::Unknown => None,
        }
    }

    /// Returns `true` when exact dimensions are known.
    #[inline]
    pub const fn is_known(self) -> bool {
        matches!(self, Self::Exact(_, _))
    }
}

/// Side-effect-free widget specification for dry layout queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasureSpec<'a> {
    Heading(&'a str),
    Label(&'a str),
    LabelWith(&'a str, Style),
    Paragraph { text: &'a str, max_width: Option<i32> },
    Badge(&'a str),
    Avatar,
    Button { text: &'a str, style: Style },
    Switch(&'a str),
    Checkbox(&'a str),
    Divider,
    Unknown,
}

/// Computes the dry layout size of `spec` using `font` within `max_width` pixels.
///
/// This function is completely pure: it never draws, consumes input, advances animations,
/// or modifies focus state.
pub fn measure_with_font(
    font: &'static dyn TextFont,
    spec: MeasureSpec<'_>,
    max_width: i32,
) -> DrySize {
    match spec {
        MeasureSpec::Heading(text) => {
            let (tw, th) = font.measure_line(text);
            DrySize::Exact(tw, th + 3)
        }
        MeasureSpec::Label(text) => {
            let (tw, th) = font.measure_line(text);
            DrySize::Exact(tw, th)
        }
        MeasureSpec::LabelWith(text, style) => {
            let (tw, th) = font.measure_line(text);
            let w = style.width.unwrap_or(tw + style.pad_x * 2);
            let h = style.height.unwrap_or(th + style.pad_y * 2);
            DrySize::Exact(w, h)
        }
        MeasureSpec::Paragraph {
            text,
            max_width: p_max,
        } => {
            let avail_w = p_max.unwrap_or(max_width).max(12);
            let (_, total_h) = measure_text_wrapped(font, text, avail_w);
            DrySize::Exact(avail_w, total_h)
        }
        MeasureSpec::Badge(text) => {
            let (tw, th) = font.measure_line(text);
            DrySize::Exact(tw + 8, th + 4)
        }
        MeasureSpec::Avatar => {
            let fh = font.line_height();
            let h = (fh + 6).max(13);
            let w = (h + 3).max(16);
            DrySize::Exact(w, h)
        }
        MeasureSpec::Button { text, style } => {
            let (tw, th) = font.measure_line(text);
            let pad_x = if style.pad_x == 0 { 4 } else { style.pad_x };
            let pad_y = if style.pad_y == 0 { 2 } else { style.pad_y };
            let w = style.width.unwrap_or(tw + pad_x * 2);
            let h = style.height.unwrap_or(th + pad_y * 2);
            DrySize::Exact(w, h)
        }
        MeasureSpec::Switch(label) => {
            let (tw, th) = font.measure_line(label);
            let sw_w = 18;
            let sw_h = 9;
            let gap = if label.is_empty() { 0 } else { 4 };
            DrySize::Exact(sw_w + gap + tw + 4, sw_h.max(th) + 2)
        }
        MeasureSpec::Checkbox(label) => {
            let (tw, th) = font.measure_line(label);
            let box_size = 9;
            let gap = if label.is_empty() { 0 } else { 4 };
            DrySize::Exact(box_size + gap + tw + 4, box_size.max(th) + 2)
        }
        MeasureSpec::Divider => DrySize::Exact(max_width.max(0), 1),
        MeasureSpec::Unknown => DrySize::Unknown,
    }
}

impl<'a, C: Canvas + ?Sized> Ui<'a, C> {
    /// Performs a side-effect-free dry layout query for `spec` within `max_width`.
    ///
    /// Does not draw to the canvas, consume input, advance animations, or alter focus state.
    pub fn measure(&self, spec: MeasureSpec<'_>, max_width: Option<i32>) -> DrySize {
        let width = max_width.unwrap_or_else(|| self.available_rect().width());
        measure_with_font(self.font, spec, width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Mono1;
    use crate::surface::StripBuffer;

    #[test]
    fn tristate_aggregation_covers_all_cases() {
        // Empty group
        assert_eq!(CheckState::from_items(&[]), CheckState::Unchecked);
        assert_eq!(
            CheckState::from_items_with_disabled(&[], true),
            CheckState::Unchecked
        );

        // All unchecked / all checked / partial
        let none = [CheckItem::new(false, false), CheckItem::new(false, false)];
        assert_eq!(CheckState::from_items(&none), CheckState::Unchecked);

        let all = [CheckItem::new(true, false), CheckItem::new(true, false)];
        assert_eq!(CheckState::from_items(&all), CheckState::Checked);

        let partial = [CheckItem::new(true, false), CheckItem::new(false, false)];
        assert_eq!(CheckState::from_items(&partial), CheckState::Mixed);

        // Dynamic disabling: ignored by default, included when requested
        let mut items = [
            CheckItem::new(true, false),
            CheckItem::new(false, true),
        ];
        assert_eq!(CheckState::from_items(&items), CheckState::Checked);
        assert_eq!(
            CheckState::from_items_with_disabled(&items, true),
            CheckState::Mixed
        );

        // Re-enabling the unchecked item dynamically flips parent back to Mixed
        items[1].disabled = false;
        assert_eq!(CheckState::from_items(&items), CheckState::Mixed);

        // Disabling all items yields Unchecked when disabled items are ignored
        items[0].disabled = true;
        items[1].disabled = true;
        assert_eq!(CheckState::from_items(&items), CheckState::Unchecked);
        assert_eq!(
            CheckState::from_items_with_disabled(&items, true),
            CheckState::Mixed
        );
    }

    #[test]
    fn tristate_confirm_and_bulk_intent() {
        assert!(CheckState::Unchecked.next_on_confirm());
        assert!(CheckState::Mixed.next_on_confirm());
        assert!(!CheckState::Checked.next_on_confirm());

        let mut items = [
            CheckItem::new(true, false),
            CheckItem::new(false, false),
            CheckItem::new(false, true),
        ];
        let mut parent = CheckState::from_items(&items);
        assert_eq!(parent, CheckState::Mixed);

        let screen = IRect::new(0, 0, 64, 16);
        let mut buf = [Mono1(false); 64 * 16];
        let mut strip = StripBuffer::new(screen, &mut buf).unwrap();
        let input = Input {
            confirm: true,
            ..Input::default()
        };
        let mut ui = Ui::new(&mut strip, screen, Theme::MONO, input);
        let (resp, intent) = ui.checkbox_tristate("All", &mut parent);

        assert!(resp.clicked && resp.changed);
        assert_eq!(intent, Some(true));
        assert_eq!(parent, CheckState::Checked);

        let changed = CheckState::apply_bulk(&mut items, intent.unwrap());
        assert_eq!(changed, 1);
        assert!(items[0].checked && items[1].checked);
        assert!(!items[2].checked); // disabled item untouched
        assert_eq!(CheckState::from_items(&items), CheckState::Checked);
    }

    #[test]
    fn tristate_mono_renders_distinct_glyphs() {
        let render = |mut state: CheckState| -> u32 {
            let screen = IRect::new(0, 0, 32, 16);
            let mut buf = [Mono1(false); 32 * 16];
            let mut strip = StripBuffer::new(screen, &mut buf).unwrap();
            let mut ui = Ui::new(&mut strip, screen, Theme::MONO, Input::default());
            let _ = ui.checkbox_tristate("", &mut state);
            // First focusable widget is focused under Theme::MONO (white bg, black ink).
            buf.iter().filter(|px| !px.0).count() as u32
        };

        let unchecked_px = render(CheckState::Unchecked);
        let mixed_px = render(CheckState::Mixed);
        let checked_px = render(CheckState::Checked);

        assert!(unchecked_px > 0);
        assert!(mixed_px > unchecked_px);
        assert!(checked_px > mixed_px);
    }
}

/// Ordered input operation for [`SelectMenuState::apply_ops`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMenuOp {
    /// Moves the highlight by `delta` enabled items (negative = up, positive = down).
    Move(isize),
    /// Confirms the currently highlighted item if it still exists and is enabled.
    Confirm,
    /// Closes the menu without changing the selected value.
    Close,
}

/// Result of confirming or closing a [`SelectMenuState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMenuOutcome {
    /// Menu stayed open or closed without committing a new selection.
    None,
    /// Highlight was missing, filtered out, or disabled; confirm was ignored.
    Ignored,
    /// Valid confirmation committed the given stable item key.
    Confirmed(u32),
    /// Menu was explicitly closed without changing the selected value.
    Closed,
}

/// Zero-heap state machine for long virtualized select menus with a finite viewport,
/// independent highlight key, disabled-item skipping, and filter-safe confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectMenuState {
    open: bool,
    visible_rows: usize,
    scroll_top: usize,
    selected: Option<u32>,
    highlighted: Option<u32>,
}

impl SelectMenuState {
    /// Creates a closed select menu with the given viewport row count (minimum 1).
    pub const fn new(visible_rows: usize, selected: Option<u32>) -> Self {
        Self {
            open: false,
            visible_rows: if visible_rows == 0 { 1 } else { visible_rows },
            scroll_top: 0,
            selected,
            highlighted: None,
        }
    }

    /// Returns whether the popup menu is currently open.
    #[inline]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the committed display value key (only updated on valid confirm).
    #[inline]
    pub const fn selected(&self) -> Option<u32> {
        self.selected
    }

    /// Returns the currently highlighted item key, independent of `selected`.
    #[inline]
    pub const fn highlighted(&self) -> Option<u32> {
        self.highlighted
    }

    /// Returns the first visible row index in the finite viewport.
    #[inline]
    pub const fn scroll_top(&self) -> usize {
        self.scroll_top
    }

    /// Returns the row count visible in the finite viewport.
    #[inline]
    pub const fn visible_rows(&self) -> usize {
        self.visible_rows
    }

    /// Returns the clamped on-demand row range to fetch and render for `total_count` items.
    #[inline]
    pub fn visible_range(&self, total_count: usize) -> core::ops::Range<usize> {
        let max_top = total_count.saturating_sub(self.visible_rows);
        let start = self.scroll_top.min(max_top);
        let end = start.saturating_add(self.visible_rows).min(total_count);
        start..end
    }

    /// Opens the menu at the current `selected` item, scrolling the viewport to show it.
    ///
    /// If `selected` is absent or disabled in the current list, `highlighted` stays `None`
    /// so a stray confirm cannot accidentally commit a substitute item.
    pub fn open<K, E>(&mut self, total_count: usize, key_at: K, is_enabled: E)
    where
        K: Fn(usize) -> u32,
        E: Fn(usize) -> bool,
    {
        self.open = true;
        self.highlighted = None;
        if let Some(sel) = self.selected
            && let Some(idx) = find_key(total_count, &key_at, sel)
        {
            self.ensure_visible(idx, total_count);
            if is_enabled(idx) {
                self.highlighted = Some(sel);
            }
            return;
        }
        self.clamp_scroll(total_count);
    }

    /// Closes the menu without altering `selected`.
    pub fn close(&mut self) {
        self.open = false;
        self.highlighted = None;
    }

    /// Re-validates `highlighted` after the backing list is filtered or reordered.
    ///
    /// If the highlighted key disappeared or became disabled, it is cleared instead of
    /// silently transferring to the replacement item occupying the same row index.
    pub fn sync_after_filter<K, E>(&mut self, total_count: usize, key_at: K, is_enabled: E)
    where
        K: Fn(usize) -> u32,
        E: Fn(usize) -> bool,
    {
        if let Some(hl) = self.highlighted {
            match find_key(total_count, &key_at, hl) {
                Some(idx) if is_enabled(idx) => {
                    self.ensure_visible(idx, total_count);
                }
                _ => {
                    self.highlighted = None;
                    self.clamp_scroll(total_count);
                }
            }
        } else {
            self.clamp_scroll(total_count);
        }
    }

    /// Moves the highlight by `delta` enabled items, skipping disabled rows across viewports.
    /// Returns `true` if `highlighted` changed.
    pub fn move_highlight<K, E>(
        &mut self,
        delta: isize,
        total_count: usize,
        key_at: K,
        is_enabled: E,
    ) -> bool
    where
        K: Fn(usize) -> u32,
        E: Fn(usize) -> bool,
    {
        if !self.open || total_count == 0 || delta == 0 {
            return false;
        }
        let forward = delta > 0;
        let steps = delta.unsigned_abs();
        let start_idx = self
            .highlighted
            .and_then(|k| find_key(total_count, &key_at, k));

        let mut cur = match start_idx {
            Some(idx) => idx,
            None => {
                // Start from the first/last enabled item when nothing is highlighted.
                let found = if forward {
                    (0..total_count).find(|&i| is_enabled(i))
                } else {
                    (0..total_count).rev().find(|&i| is_enabled(i))
                };
                match found {
                    Some(idx) => {
                        let key = key_at(idx);
                        let changed = self.highlighted != Some(key);
                        self.highlighted = Some(key);
                        self.ensure_visible(idx, total_count);
                        return changed;
                    }
                    None => return false,
                }
            }
        };

        let mut moved = false;
        for _ in 0..steps {
            let next = if forward {
                ((cur + 1)..total_count).find(|&i| is_enabled(i))
            } else {
                (0..cur).rev().find(|&i| is_enabled(i))
            };
            match next {
                Some(idx) => {
                    cur = idx;
                    moved = true;
                }
                None => break,
            }
        }

        if moved {
            self.highlighted = Some(key_at(cur));
            self.ensure_visible(cur, total_count);
        }
        moved
    }

    /// Confirms the currently highlighted item if the menu is open and the item is valid and enabled.
    pub fn confirm<K, E>(
        &mut self,
        total_count: usize,
        key_at: K,
        is_enabled: E,
    ) -> SelectMenuOutcome
    where
        K: Fn(usize) -> u32,
        E: Fn(usize) -> bool,
    {
        if !self.open {
            return SelectMenuOutcome::Ignored;
        }
        let Some(hl) = self.highlighted else {
            return SelectMenuOutcome::Ignored;
        };
        let Some(idx) = find_key(total_count, &key_at, hl) else {
            self.highlighted = None;
            return SelectMenuOutcome::Ignored;
        };
        if !is_enabled(idx) {
            self.highlighted = None;
            return SelectMenuOutcome::Ignored;
        }
        self.selected = Some(hl);
        self.open = false;
        self.highlighted = None;
        SelectMenuOutcome::Confirmed(hl)
    }

    /// Applies a sequence of same-frame operations strictly in order.
    /// Returns the last meaningful outcome (`Confirmed`, `Closed`, `Ignored`, or `None`).
    pub fn apply_ops<K, E>(
        &mut self,
        ops: &[SelectMenuOp],
        total_count: usize,
        key_at: K,
        is_enabled: E,
    ) -> SelectMenuOutcome
    where
        K: Fn(usize) -> u32,
        E: Fn(usize) -> bool,
    {
        let mut last = SelectMenuOutcome::None;
        for &op in ops {
            match op {
                SelectMenuOp::Move(delta) => {
                    self.move_highlight(delta, total_count, &key_at, &is_enabled);
                }
                SelectMenuOp::Confirm => {
                    last = self.confirm(total_count, &key_at, &is_enabled);
                }
                SelectMenuOp::Close => {
                    self.close();
                    last = SelectMenuOutcome::Closed;
                }
            }
        }
        last
    }

    fn clamp_scroll(&mut self, total_count: usize) {
        let max_top = total_count.saturating_sub(self.visible_rows);
        if self.scroll_top > max_top {
            self.scroll_top = max_top;
        }
    }

    fn ensure_visible(&mut self, idx: usize, total_count: usize) {
        if idx < self.scroll_top {
            self.scroll_top = idx;
        } else if idx >= self.scroll_top.saturating_add(self.visible_rows) {
            self.scroll_top = idx.saturating_add(1).saturating_sub(self.visible_rows);
        }
        self.clamp_scroll(total_count);
    }
}

fn find_key<K: Fn(usize) -> u32>(total_count: usize, key_at: &K, target: u32) -> Option<usize> {
    (0..total_count).find(|&i| key_at(i) == target)
}

#[cfg(test)]
mod select_menu_tests {
    use super::*;

    #[test]
    fn open_at_900_in_thousand_row_list_and_skip_disabled_across_screens() {
        let total = 1000usize;
        let key_at = |i: usize| i as u32;
        // Disable rows 901..=940 (40 rows, spanning multiple 8-row viewports).
        let is_enabled = |i: usize| !(901..=940).contains(&i);

        let mut menu = SelectMenuState::new(8, Some(900));
        menu.open(total, key_at, is_enabled);
        assert!(menu.is_open());
        assert_eq!(menu.highlighted(), Some(900));
        assert!(menu.visible_range(total).contains(&900));

        // Moving down skips all 40 disabled rows and lands on 941.
        assert!(menu.move_highlight(1, total, key_at, is_enabled));
        assert_eq!(menu.highlighted(), Some(941));
        assert_eq!(menu.selected(), Some(900));
        assert!(menu.visible_range(total).contains(&941));
    }

    #[test]
    fn all_disabled_list_never_highlights_or_commits() {
        let total = 100usize;
        let key_at = |i: usize| i as u32;
        let is_enabled = |_i: usize| false;

        let mut menu = SelectMenuState::new(8, Some(10));
        menu.open(total, key_at, is_enabled);
        assert_eq!(menu.highlighted(), None);
        assert!(!menu.move_highlight(1, total, key_at, is_enabled));
        assert_eq!(
            menu.confirm(total, key_at, is_enabled),
            SelectMenuOutcome::Ignored
        );
        assert_eq!(menu.selected(), Some(10));
    }

    #[test]
    fn filter_removing_highlighted_item_blocks_confirm_on_substitute() {
        let original = [10u32, 20, 30, 40];
        let mut menu = SelectMenuState::new(4, Some(10));
        menu.open(original.len(), |i| original[i], |_| true);
        assert!(menu.move_highlight(1, original.len(), |i| original[i], |_| true));
        assert_eq!(menu.highlighted(), Some(20));

        // Filter removes key 20; key 30 shifts into index 1.
        let filtered = [10u32, 30, 40];
        menu.sync_after_filter(filtered.len(), |i| filtered[i], |_| true);
        assert_eq!(menu.highlighted(), None);
        assert_eq!(
            menu.confirm(filtered.len(), |i| filtered[i], |_| true),
            SelectMenuOutcome::Ignored
        );
        assert_eq!(menu.selected(), Some(10));
    }

    #[test]
    fn same_frame_move_and_confirm_execute_strictly_in_order() {
        let items = [100u32, 101, 102, 103, 104];
        let is_enabled = |i: usize| i != 1; // 101 is disabled

        let mut menu = SelectMenuState::new(4, Some(100));
        menu.open(items.len(), |i| items[i], is_enabled);

        let outcome = menu.apply_ops(
            &[SelectMenuOp::Move(1), SelectMenuOp::Confirm],
            items.len(),
            |i| items[i],
            is_enabled,
        );
        assert_eq!(outcome, SelectMenuOutcome::Confirmed(102));
        assert_eq!(menu.selected(), Some(102));
        assert!(!menu.is_open());
    }
}

/// Row descriptor borrowed by [`TreeNav`] without copying the full tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TreeRow {
    /// Parent row index, or `None` for root rows.
    pub parent: Option<usize>,
    /// Depth level in the hierarchy (0 for root rows).
    pub depth: u16,
    /// Whether this row is a branch that can have children.
    pub has_children: bool,
    /// Whether this branch row is currently expanded.
    pub expanded: bool,
}

/// Error returned when a borrowed row table exceeds [`TreeNav`] limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TreeNavError {
    /// Row count exceeds the configured capacity limit.
    CapacityExceeded { len: usize, max: usize },
    /// Row ancestor chain exceeds the maximum supported depth or contains a cycle/bad parent.
    DepthExceeded { row: usize, max_depth: usize },
}

/// Keyboard navigation command handled by [`TreeNav`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TreeNavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
}

/// Action returned by [`TreeNav::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TreeNavAction {
    /// No state change.
    None,
    /// Focus moved to the given visible row index.
    Focus(usize),
    /// Caller should expand the given branch row index.
    Expand(usize),
    /// Caller should collapse the given branch row index.
    Collapse(usize),
}

/// Zero-heap keyboard controller for [`Ui::tree_item`].
///
/// Borrows the caller's `&[TreeRow]` table directly without allocating or
/// copying the tree, ensuring focus always stays on a visible row.
#[derive(Debug, Clone, Copy)]
pub struct TreeNav<'a> {
    rows: &'a [TreeRow],
    focus: usize,
    max_depth: usize,
}

impl<'a> TreeNav<'a> {
    /// Default maximum supported nesting depth.
    pub const DEFAULT_MAX_DEPTH: usize = 32;

    /// Extra memory overhead per row descriptor in bytes.
    pub const RECORD_BYTES: usize = core::mem::size_of::<TreeRow>();

    /// Creates a new controller borrowing `rows`, validating capacity and depth limits.
    pub fn new(
        rows: &'a [TreeRow],
        max_rows: usize,
        max_depth: usize,
    ) -> Result<Self, TreeNavError> {
        if rows.len() > max_rows {
            return Err(TreeNavError::CapacityExceeded {
                len: rows.len(),
                max: max_rows,
            });
        }
        for (idx, row) in rows.iter().enumerate() {
            let mut cur = row.parent;
            let mut depth = 0usize;
            while let Some(p) = cur {
                depth += 1;
                if depth > max_depth || p >= rows.len() {
                    return Err(TreeNavError::DepthExceeded {
                        row: idx,
                        max_depth,
                    });
                }
                cur = rows[p].parent;
            }
        }
        let mut nav = Self {
            rows,
            focus: 0,
            max_depth,
        };
        if let Some(first) = nav.first_visible() {
            nav.focus = first;
        }
        Ok(nav)
    }

    /// Returns the currently focused row index.
    #[inline]
    pub fn focus(&self) -> usize {
        self.focus
    }

    /// Returns the extra record size in bytes per row.
    #[inline]
    pub const fn extra_bytes_per_row() -> usize {
        Self::RECORD_BYTES
    }

    /// Returns `true` if `row` is in bounds and all of its ancestors are expanded.
    pub fn is_visible(&self, row: usize) -> bool {
        if row >= self.rows.len() {
            return false;
        }
        let mut cur = self.rows[row].parent;
        let mut steps = 0usize;
        while let Some(p) = cur {
            steps += 1;
            if steps > self.max_depth || p >= self.rows.len() || !self.rows[p].expanded {
                return false;
            }
            cur = self.rows[p].parent;
        }
        true
    }

    /// Moves focus to `row` if visible, or promotes it to the nearest visible ancestor.
    pub fn set_focus(&mut self, row: usize) -> usize {
        if self.rows.is_empty() {
            self.focus = 0;
            return 0;
        }
        let mut cur = row.min(self.rows.len() - 1);
        let mut steps = 0usize;
        while !self.is_visible(cur) && steps <= self.max_depth {
            if let Some(p) = self.rows[cur].parent {
                cur = p;
                steps += 1;
            } else {
                break;
            }
        }
        if !self.is_visible(cur) {
            cur = self.first_visible().unwrap_or(0);
        }
        self.focus = cur;
        cur
    }

    /// Returns the first visible row index, if any.
    pub fn first_visible(&self) -> Option<usize> {
        (0..self.rows.len()).find(|&i| self.is_visible(i))
    }

    /// Returns the last visible row index, if any.
    pub fn last_visible(&self) -> Option<usize> {
        (0..self.rows.len()).rev().find(|&i| self.is_visible(i))
    }

    /// Returns the next visible row index after `from`.
    pub fn next_visible(&self, from: usize) -> Option<usize> {
        let start = from.saturating_add(1);
        (start..self.rows.len()).find(|&i| self.is_visible(i))
    }

    /// Returns the previous visible row index before `from`.
    pub fn prev_visible(&self, from: usize) -> Option<usize> {
        (0..from.min(self.rows.len()))
            .rev()
            .find(|&i| self.is_visible(i))
    }

    /// Counts the total number of currently visible rows.
    pub fn visible_count(&self) -> usize {
        (0..self.rows.len()).filter(|&i| self.is_visible(i)).count()
    }

    /// Handles a keyboard navigation command on the currently focused row.
    pub fn handle_key(&mut self, key: TreeNavKey) -> TreeNavAction {
        if self.rows.is_empty() {
            return TreeNavAction::None;
        }
        if !self.is_visible(self.focus) {
            self.set_focus(self.focus);
        }
        match key {
            TreeNavKey::Up => {
                if let Some(prev) = self.prev_visible(self.focus) {
                    self.focus = prev;
                    TreeNavAction::Focus(prev)
                } else {
                    TreeNavAction::None
                }
            }
            TreeNavKey::Down => {
                if let Some(next) = self.next_visible(self.focus) {
                    self.focus = next;
                    TreeNavAction::Focus(next)
                } else {
                    TreeNavAction::None
                }
            }
            TreeNavKey::Home => {
                if let Some(first) = self.first_visible() {
                    self.focus = first;
                    TreeNavAction::Focus(first)
                } else {
                    TreeNavAction::None
                }
            }
            TreeNavKey::End => {
                if let Some(last) = self.last_visible() {
                    self.focus = last;
                    TreeNavAction::Focus(last)
                } else {
                    TreeNavAction::None
                }
            }
            TreeNavKey::Right => {
                let cur = self.rows[self.focus];
                if cur.has_children && !cur.expanded {
                    TreeNavAction::Expand(self.focus)
                } else if cur.has_children && cur.expanded {
                    if let Some(child) = ((self.focus + 1)..self.rows.len())
                        .find(|&i| self.rows[i].parent == Some(self.focus) && self.is_visible(i))
                    {
                        self.focus = child;
                        TreeNavAction::Focus(child)
                    } else {
                        TreeNavAction::None
                    }
                } else {
                    TreeNavAction::None
                }
            }
            TreeNavKey::Left => {
                let cur = self.rows[self.focus];
                if cur.has_children && cur.expanded {
                    TreeNavAction::Collapse(self.focus)
                } else if let Some(parent) = cur.parent {
                    self.focus = parent;
                    TreeNavAction::Focus(parent)
                } else {
                    TreeNavAction::None
                }
            }
        }
    }

    /// Ensures focus remains visible after collapsing an ancestor branch.
    pub fn on_branch_collapsed(&mut self, branch: usize) -> usize {
        if self.is_visible(self.focus) {
            return self.focus;
        }
        self.set_focus(branch)
    }
}

/// A single section in a grouped virtual list with a sticky/pushed header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ListSection<'a> {
    pub title: &'a str,
    pub items: &'a [&'a str],
}

/// Sticky header layout state and extra draw bounds for one frame of [`Ui::grouped_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StickyHeaderState {
    /// Index of the active (pinned or being pushed out) section.
    pub active_section: Option<usize>,
    /// Index of the next section immediately following `active_section` (if any).
    pub next_section: Option<usize>,
    /// Y offset of the active header relative to the list inner top (`<= 0` when pushed up).
    pub active_y_offset: i32,
    /// Y offset of the next header relative to the list inner top (when visible in viewport).
    pub next_y_offset: Option<i32>,
    /// Screen-space rectangle covered by the sticky/pushed header overlay.
    pub header_damage: IRect,
}

/// Computes the active pinned/pushed header and next header positions for a grouped list.
///
/// Only the current active header and the immediately following header are tracked.
pub fn compute_sticky_headers(
    sections: &[ListSection<'_>],
    scroll_px: i32,
    viewport_h: i32,
    header_h: i32,
    item_h: i32,
    content_inner: IRect,
) -> StickyHeaderState {
    if sections.is_empty() || viewport_h <= 0 || header_h <= 0 {
        return StickyHeaderState::default();
    }
    let scroll = scroll_px.max(0);
    let item_h = item_h.max(1);

    let mut sec_y = 0i32;
    let mut active_idx = sections.len() - 1;
    let mut active_next_y = None;

    for (idx, sec) in sections.iter().enumerate() {
        let sec_end = sec_y
            .saturating_add(header_h)
            .saturating_add((sec.items.len() as i32).saturating_mul(item_h));
        if scroll < sec_end {
            active_idx = idx;
            active_next_y = if idx + 1 < sections.len() {
                Some(sec_end)
            } else {
                None
            };
            break;
        }
        sec_y = sec_end;
    }

    let (next_section, active_y_offset, next_y_offset) = match active_next_y {
        Some(next_abs_y) => {
            let next_rel_y = next_abs_y - scroll;
            let push_offset = if next_rel_y < header_h {
                next_rel_y - header_h
            } else {
                0
            };
            let next_vis = (next_rel_y < viewport_h).then_some(next_rel_y);
            (Some(active_idx + 1), push_offset, next_vis)
        }
        None => (None, 0, None),
    };

    let active_rect = IRect::new(
        content_inner.x0,
        content_inner.y0 + active_y_offset,
        content_inner.width(),
        header_h,
    )
    .intersect(content_inner);

    let header_damage = if let Some(next_y_off) = next_y_offset {
        if next_y_off < header_h {
            let next_rect = IRect::new(
                content_inner.x0,
                content_inner.y0 + next_y_off,
                content_inner.width(),
                header_h,
            )
            .intersect(content_inner);
            active_rect.union(next_rect)
        } else {
            active_rect
        }
    } else {
        active_rect
    };

    StickyHeaderState {
        active_section: Some(active_idx),
        next_section,
        active_y_offset,
        next_y_offset,
        header_damage,
    }
}

#[cfg(test)]
mod description_list_tests {
    use super::*;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    #[test]
    fn description_list_horizontal_and_no_focus() {
        let mut pixels = [Rgb565::BLACK; 240 * 80];
        let screen = IRect::new(0, 0, 240, 80);
        let mut strip = StripBuffer::new(screen, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut strip, screen, Theme::DARK, Input::default());
        let opts = DescriptionListOptions::default();

        let items = [
            DescriptionItem::new("Name", "Arcraven Sensor Pro Max X1000"),
            DescriptionItem::new("SN", ""),
            DescriptionItem::new("FW", "v2.4.1\nbuild 2026-12-31"),
        ];

        let layout = ui.description_list(&items, opts);
        assert_eq!(layout.orientation, DescriptionOrientation::Horizontal);
        assert_eq!(layout.item_count, 3);
        assert!(layout.label_width > 0 && layout.label_width <= opts.max_label_width);
        assert_eq!(layout.label_width + opts.column_gap + layout.value_width, 240);
        assert!(layout.rect.height() > 0);
        assert_eq!(ui.focusable_count(), 0);
    }

    #[test]
    fn description_list_stacks_on_narrow_screen() {
        let mut pixels = [Rgb565::BLACK; 96 * 120];
        let screen = IRect::new(0, 0, 96, 120);
        let mut strip = StripBuffer::new(screen, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut strip, screen, Theme::DARK, Input::default());
        let opts = DescriptionListOptions {
            max_label_width: 60,
            min_value_width: 48,
            column_gap: 8,
            ..DescriptionListOptions::default()
        };

        let items = [
            DescriptionItem::new("Device Name", "LongSensorNode-A01"),
            DescriptionItem::new("Note", ""),
        ];

        let layout = ui.description_list(&items, opts);
        assert_eq!(layout.orientation, DescriptionOrientation::Stacked);
        assert_eq!(layout.label_width, 96);
        assert_eq!(layout.value_width, 96);
        assert!(layout.rect.height() > 0);
        assert_eq!(ui.focusable_count(), 0);
    }

    #[test]
    fn description_list_short_value_update_does_not_reflow_other_group() {
        let run = |val: &str| {
            let mut pixels = [Rgb565::BLACK; 200 * 120];
            let screen = IRect::new(0, 0, 200, 120);
            let mut strip = StripBuffer::new(screen, &mut pixels).unwrap();
            let mut ui = Ui::new(&mut strip, screen, Theme::DARK, Input::default());
            let opts = DescriptionListOptions::default();

            let g1 = ui.description_list(
                &[DescriptionItem::new("Temp", val)],
                opts,
            );
            let g2 = ui.description_list(
                &[DescriptionItem::new("Model", "Mio-Node"), DescriptionItem::new("FW", "1.0")],
                opts,
            );
            (g1, g2)
        };

        let (g1_a, g2_a) = run("22C");
        let (g1_b, g2_b) = run("25C");
        assert_eq!(g1_a.rect, g1_b.rect);
        assert_eq!(g1_a.label_width, g1_b.label_width);
        assert_eq!(g2_a, g2_b);
    }
}

#[cfg(test)]
mod dialog_layout_tests {
    use super::*;

    #[test]
    fn short_labels_stay_horizontal_without_overlap() {
        let content = IRect::new(10, 20, 120, 40);
        let layout = layout_dialog_actions(content, 30, 30, 12, 4);
        assert!(!layout.stacked);
        assert_eq!(layout.cancel_rect.y0, layout.ok_rect.y0);
        assert!(layout.cancel_rect.x1 + 4 <= layout.ok_rect.x0);
        assert_eq!(layout.ok_rect.x1, content.x1);
        assert_eq!(layout.ok_rect.y1, content.y1);
    }

    #[test]
    fn threshold_boundary_switches_atomically_to_stack() {
        // cancel_w=30, ok_w=40, gap=4 => exact threshold is 74.
        let fit = IRect::new(0, 0, 74, 48);
        let layout_fit = layout_dialog_actions(fit, 30, 40, 12, 4);
        assert!(!layout_fit.stacked);
        assert_eq!(layout_fit.cancel_rect.x0, 0);
        assert_eq!(layout_fit.ok_rect.x1, 74);

        let tight = IRect::new(0, 0, 73, 48);
        let layout_tight = layout_dialog_actions(tight, 30, 40, 12, 4);
        assert!(layout_tight.stacked);
        assert_eq!(layout_tight.cancel_rect.width(), 73);
        assert_eq!(layout_tight.ok_rect.width(), 73);
        assert!(layout_tight.cancel_rect.y1 + 4 <= layout_tight.ok_rect.y0);
    }

    #[test]
    fn long_translation_and_enlarged_font_stack_without_overlap() {
        let content = IRect::new(4, 16, 96, 60);
        let layout = layout_dialog_actions(content, 68, 72, 18, 4);
        assert!(layout.stacked);
        assert_eq!(layout.cancel_rect.x0, content.x0);
        assert_eq!(layout.ok_rect.x0, content.x0);
        assert_eq!(layout.cancel_rect.height(), 18);
        assert_eq!(layout.ok_rect.height(), 18);
        assert_eq!(layout.ok_rect.y1, content.y1);
        assert!(layout.cancel_rect.intersect(layout.ok_rect).is_empty());
    }

    #[test]
    fn dialog_keeps_focus_identity_when_returning_to_horizontal() {
        use crate::pixel::Rgb565;
        use crate::surface::StripBuffer;

        let mut fb = [Rgb565(0); 160 * 100];
        let mut open = true;
        let narrow = IRect::new(0, 0, 96, 96);
        let wide = IRect::new(0, 0, 160, 96);

        // First render narrow (stacked) with confirm focus index 1 selected.
        {
            let mut canvas = StripBuffer::new(narrow, &mut fb).unwrap();
            let mut ui = Ui::new(&mut canvas, narrow, Theme::DARK, Input::default()).with_focus(1);
            let act = ui.dialog_with_labels(
                &mut open,
                "Confirm",
                "Proceed?",
                "Cancel Action",
                "Confirm Action",
                narrow,
            );
            assert_eq!(act, DialogAction::None);
            assert_eq!(ui.focusable_count(), 2);
        }
        assert!(open);

        // Return to wide horizontal layout with the same focus index (1) and confirm.
        let confirm_input = Input {
            confirm: true,
            ..Input::default()
        };
        let act = {
            let mut canvas = StripBuffer::new(wide, &mut fb).unwrap();
            let mut ui = Ui::new(&mut canvas, wide, Theme::DARK, confirm_input).with_focus(1);
            let a = ui.dialog_with_labels(&mut open, "Confirm", "Proceed?", "NO", "OK", wide);
            assert_eq!(ui.focusable_count(), 2);
            a
        };
        assert_eq!(act, DialogAction::Confirmed);
        assert!(!open);
    }
}

#[cfg(test)]
mod number_input_tests {
    use super::{NumberInputDraft, NumberValidationError};

    fn type_str<const N: usize>(draft: &mut NumberInputDraft<N>, s: &str) {
        for ch in s.chars() {
            assert!(draft.push_char(ch), "expected '{ch}' to be accepted");
        }
    }

    #[test]
    fn allows_temporary_sign_and_decimal_point() {
        let mut value = 420i64; // 4.20
        let mut draft: NumberInputDraft = NumberInputDraft::new();

        draft.push_char('-');
        assert!(draft.is_editing());
        assert_eq!(draft.as_str(), "-");
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::Incomplete)
        );
        assert_eq!(value, 420);

        draft.clear();
        draft.push_char('.');
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::Incomplete)
        );
        assert_eq!(value, 420);

        draft.clear();
        type_str(&mut draft, "-.");
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::Incomplete)
        );
        assert_eq!(value, 420);
    }

    #[test]
    fn validates_negative_decimal_precision_range_and_step() {
        let mut value = 0i64;
        let mut draft: NumberInputDraft = NumberInputDraft::new();

        // Too many decimal digits.
        type_str(&mut draft, "1.234");
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::TooManyDecimals)
        );
        assert_eq!(value, 0);

        // Out of range.
        draft.clear();
        type_str(&mut draft, "12.00");
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::OutOfRange)
        );
        assert_eq!(value, 0);

        // Step mismatch (step = 0.05 -> 5).
        draft.clear();
        type_str(&mut draft, "-1.23");
        assert_eq!(
            draft.commit_scaled(&mut value, -1000, 1000, 5, 2),
            Err(NumberValidationError::InvalidStep)
        );
        assert_eq!(value, 0);

        // Valid negative decimal aligned to step emits a single change.
        draft.clear();
        type_str(&mut draft, "-1.25");
        assert_eq!(draft.commit_scaled(&mut value, -1000, 1000, 5, 2), Ok(true));
        assert_eq!(value, -125);
        assert!(!draft.is_editing());
        assert_eq!(draft.last_error(), None);

        // Committing the same value again reports unchanged (Ok(false)).
        type_str(&mut draft, "-1.25");
        assert_eq!(draft.commit_scaled(&mut value, -1000, 1000, 5, 2), Ok(false));
        assert_eq!(value, -125);
    }

    #[test]
    fn backspace_clear_and_cancel_preserve_value() {
        let mut value = 10i32;
        let mut draft: NumberInputDraft = NumberInputDraft::new();

        type_str(&mut draft, "25");
        assert!(draft.backspace());
        assert_eq!(draft.as_str(), "2");
        assert!(draft.backspace());
        assert_eq!(draft.as_str(), "");
        assert!(!draft.backspace());
        assert_eq!(
            draft.commit_i32(&mut value, 0..=100, 5),
            Err(NumberValidationError::Incomplete)
        );
        assert_eq!(value, 10);

        type_str(&mut draft, "99");
        draft.cancel();
        assert!(!draft.is_editing());
        assert_eq!(draft.as_str(), "");
        assert_eq!(draft.last_error(), None);
        assert_eq!(value, 10);
    }
}

#[cfg(test)]
mod tree_nav_tests {
    use super::*;

    fn row(parent: Option<usize>, depth: u16, has_children: bool, expanded: bool) -> TreeRow {
        TreeRow {
            parent,
            depth,
            has_children,
            expanded,
        }
    }

    #[test]
    fn tree_nav_expand_enter_skip_hidden_and_home_end() {
        let mut rows = [
            row(None, 0, true, false),   // 0: src (collapsed)
            row(Some(0), 1, true, true), // 1: ui (hidden because 0 collapsed)
            row(Some(1), 2, false, false), // 2: tree.rs
            row(None, 0, false, false),  // 3: Cargo.toml
        ];

        let mut nav = TreeNav::new(&rows, 16, 8).unwrap();
        assert_eq!(nav.focus(), 0);
        assert_eq!(nav.visible_count(), 2);
        // Down skips hidden subtree (1, 2) and lands on 3.
        assert_eq!(nav.handle_key(TreeNavKey::Down), TreeNavAction::Focus(3));
        assert_eq!(nav.handle_key(TreeNavKey::Home), TreeNavAction::Focus(0));
        // Right on collapsed branch requests Expand.
        assert_eq!(nav.handle_key(TreeNavKey::Right), TreeNavAction::Expand(0));

        rows[0].expanded = true;
        let mut nav = TreeNav::new(&rows, 16, 8).unwrap();
        assert_eq!(nav.visible_count(), 4);
        assert_eq!(nav.handle_key(TreeNavKey::Right), TreeNavAction::Focus(1));
        assert_eq!(nav.handle_key(TreeNavKey::Right), TreeNavAction::Focus(2));
        assert_eq!(nav.handle_key(TreeNavKey::End), TreeNavAction::Focus(3));
        assert_eq!(nav.handle_key(TreeNavKey::Up), TreeNavAction::Focus(2));
        assert!(nav.is_visible(nav.focus()));
    }

    #[test]
    fn tree_nav_collapse_ancestor_keeps_focus_visible() {
        let mut rows = [
            row(None, 0, true, true),
            row(Some(0), 1, true, true),
            row(Some(1), 2, false, false),
        ];
        // Collapse root (0) while focus was on deep leaf (2).
        rows[0].expanded = false;
        let mut nav = TreeNav::new(&rows, 16, 8).unwrap();
        nav.focus = 2;
        let new_focus = nav.on_branch_collapsed(0);
        assert_eq!(new_focus, 0);
        assert!(nav.is_visible(new_focus));
    }

    #[test]
    fn tree_nav_reports_capacity_depth_and_record_size() {
        let rows = [
            row(None, 0, true, true),
            row(Some(0), 1, true, true),
            row(Some(1), 2, true, true),
            row(Some(2), 3, false, false),
        ];
        assert_eq!(
            TreeNav::new(&rows, 2, 8).unwrap_err(),
            TreeNavError::CapacityExceeded { len: 4, max: 2 }
        );
        assert_eq!(
            TreeNav::new(&rows, 16, 2).unwrap_err(),
            TreeNavError::DepthExceeded {
                row: 3,
                max_depth: 2
            }
        );
        assert!(TreeNav::extra_bytes_per_row() > 0);
    }
}

#[cfg(test)]
mod dry_layout_tests {
    use super::*;

    struct CountingCanvas {
        clip: IRect,
        draws: usize,
    }

    impl CountingCanvas {
        fn new(w: i32, h: i32) -> Self {
            Self {
                clip: IRect::new(0, 0, w, h),
                draws: 0,
            }
        }
    }

    impl Canvas for CountingCanvas {
        fn clip_rect(&self) -> IRect {
            self.clip
        }

        fn clear(&mut self, _color: Color) {
            self.draws += 1;
        }

        fn set_pixel(&mut self, _x: i32, _y: i32, _color: Color) {
            self.draws += 1;
        }

        fn fill_rect(&mut self, _rect: IRect, _color: Color) {
            self.draws += 1;
        }
    }

    struct CountingAnim {
        ticks: usize,
    }

    impl AnimContext for CountingAnim {
        fn step_range(
            &mut self,
            _key: AnimKey,
            _from: u8,
            target: f32,
            _motion: Motion,
            _rect: Option<IRect>,
        ) -> f32 {
            self.ticks += 1;
            target
        }

        fn step_length(
            &mut self,
            _key: AnimKey,
            _slot: u8,
            target: f32,
            _motion: Motion,
            _dirty_rect: Option<IRect>,
        ) -> f32 {
            self.ticks += 1;
            target
        }

        fn fade(
            &mut self,
            _key: AnimKey,
            _slot: u8,
            on: bool,
            _motion: Motion,
            _dirty_rect: Option<IRect>,
        ) -> f32 {
            self.ticks += 1;
            if on { 1.0 } else { 0.0 }
        }

        fn record_dirty(&mut self, _rect: IRect) {
            self.ticks += 1;
        }
    }

    #[test]
    fn measure_matches_actual_layout_across_three_widths() {
        let text = "hello world embedded ui layout";
        for width in [48, 96, 160] {
            let screen = IRect::new(0, 0, width, 200);
            let mut canvas = CountingCanvas::new(width, 200);
            let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, Input::default());

            let p_dry = ui.measure(
                MeasureSpec::Paragraph {
                    text,
                    max_width: None,
                },
                None,
            );
            let p_actual = ui.paragraph(text, None);
            assert_eq!(p_dry, DrySize::Exact(p_actual.width(), p_actual.height()));

            let d_dry = ui.measure(MeasureSpec::Divider, None);
            let d_actual = ui.divider();
            assert_eq!(d_dry, DrySize::Exact(d_actual.width(), d_actual.height()));

            let h_dry = ui.measure(MeasureSpec::Heading("Title"), None);
            let h_actual = ui.heading("Title").rect;
            assert_eq!(h_dry, DrySize::Exact(h_actual.width(), h_actual.height()));

            let l_dry = ui.measure(MeasureSpec::Label("Item"), None);
            let l_actual = ui.label("Item").rect;
            assert_eq!(l_dry, DrySize::Exact(l_actual.width(), l_actual.height()));

            let b_dry = ui.measure(MeasureSpec::Badge("OK"), None);
            let b_actual = ui.badge("OK", Tone::Success).rect;
            assert_eq!(b_dry, DrySize::Exact(b_actual.width(), b_actual.height()));

            let btn_style = Style::new().px(6).py(3);
            let btn_dry = ui.measure(
                MeasureSpec::Button {
                    text: "Run",
                    style: btn_style,
                },
                None,
            );
            let btn_actual = ui.button("Run", btn_style).rect;
            assert_eq!(
                btn_dry,
                DrySize::Exact(btn_actual.width(), btn_actual.height())
            );

            let mut on = false;
            let sw_dry = ui.measure(MeasureSpec::Switch("Wifi"), None);
            let sw_actual = ui.switch("Wifi", &mut on).rect;
            assert_eq!(sw_dry, DrySize::Exact(sw_actual.width(), sw_actual.height()));

            let mut checked = false;
            let chk_dry = ui.measure(MeasureSpec::Checkbox("Auto"), None);
            let chk_actual = ui.checkbox("Auto", &mut checked).rect;
            assert_eq!(
                chk_dry,
                DrySize::Exact(chk_actual.width(), chk_actual.height())
            );
        }
    }

    #[test]
    fn repeated_measure_has_no_side_effects_and_reports_unknown() {
        let mut canvas = CountingCanvas::new(128, 64);
        let mut anim = CountingAnim { ticks: 0 };
        let screen = IRect::new(0, 0, 128, 64);
        let input = Input {
            pointer: Some((10, 10)),
            pointer_down: true,
            pointer_clicked: true,
            confirm: true,
        };
        let form_value = true;

        let ui = Ui::new(&mut canvas, screen, Theme::DARK, input).with_animator(&mut anim);
        for _ in 0..5 {
            assert!(ui.measure(MeasureSpec::Button { text: "OK", style: Style::new() }, None).is_known());
            assert_eq!(ui.measure(MeasureSpec::Unknown, None), DrySize::Unknown);
            assert_eq!(ui.measure(MeasureSpec::Unknown, Some(64)).size(), None);
        }

        assert!(form_value);
        assert_eq!(ui.canvas.draws, 0);
        assert_eq!(anim.ticks, 0);
    }
}

#[cfg(test)]
mod sticky_header_tests {
    use super::*;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    #[test]
    fn sticky_header_short_group_and_empty_groups() {
        let sections = [
            ListSection {
                title: "A",
                items: &["a0"],
            },
            ListSection {
                title: "B",
                items: &[],
            },
            ListSection {
                title: "C",
                items: &[],
            },
            ListSection {
                title: "D",
                items: &["d0", "d1"],
            },
        ];
        let inner = IRect::new(1, 1, 100, 60);
        // Header=12, Item=10.
        // A: [0, 22), B: [22, 34), C: [34, 46), D: [46, 78)

        // At scroll=0: A is pinned at 0, B is next at 22 (visible, not pushing).
        let s0 = compute_sticky_headers(&sections, 0, 60, 12, 10, inner);
        assert_eq!(s0.active_section, Some(0));
        assert_eq!(s0.active_y_offset, 0);
        assert_eq!(s0.next_section, Some(1));
        assert_eq!(s0.next_y_offset, Some(22));
        assert_eq!(s0.header_damage, IRect::new(1, 1, 100, 12));

        // At scroll=16: B is at rel_y=6, pushing A up by -6.
        let s1 = compute_sticky_headers(&sections, 16, 60, 12, 10, inner);
        assert_eq!(s1.active_section, Some(0));
        assert_eq!(s1.active_y_offset, -6);
        assert_eq!(s1.next_section, Some(1));
        assert_eq!(s1.next_y_offset, Some(6));
        // Union of A [1..7) and B [7..19) = [1..19), height 18.
        assert_eq!(s1.header_damage, IRect::new(1, 1, 100, 18));

        // At scroll=22: handoff complete, B is now active at 0, C is next at 12.
        let s2 = compute_sticky_headers(&sections, 22, 60, 12, 10, inner);
        assert_eq!(s2.active_section, Some(1));
        assert_eq!(s2.active_y_offset, 0);
        assert_eq!(s2.next_section, Some(2));
        assert_eq!(s2.next_y_offset, Some(12));
    }

    #[test]
    fn sticky_header_fast_jump_and_reverse_scroll() {
        let sections = [
            ListSection { title: "S0", items: &["0", "1"] },
            ListSection { title: "S1", items: &["2", "3"] },
            ListSection { title: "S2", items: &["4", "5"] },
            ListSection { title: "S3", items: &["6", "7"] },
        ];
        // Each section = 10 (header) + 2*10 (items) = 30px
        let inner = IRect::new(0, 0, 80, 40);

        // Fast jump from top straight into S3 (scroll=95).
        let s_fwd = compute_sticky_headers(&sections, 95, 40, 10, 10, inner);
        assert_eq!(s_fwd.active_section, Some(3));
        assert_eq!(s_fwd.next_section, None);
        assert_eq!(s_fwd.active_y_offset, 0);

        // Reverse scroll back to S1 handoff boundary (scroll=55 -> S2 at rel_y=5).
        let s_rev = compute_sticky_headers(&sections, 55, 40, 10, 10, inner);
        assert_eq!(s_rev.active_section, Some(1));
        assert_eq!(s_rev.active_y_offset, -5);
        assert_eq!(s_rev.next_section, Some(2));
        assert_eq!(s_rev.next_y_offset, Some(5));

        // Reverse scroll all the way back to top.
        let s_top = compute_sticky_headers(&sections, 0, 40, 10, 10, inner);
        assert_eq!(s_top.active_section, Some(0));
        assert_eq!(s_top.active_y_offset, 0);
        assert_eq!(s_top.next_section, Some(1));
        assert_eq!(s_top.next_y_offset, Some(30));
    }

    #[test]
    fn grouped_list_blocks_clicks_under_sticky_header() {
        let sections = [
            ListSection {
                title: "Group A",
                items: &["a0", "a1", "a2", "a3"],
            },
            ListSection {
                title: "Group B",
                items: &["b0", "b1"],
            },
        ];
        let mut buf = [Rgb565(0); 120 * 60];
        let theme = Theme::default();
        let bounds = IRect::new(0, 0, 120, 60);

        // Scroll 12px so item a0 is scrolled under the pinned header (header_h=12, item_h=12).
        // Click at (20, 6) which is inside the sticky header damage rect.
        let mut canvas = StripBuffer::new(bounds, &mut buf).unwrap();
        let input_occluded = Input {
            pointer: Some((20, 6)),
            pointer_clicked: true,
            ..Input::default()
        };
        let mut ui = Ui::new(&mut canvas, bounds, theme, input_occluded);
        let (_, clicked_occluded, state) =
            ui.grouped_list(&sections, 12, None, 12, 12, 50, Some(100));
        assert_eq!(state.active_section, Some(0));
        assert!(state.header_damage.contains(20, 6));
        assert_eq!(clicked_occluded, None);

        // Click at (20, 18) which is below the sticky header and hits row a1 (row_idx=1).
        let mut canvas2 = StripBuffer::new(bounds, &mut buf).unwrap();
        let input_visible = Input {
            pointer: Some((20, 18)),
            pointer_clicked: true,
            ..Input::default()
        };
        let mut ui2 = Ui::new(&mut canvas2, bounds, theme, input_visible);
        let (_, clicked_visible, state2) =
            ui2.grouped_list(&sections, 12, None, 12, 12, 50, Some(100));
        assert!(!state2.header_damage.contains(20, 18));
        assert_eq!(clicked_visible, Some((0, 1)));
    }
}

#[cfg(test)]
mod border_sides_tests {
    use super::*;
    use crate::pixel::Color;
    use crate::surface::Canvas;

    struct CountCanvas {
        w: i32,
        h: i32,
        writes: [usize; 16 * 16],
    }

    impl CountCanvas {
        fn new(w: i32, h: i32) -> Self {
            Self { w, h, writes: [0; 16 * 16] }
        }
    }

    impl Canvas for CountCanvas {
        fn clip_rect(&self) -> IRect { IRect::new(0, 0, self.w, self.h) }
        fn clear(&mut self, c: Color) {
            self.fill_rect(self.clip_rect(), c);
        }
        fn set_pixel(&mut self, x: i32, y: i32, _c: Color) {
            if x >= 0 && y >= 0 && x < self.w && y < self.h {
                self.writes[(y * self.w + x) as usize] += 1;
            }
        }
        fn blend_pixel(&mut self, x: i32, y: i32, c: Color, _alpha: u8) {
            self.set_pixel(x, y, c);
        }
        fn fill_rect(&mut self, r: IRect, _c: Color) {
            let r = r.intersect(self.clip_rect());
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    self.writes[(y * self.w + x) as usize] += 1;
                }
            }
        }
    }

    #[test]
    fn oversized_borders_clamp_without_double_write() {
        let mut c = CountCanvas::new(6, 5);
        let sides = BorderSides::NONE
            .with_top(10, Color::rgba(255, 0, 0, 128))
            .with_bottom(10, Color::rgba(0, 0, 255, 128))
            .with_left(10, Color::rgba(0, 255, 0, 128))
            .with_right(10, Color::rgba(255, 255, 0, 128));
        let rect = IRect::new(0, 0, 6, 5);
        Ui::new(&mut c, rect, Theme::DARK, Input::default())
            .paint_box_with_sides(rect, None, None, Some(sides), 0);
        for &w in &c.writes[..(6 * 5)] {
            assert_eq!(w, 1, "expected every pixel written exactly once, got {w}");
        }
    }
}

#[cfg(test)]
mod paint_box_overdraw_tests {
    use super::*;
    use crate::pixel::{Pixel, Xrgb8888};
    use crate::surface::StripBuffer;

    struct CountingCanvas<'a> {
        inner: StripBuffer<'a, Xrgb8888>,
        writes: [u8; 64],
        width: i32,
        height: i32,
    }

    impl<'a> CountingCanvas<'a> {
        fn new(rect: IRect, buf: &'a mut [Xrgb8888]) -> Self {
            Self {
                inner: StripBuffer::new(rect, buf).unwrap(),
                writes: [0; 64],
                width: rect.width(),
                height: rect.height(),
            }
        }

        fn count(&self, x: i32, y: i32) -> u8 {
            self.writes[(y * self.width + x) as usize]
        }

        fn pixel(&self, x: i32, y: i32) -> Xrgb8888 {
            self.inner.pixels()[(y * self.width + x) as usize]
        }
    }

    impl Canvas for CountingCanvas<'_> {
        fn clip_rect(&self) -> IRect {
            self.inner.clip_rect()
        }

        fn clear(&mut self, color: Color) {
            self.inner.clear(color);
        }

        fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
            if x >= 0 && y >= 0 && x < self.width && y < self.height {
                self.writes[(y * self.width + x) as usize] += 1;
                self.inner.set_pixel(x, y, color);
            }
        }
    }

    #[test]
    fn paint_box_sharp_writes_every_pixel_once() {
        let mut buf = [Xrgb8888(0); 64];
        let bounds = IRect::new(0, 0, 8, 8);
        let mut canvas = CountingCanvas::new(bounds, &mut buf);
        canvas.clear(Color::BLACK);

        let bg = Color::from_hex(0x204060);
        let bd = Color::from_hex(0xFF00AA);
        let rect = IRect::new(1, 1, 6, 5);
        {
            let mut ui = Ui::new(&mut canvas, bounds, Theme::DARK, Input::default());
            ui.paint_box(rect, Some(bg), Some(bd), 0);
        }

        for y in 0..8 {
            for x in 0..8 {
                let in_rect = x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1;
                let on_border = in_rect
                    && (x == rect.x0 || x == rect.x1 - 1 || y == rect.y0 || y == rect.y1 - 1);
                if on_border {
                    assert_eq!(canvas.count(x, y), 1, "border ({x},{y}) written twice");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(bd));
                } else if in_rect {
                    assert_eq!(canvas.count(x, y), 1, "interior ({x},{y}) written twice");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(bg));
                } else {
                    assert_eq!(canvas.count(x, y), 0, "outside ({x},{y}) touched");
                }
            }
        }
    }

    #[test]
    fn paint_box_rounded_writes_every_pixel_once_and_skips_corners() {
        let mut buf = [Xrgb8888(0); 64];
        let bounds = IRect::new(0, 0, 8, 8);
        let mut canvas = CountingCanvas::new(bounds, &mut buf);
        canvas.clear(Color::BLACK);

        let bg = Color::from_hex(0x108040);
        let bd = Color::from_hex(0xFFEE00);
        let rect = IRect::new(1, 1, 6, 6);
        {
            let mut ui = Ui::new(&mut canvas, bounds, Theme::DARK, Input::default());
            ui.paint_box(rect, Some(bg), Some(bd), 1);
        }

        for y in 0..8 {
            for x in 0..8 {
                let in_rect = x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1;
                let is_corner = (x == rect.x0 || x == rect.x1 - 1)
                    && (y == rect.y0 || y == rect.y1 - 1);
                let on_border = in_rect
                    && !is_corner
                    && (x == rect.x0 || x == rect.x1 - 1 || y == rect.y0 || y == rect.y1 - 1);
                if !in_rect || is_corner {
                    assert_eq!(canvas.count(x, y), 0, "outside/corner ({x},{y}) touched");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(Color::BLACK));
                } else if on_border {
                    assert_eq!(canvas.count(x, y), 1, "border ({x},{y}) written twice");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(bd));
                } else {
                    assert_eq!(canvas.count(x, y), 1, "interior ({x},{y}) written twice");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(bg));
                }
            }
        }
    }

    #[test]
    fn paint_box_rounded_fill_only_writes_every_pixel_once() {
        let mut buf = [Xrgb8888(0); 64];
        let bounds = IRect::new(0, 0, 8, 8);
        let mut canvas = CountingCanvas::new(bounds, &mut buf);
        canvas.clear(Color::BLACK);

        let bg = Color::from_hex(0x336699);
        let rect = IRect::new(1, 1, 6, 6);
        {
            let mut ui = Ui::new(&mut canvas, bounds, Theme::DARK, Input::default());
            ui.paint_box(rect, Some(bg), None, 1);
        }

        for y in 0..8 {
            for x in 0..8 {
                let in_rect = x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1;
                let is_corner = (x == rect.x0 || x == rect.x1 - 1)
                    && (y == rect.y0 || y == rect.y1 - 1);
                if !in_rect || is_corner {
                    assert_eq!(canvas.count(x, y), 0, "outside/corner ({x},{y}) touched");
                } else {
                    assert_eq!(canvas.count(x, y), 1, "fill ({x},{y}) written twice");
                    assert_eq!(canvas.pixel(x, y), Xrgb8888::from_color(bg));
                }
            }
        }
    }
}

#[cfg(test)]
mod confirm_guard_tests {
    use super::*;

    #[test]
    fn safe_default_focus_is_cancel() {
        let mut guard = ConfirmGuard::safe();
        assert_eq!(guard.initial_focus(), InitialFocus::Cancel);
        assert_eq!(guard.begin_frame(true, false, false), Some(InitialFocus::Cancel));
        assert!(!guard.is_awaiting_release());
    }

    #[test]
    fn held_confirm_on_open_blocks_repeats_until_release() {
        let mut guard = ConfirmGuard::safe();
        // Open while confirm is held.
        assert_eq!(guard.begin_frame(true, true, false), Some(InitialFocus::Cancel));
        assert!(guard.is_awaiting_release());
        assert!(!guard.accept_confirm(true));

        // Repeated confirm frames while still held must not commit.
        assert_eq!(guard.begin_frame(true, true, false), None);
        assert!(guard.is_awaiting_release());
        assert!(!guard.accept_confirm(true));

        // Release clears the latch.
        assert_eq!(guard.begin_frame(true, false, false), None);
        assert!(!guard.is_awaiting_release());

        // Fresh press commits exactly once.
        assert!(guard.accept_confirm(true));
        assert!(guard.has_committed());
        assert!(!guard.accept_confirm(true));
    }

    #[test]
    fn held_pointer_matches_encoder_behavior() {
        let mut guard = ConfirmGuard::safe();
        // Open while touch/pointer is down.
        assert_eq!(guard.begin_frame(true, false, true), Some(InitialFocus::Cancel));
        assert!(guard.is_awaiting_release());
        assert!(!guard.accept_confirm(true));

        // Release pointer.
        guard.begin_frame(true, false, false);
        assert!(!guard.is_awaiting_release());

        // Subsequent confirmation succeeds once.
        assert!(guard.accept_confirm(true));
        assert!(!guard.accept_confirm(true));
    }

    #[test]
    fn cancel_resets_without_committing() {
        let mut guard = ConfirmGuard::safe();
        guard.begin_frame(true, false, false);
        guard.reset();
        assert!(!guard.has_committed());
        assert!(!guard.is_awaiting_release());
        assert!(!guard.accept_confirm(true));
    }
}
