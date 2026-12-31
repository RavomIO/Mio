//! Component-oriented HSV color picker state for small screens and encoder/touch inputs.
//!
//! Logical colors are stored at high integer precision (`HsvColor`) so LED/lighting
//! devices keep full fidelity while `Rgb565` is used strictly for on-screen preview.

use crate::pixel::{Color, Rgb565};

/// Maximum saturation / value in per-mille units (`1000 == 100.0%`).
pub const HSV_MAX_PERMILLE: u16 = 1000;
/// Full hue cycle in degrees (`0..360`).
pub const HUE_MODULUS: u16 = 360;

/// High-precision integer HSV color (`hue` in `0..360`, `sat`/`val` in `0..=1000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HsvColor {
    pub hue: u16,
    pub sat: u16,
    pub val: u16,
}

impl HsvColor {
    /// Creates a normalized `HsvColor` (`hue` wrapped to `0..360`, `sat`/`val` clamped to `0..=1000`).
    #[inline]
    pub const fn new(hue: u16, sat: u16, val: u16) -> Self {
        Self {
            hue: hue % HUE_MODULUS,
            sat: if sat > HSV_MAX_PERMILLE {
                HSV_MAX_PERMILLE
            } else {
                sat
            },
            val: if val > HSV_MAX_PERMILLE {
                HSV_MAX_PERMILLE
            } else {
                val
            },
        }
    }

    /// Converts this HSV color to 8-bit sRGB using pure integer arithmetic.
    pub fn to_color(self) -> Color {
        let h = (self.hue % HUE_MODULUS) as u32;
        let s = self.sat.min(HSV_MAX_PERMILLE) as u32;
        let v = self.val.min(HSV_MAX_PERMILLE) as u32;

        if s == 0 {
            let gray = ((v * 255 + 500) / 1000) as u8;
            return Color::rgb(gray, gray, gray);
        }

        let sector = h / 60;
        let rem = h % 60; // 0..59
        // p = v * (1 - s)
        let p = (v * (1000 - s) + 500) / 1000;
        // q = v * (1 - s * f) where f = rem / 60
        let q = (v * (60_000 - s * rem) + 30_000) / 60_000;
        // t = v * (1 - s * (1 - f))
        let t = (v * (60_000 - s * (60 - rem)) + 30_000) / 60_000;

        let scale = |x: u32| -> u8 { ((x * 255 + 500) / 1000).min(255) as u8 };

        let (r, g, b) = match sector {
            0 => (v, t, p),
            1 => (q, v, p),
            2 => (p, v, t),
            3 => (p, q, v),
            4 => (t, p, v),
            _ => (v, p, q),
        };

        Color::rgb(scale(r), scale(g), scale(b))
    }

    /// Derives an RGB565 preview color without mutating the logical HSV value.
    #[inline]
    pub fn to_rgb565_preview(self) -> Rgb565 {
        self.to_color().to_rgb565()
    }

    /// Converts an 8-bit sRGB color to `HsvColor`, keeping `fallback_hue` when the input is gray.
    pub fn from_color_preserving_hue(color: Color, fallback_hue: u16) -> Self {
        let r = color.r as i32;
        let g = color.g as i32;
        let b = color.b as i32;

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let val = ((max * 1000 + 127) / 255) as u16;
        if delta == 0 || max == 0 {
            return Self::new(fallback_hue, 0, val);
        }

        let sat = ((delta * 1000 + max / 2) / max) as u16;
        let hue_raw = if max == r {
            (60 * (g - b) + if g < b { 360 * delta } else { 0 }) / delta
        } else if max == g {
            120 + (60 * (b - r)) / delta
        } else {
            240 + (60 * (r - g)) / delta
        };

        Self::new(hue_raw.rem_euclid(360) as u16, sat, val)
    }
}

/// Individually editable HSV color component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ColorComponent {
    #[default]
    Hue,
    Saturation,
    Value,
}

impl ColorComponent {
    /// Cycles to the next component (`Hue -> Saturation -> Value -> Hue`).
    #[inline]
    pub const fn next(self) -> Self {
        match self {
            Self::Hue => Self::Saturation,
            Self::Saturation => Self::Value,
            Self::Value => Self::Hue,
        }
    }

    /// Cycles to the previous component (`Hue -> Value -> Saturation -> Hue`).
    #[inline]
    pub const fn prev(self) -> Self {
        match self {
            Self::Hue => Self::Value,
            Self::Saturation => Self::Hue,
            Self::Value => Self::Saturation,
        }
    }
}

/// Display density mode for narrow screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ColorPickerLayout {
    /// Narrow screens show only the active component bar and preview swatch.
    Compact,
    /// Expanded layout showing hue bar, saturation/value plane, and preview swatch.
    #[default]
    Expanded,
}

/// Dirty regions reported by picker mutations for minimal swatch redraw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ColorPickerDirty {
    pub preview: bool,
    pub hue_bar: bool,
    pub sv_plane: bool,
}

impl ColorPickerDirty {
    pub const NONE: Self = Self {
        preview: false,
        hue_bar: false,
        sv_plane: false,
    };

    pub const ALL: Self = Self {
        preview: true,
        hue_bar: true,
        sv_plane: true,
    };

    /// Returns `true` when no picker region needs repainting.
    #[inline]
    pub const fn is_empty(self) -> bool {
        !self.preview && !self.hue_bar && !self.sv_plane
    }

    /// Combines two dirty masks.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self {
            preview: self.preview || other.preview,
            hue_bar: self.hue_bar || other.hue_bar,
            sv_plane: self.sv_plane || other.sv_plane,
        }
    }
}

/// Stateful color picker controller supporting both encoder stepping and touch coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ColorPickerState {
    value: HsvColor,
    last_hue: u16,
    active_component: ColorComponent,
    layout: ColorPickerLayout,
    pub hue_step: u16,
    pub sv_step: u16,
}

impl Default for ColorPickerState {
    fn default() -> Self {
        Self::new(HsvColor::new(0, HSV_MAX_PERMILLE, HSV_MAX_PERMILLE))
    }
}

impl ColorPickerState {
    /// Creates a new color picker initialized to `initial`.
    #[inline]
    pub const fn new(initial: HsvColor) -> Self {
        let hue = initial.hue % HUE_MODULUS;
        let sat = if initial.sat > HSV_MAX_PERMILLE {
            HSV_MAX_PERMILLE
        } else {
            initial.sat
        };
        let val = if initial.val > HSV_MAX_PERMILLE {
            HSV_MAX_PERMILLE
        } else {
            initial.val
        };
        Self {
            value: HsvColor { hue, sat, val },
            last_hue: hue,
            active_component: ColorComponent::Hue,
            layout: ColorPickerLayout::Expanded,
            hue_step: 15,
            sv_step: 50,
        }
    }

    /// Returns the logical high-precision HSV color.
    #[inline]
    pub const fn value(self) -> HsvColor {
        self.value
    }

    /// Returns the most recently selected hue (`0..360`), preserved across pure gray.
    #[inline]
    pub const fn last_hue(self) -> u16 {
        self.last_hue
    }

    /// Returns the currently focused component for encoder input.
    #[inline]
    pub const fn active_component(self) -> ColorComponent {
        self.active_component
    }

    /// Returns the current layout density mode.
    #[inline]
    pub const fn layout(self) -> ColorPickerLayout {
        self.layout
    }

    /// Returns the 8-bit sRGB output color.
    #[inline]
    pub fn color(self) -> Color {
        self.value.to_color()
    }

    /// Returns the RGB565 preview swatch color (never mutates logical state).
    #[inline]
    pub fn preview_rgb565(self) -> Rgb565 {
        self.value.to_rgb565_preview()
    }

    /// Selects the active component for encoder stepping.
    #[inline]
    pub fn select_component(&mut self, component: ColorComponent) {
        self.active_component = component;
    }

    /// Advances the active component (`Hue -> Saturation -> Value -> Hue`).
    #[inline]
    pub fn next_component(&mut self) {
        self.active_component = self.active_component.next();
    }

    /// Moves to the previous component (`Hue -> Value -> Saturation -> Hue`).
    #[inline]
    pub fn prev_component(&mut self) {
        self.active_component = self.active_component.prev();
    }

    /// Toggles between `Compact` and `Expanded` layouts for narrow screens.
    #[inline]
    pub fn toggle_layout(&mut self) -> ColorPickerDirty {
        self.layout = match self.layout {
            ColorPickerLayout::Compact => ColorPickerLayout::Expanded,
            ColorPickerLayout::Expanded => ColorPickerLayout::Compact,
        };
        ColorPickerDirty::ALL
    }

    /// Sets a single component directly. Both touch and encoder paths converge here.
    pub fn set_component(&mut self, component: ColorComponent, raw: u16) -> ColorPickerDirty {
        match component {
            ColorComponent::Hue => {
                let next = raw % HUE_MODULUS;
                if next == self.value.hue && next == self.last_hue {
                    return ColorPickerDirty::NONE;
                }
                self.value.hue = next;
                self.last_hue = next;
                ColorPickerDirty {
                    preview: true,
                    hue_bar: true,
                    sv_plane: true,
                }
            }
            ColorComponent::Saturation => {
                let next = raw.min(HSV_MAX_PERMILLE);
                if next == self.value.sat {
                    return ColorPickerDirty::NONE;
                }
                let was_gray = self.value.sat == 0;
                self.value.sat = next;
                if was_gray && next > 0 {
                    self.value.hue = self.last_hue;
                }
                ColorPickerDirty {
                    preview: true,
                    hue_bar: false,
                    sv_plane: true,
                }
            }
            ColorComponent::Value => {
                let next = raw.min(HSV_MAX_PERMILLE);
                if next == self.value.val {
                    return ColorPickerDirty::NONE;
                }
                self.value.val = next;
                ColorPickerDirty {
                    preview: true,
                    hue_bar: false,
                    sv_plane: true,
                }
            }
        }
    }

    /// Steps the active component by `delta` encoder detents.
    pub fn step_encoder(&mut self, delta: i32) -> ColorPickerDirty {
        if delta == 0 {
            return ColorPickerDirty::NONE;
        }
        match self.active_component {
            ColorComponent::Hue => {
                let step = self.hue_step as i32;
                let next = (self.value.hue as i32 + delta.saturating_mul(step)).rem_euclid(360) as u16;
                self.set_component(ColorComponent::Hue, next)
            }
            ColorComponent::Saturation => {
                let step = self.sv_step as i32;
                let next = (self.value.sat as i32 + delta.saturating_mul(step))
                    .clamp(0, HSV_MAX_PERMILLE as i32) as u16;
                self.set_component(ColorComponent::Saturation, next)
            }
            ColorComponent::Value => {
                let step = self.sv_step as i32;
                let next = (self.value.val as i32 + delta.saturating_mul(step))
                    .clamp(0, HSV_MAX_PERMILLE as i32) as u16;
                self.set_component(ColorComponent::Value, next)
            }
        }
    }

    /// Updates hue from a touch interaction along the hue bar.
    #[inline]
    pub fn set_touch_hue(&mut self, hue: u16) -> ColorPickerDirty {
        self.set_component(ColorComponent::Hue, hue)
    }

    /// Updates saturation and value from a touch interaction on the SV plane.
    pub fn set_touch_sv(&mut self, sat: u16, val: u16) -> ColorPickerDirty {
        let d_s = self.set_component(ColorComponent::Saturation, sat);
        let d_v = self.set_component(ColorComponent::Value, val);
        d_s.union(d_v)
    }

    /// Loads an sRGB color while preserving `last_hue` when the color is pure gray.
    pub fn set_from_color(&mut self, color: Color) -> ColorPickerDirty {
        let next = HsvColor::from_color_preserving_hue(color, self.last_hue);
        let old = self.value;
        self.value = next;
        if next.sat > 0 {
            self.last_hue = next.hue;
        }
        if next == old {
            return ColorPickerDirty::NONE;
        }
        ColorPickerDirty {
            preview: true,
            hue_bar: next.hue != old.hue,
            sv_plane: next.sat != old.sat || next.val != old.val || next.hue != old.hue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_to_color_preserves_last_hue() {
        let mut picker = ColorPickerState::new(HsvColor::new(210, 800, 900));
        // Convert to pure gray via saturation = 0
        let d1 = picker.set_component(ColorComponent::Saturation, 0);
        assert!(d1.preview && d1.sv_plane && !d1.hue_bar);
        assert_eq!(picker.last_hue(), 210);
        assert_eq!(picker.color(), Color::rgb(230, 230, 230));

        // Load another gray sRGB color; hue must stay 210
        let _ = picker.set_from_color(Color::rgb(128, 128, 128));
        assert_eq!(picker.last_hue(), 210);
        assert_eq!(picker.value().hue, 210);
        assert_eq!(picker.value().sat, 0);

        // Raise saturation back -> color returns with hue 210
        let d2 = picker.set_component(ColorComponent::Saturation, 1000);
        assert!(d2.preview && d2.sv_plane);
        assert_eq!(picker.value().hue, 210);
        assert_eq!(picker.value().sat, 1000);
    }

    #[test]
    fn touch_and_encoder_produce_identical_output() {
        let mut touch_picker = ColorPickerState::new(HsvColor::new(0, 0, 1000));
        let mut enc_picker = ColorPickerState::new(HsvColor::new(0, 0, 1000));

        let _ = touch_picker.set_touch_hue(120);
        let _ = touch_picker.set_touch_sv(500, 750);

        enc_picker.hue_step = 30;
        enc_picker.sv_step = 250;
        let _ = enc_picker.step_encoder(4); // 0 -> 120
        enc_picker.next_component(); // Saturation
        let _ = enc_picker.step_encoder(2); // 0 -> 500
        enc_picker.next_component(); // Value
        let _ = enc_picker.step_encoder(-1); // 1000 -> 750

        assert_eq!(touch_picker.value(), enc_picker.value());
        assert_eq!(touch_picker.color(), enc_picker.color());
        assert_eq!(touch_picker.preview_rgb565(), enc_picker.preview_rgb565());
    }

    #[test]
    fn rgb565_preview_does_not_accumulate_drift() {
        let mut picker = ColorPickerState::new(HsvColor::new(137, 643, 829));
        let initial = picker.value();
        let initial_color = picker.color();
        let preview = picker.preview_rgb565();

        for _ in 0..100 {
            assert_eq!(picker.preview_rgb565(), preview);
            assert_eq!(picker.value(), initial);
            assert_eq!(picker.color(), initial_color);
        }

        // No-op write reports empty dirty mask
        let d = picker.set_component(ColorComponent::Hue, 137);
        assert!(d.is_empty());
    }

    #[test]
    fn layout_toggle_reports_full_dirty() {
        let mut picker = ColorPickerState::default();
        assert_eq!(picker.layout(), ColorPickerLayout::Expanded);
        assert_eq!(picker.toggle_layout(), ColorPickerDirty::ALL);
        assert_eq!(picker.layout(), ColorPickerLayout::Compact);
        assert_eq!(picker.toggle_layout(), ColorPickerDirty::ALL);
        assert_eq!(picker.layout(), ColorPickerLayout::Expanded);
    }
}
