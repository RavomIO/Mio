//! Fixed-point pan/zoom content transform (inspired by Flutter's `InteractiveViewer`).
//!
//! Stores the gesture focal point (pinch center or encoder focus) in content
//! coordinates and back-solves translation after each Q16.16 scale update so
//! the anchored content point stays pinned under the user's fingers.

use crate::IRect;

const Q16_ONE: i32 = crate::motion::Q16_ONE as i32;

/// Q16.16 fixed-point scale and pan transform for explorable content.
///
/// Maps content coordinates `(cx, cy)` to screen coordinates `(sx, sy)` via:
/// `sx = cx * scale + pan_x`, `sy = cy * scale + pan_y`.
///
/// Screen hit testing uses the inverse transform. Translation is clamped so
/// content never scrolls completely outside the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ContentTransform {
    scale_q16: i32,
    pan_x_q16: i32,
    pan_y_q16: i32,
    min_scale_q16: i32,
    max_scale_q16: i32,
    content_w: i32,
    content_h: i32,
    viewport_w: i32,
    viewport_h: i32,
    anchor_active: bool,
    anchor_content_x_q16: i32,
    anchor_content_y_q16: i32,
    last_pointer_count: u8,
}

impl ContentTransform {
    /// Creates an identity-ish transform (`scale = 1.0`, `pan = (0, 0)`), clamped
    /// to `[min_scale_q16, max_scale_q16]`.
    #[inline]
    pub const fn new(
        content_w: i32,
        content_h: i32,
        viewport_w: i32,
        viewport_h: i32,
        min_scale_q16: i32,
        max_scale_q16: i32,
    ) -> Self {
        let min_s = if min_scale_q16 < 1 { 1 } else { min_scale_q16 };
        let max_s = if max_scale_q16 < min_s {
            min_s
        } else {
            max_scale_q16
        };
        let initial_scale = if Q16_ONE < min_s {
            min_s
        } else if Q16_ONE > max_s {
            max_s
        } else {
            Q16_ONE
        };
        Self {
            scale_q16: initial_scale,
            pan_x_q16: 0,
            pan_y_q16: 0,
            min_scale_q16: min_s,
            max_scale_q16: max_s,
            content_w: if content_w < 0 { 0 } else { content_w },
            content_h: if content_h < 0 { 0 } else { content_h },
            viewport_w: if viewport_w < 0 { 0 } else { viewport_w },
            viewport_h: if viewport_h < 0 { 0 } else { viewport_h },
            anchor_active: false,
            anchor_content_x_q16: 0,
            anchor_content_y_q16: 0,
            last_pointer_count: 0,
        }
    }

    /// Current zoom scale in Q16.16 fixed-point.
    #[inline]
    pub const fn scale_q16(&self) -> i32 {
        self.scale_q16
    }

    /// Current translation `(pan_x, pan_y)` in Q16.16 screen pixels.
    #[inline]
    pub const fn pan_q16(&self) -> (i32, i32) {
        (self.pan_x_q16, self.pan_y_q16)
    }

    /// Current translation `(pan_x, pan_y)` rounded to whole screen pixels.
    #[inline]
    pub const fn pan_px(&self) -> (i32, i32) {
        (q16_round_to_i32(self.pan_x_q16), q16_round_to_i32(self.pan_y_q16))
    }

    /// Transforms a Q16.16 content point to Q16.16 screen coordinates.
    #[inline]
    pub fn content_to_screen_q16(&self, cx_q16: i32, cy_q16: i32) -> (i32, i32) {
        let sx = mul_q16_i64(cx_q16, self.scale_q16) + i64::from(self.pan_x_q16);
        let sy = mul_q16_i64(cy_q16, self.scale_q16) + i64::from(self.pan_y_q16);
        (clamp_i32(sx), clamp_i32(sy))
    }

    /// Transforms an integer content point to rounded integer screen coordinates.
    #[inline]
    pub fn content_to_screen_px(&self, cx: i32, cy: i32) -> (i32, i32) {
        let (sx, sy) = self.content_to_screen_q16(cx.saturating_mul(Q16_ONE), cy.saturating_mul(Q16_ONE));
        (q16_round_to_i32(sx), q16_round_to_i32(sy))
    }

    /// Inverse-transforms a Q16.16 screen point to Q16.16 content coordinates.
    #[inline]
    pub fn screen_to_content_q16(&self, sx_q16: i32, sy_q16: i32) -> (i32, i32) {
        let scale = i64::from(self.scale_q16.max(1));
        let dx = i64::from(sx_q16) - i64::from(self.pan_x_q16);
        let dy = i64::from(sy_q16) - i64::from(self.pan_y_q16);
        let cx = div_round_i64(dx << 16, scale);
        let cy = div_round_i64(dy << 16, scale);
        (clamp_i32(cx), clamp_i32(cy))
    }

    /// Inverse-transforms an integer screen point to rounded integer content coordinates.
    #[inline]
    pub fn screen_to_content_px(&self, sx: i32, sy: i32) -> (i32, i32) {
        let (cx, cy) = self.screen_to_content_q16(sx.saturating_mul(Q16_ONE), sy.saturating_mul(Q16_ONE));
        (q16_round_to_i32(cx), q16_round_to_i32(cy))
    }

    /// Tests whether a screen point hits `content_rect` under the inverse transform.
    #[inline]
    pub fn hit_test_content(&self, content_rect: IRect, screen_x: i32, screen_y: i32) -> bool {
        let (cx, cy) = self.screen_to_content_px(screen_x, screen_y);
        content_rect.contains(cx, cy)
    }

    /// Records the content point currently under screen point `(screen_x, screen_y)`
    /// as the active zoom/pan anchor.
    #[inline]
    pub fn begin_anchor(&mut self, screen_x: i32, screen_y: i32) {
        let (cx, cy) = self.screen_to_content_q16(
            screen_x.saturating_mul(Q16_ONE),
            screen_y.saturating_mul(Q16_ONE),
        );
        self.anchor_content_x_q16 = cx;
        self.anchor_content_y_q16 = cy;
        self.anchor_active = true;
    }

    /// Clears the active gesture anchor.
    #[inline]
    pub fn end_anchor(&mut self) {
        self.anchor_active = false;
        self.last_pointer_count = 0;
    }

    /// Translates the viewport by `(dx, dy)` screen pixels, clamped to valid bounds.
    #[inline]
    pub fn pan_by(&mut self, dx: i32, dy: i32) {
        self.pan_x_q16 = self.pan_x_q16.saturating_add(dx.saturating_mul(Q16_ONE));
        self.pan_y_q16 = self.pan_y_q16.saturating_add(dy.saturating_mul(Q16_ONE));
        self.clamp_pan();
    }

    /// Zooms to `new_scale_q16` (clamped to `[min_scale_q16, max_scale_q16]`)
    /// while keeping the content point at `(focal_x, focal_y)` pinned.
    pub fn zoom_at(&mut self, focal_x: i32, focal_y: i32, new_scale_q16: i32) {
        let (ax, ay) = self.screen_to_content_q16(
            focal_x.saturating_mul(Q16_ONE),
            focal_y.saturating_mul(Q16_ONE),
        );
        self.apply_scale_with_anchor(new_scale_q16, ax, ay, focal_x, focal_y);
    }

    /// Updates the transform from a touch gesture frame.
    ///
    /// Automatically re-anchors whenever `pointer_count` changes (for example,
    /// switching from 1 finger to 2 fingers) so the content does not jump.
    pub fn update_gesture(
        &mut self,
        pointer_count: u8,
        focal_x: i32,
        focal_y: i32,
        scale_delta_q16: i32,
    ) {
        if pointer_count == 0 {
            self.end_anchor();
            return;
        }
        if !self.anchor_active || pointer_count != self.last_pointer_count {
            self.begin_anchor(focal_x, focal_y);
            self.last_pointer_count = pointer_count;
            return;
        }
        let next_scale = if scale_delta_q16 == Q16_ONE || scale_delta_q16 <= 0 {
            self.scale_q16
        } else {
            clamp_i32(mul_q16_i64(self.scale_q16, scale_delta_q16))
        };
        let (ax, ay) = (self.anchor_content_x_q16, self.anchor_content_y_q16);
        self.apply_scale_with_anchor(next_scale, ax, ay, focal_x, focal_y);
    }

    /// Clamps translation so content remains visible within the viewport.
    pub fn clamp_pan(&mut self) {
        self.pan_x_q16 = clamp_axis_pan(self.pan_x_q16, self.content_w, self.viewport_w, self.scale_q16);
        self.pan_y_q16 = clamp_axis_pan(self.pan_y_q16, self.content_h, self.viewport_h, self.scale_q16);
    }

    fn apply_scale_with_anchor(
        &mut self,
        new_scale_q16: i32,
        anchor_cx_q16: i32,
        anchor_cy_q16: i32,
        focal_sx: i32,
        focal_sy: i32,
    ) {
        let clamped_scale = new_scale_q16.clamp(self.min_scale_q16, self.max_scale_q16);
        self.scale_q16 = clamped_scale;
        let target_x = i64::from(focal_sx.saturating_mul(Q16_ONE)) - mul_q16_i64(anchor_cx_q16, clamped_scale);
        let target_y = i64::from(focal_sy.saturating_mul(Q16_ONE)) - mul_q16_i64(anchor_cy_q16, clamped_scale);
        self.pan_x_q16 = clamp_i32(target_x);
        self.pan_y_q16 = clamp_i32(target_y);
        self.clamp_pan();
    }
}

#[inline]
const fn q16_round_to_i32(v: i32) -> i32 {
    if v >= 0 {
        (v.saturating_add(Q16_ONE / 2)) >> 16
    } else {
        -(((-v).saturating_add(Q16_ONE / 2)) >> 16)
    }
}

#[inline]
fn mul_q16_i64(a: i32, b: i32) -> i64 {
    let prod = i64::from(a) * i64::from(b);
    div_round_i64(prod, i64::from(Q16_ONE))
}

#[inline]
const fn div_round_i64(num: i64, den: i64) -> i64 {
    if den == 0 {
        return 0;
    }
    if num >= 0 {
        (num + den / 2) / den
    } else {
        (num - den / 2) / den
    }
}

#[inline]
const fn clamp_i32(v: i64) -> i32 {
    if v > i32::MAX as i64 {
        i32::MAX
    } else if v < i32::MIN as i64 {
        i32::MIN
    } else {
        v as i32
    }
}

#[inline]
const fn clamp_axis_pan(pan_q16: i32, content: i32, viewport: i32, scale_q16: i32) -> i32 {
    let scaled_q16 = (content as i64) * (scale_q16 as i64);
    let viewport_q16 = (viewport as i64) * (Q16_ONE as i64);
    if scaled_q16 <= viewport_q16 {
        0
    } else {
        let min_pan = viewport_q16 - scaled_q16;
        let pan = pan_q16 as i64;
        if pan < min_pan {
            clamp_i32(min_pan)
        } else if pan > 0 {
            0
        } else {
            pan_q16
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_in_and_out_preserves_anchor_within_1px() {
        let mut t = ContentTransform::new(400, 300, 200, 150, Q16_ONE / 2, Q16_ONE * 4);
        t.pan_by(-50, -40);
        let focal = (100, 75);
        let (anchor_cx, anchor_cy) = t.screen_to_content_px(focal.0, focal.1);

        // Repeatedly zoom in then back out around the same focal point.
        for scale in [
            Q16_ONE * 3 / 2,
            Q16_ONE * 2,
            Q16_ONE * 3,
            Q16_ONE * 2,
            Q16_ONE * 3 / 2,
            Q16_ONE,
        ] {
            t.zoom_at(focal.0, focal.1, scale);
            let (sx, sy) = t.content_to_screen_px(anchor_cx, anchor_cy);
            assert!(
                (sx - focal.0).abs() <= 1 && (sy - focal.1).abs() <= 1,
                "anchor drifted at scale {scale}: got ({sx}, {sy}), expected {focal:?}"
            );
        }
    }

    #[test]
    fn single_to_two_finger_transition_reanchors_without_jump() {
        let mut t = ContentTransform::new(400, 300, 200, 150, Q16_ONE, Q16_ONE * 4);
        t.update_gesture(1, 60, 50, Q16_ONE);
        t.update_gesture(1, 40, 30, Q16_ONE);
        let pan_before = t.pan_px();

        // Switch to two fingers at a new pinch center; must re-anchor without jumping.
        t.update_gesture(2, 120, 80, Q16_ONE * 2);
        assert_eq!(t.pan_px(), pan_before);
        assert_eq!(t.scale_q16(), Q16_ONE);

        let (anchor_cx, anchor_cy) = t.screen_to_content_px(120, 80);
        t.update_gesture(2, 120, 80, Q16_ONE * 2);
        let (sx, sy) = t.content_to_screen_px(anchor_cx, anchor_cy);
        assert!((sx - 120).abs() <= 1 && (sy - 80).abs() <= 1);
    }

    #[test]
    fn scale_and_negative_pan_are_clamped() {
        let mut t = ContentTransform::new(400, 300, 200, 150, Q16_ONE / 2, Q16_ONE * 4);
        t.zoom_at(100, 75, Q16_ONE * 16);
        assert_eq!(t.scale_q16(), Q16_ONE * 4);

        t.zoom_at(100, 75, Q16_ONE / 16);
        assert_eq!(t.scale_q16(), Q16_ONE / 2);

        // At scale 1.0, valid negative pan is [viewport - content, 0] = [-200..0, -150..0].
        t.zoom_at(0, 0, Q16_ONE);
        t.pan_by(-500, -500);
        assert_eq!(t.pan_px(), (-200, -150));

        t.pan_by(500, 500);
        assert_eq!(t.pan_px(), (0, 0));
    }

    #[test]
    fn inverse_hit_test_matches_transformed_rect() {
        let mut t = ContentTransform::new(400, 300, 200, 150, Q16_ONE, Q16_ONE * 4);
        t.pan_by(-40, -20);
        t.zoom_at(100, 75, Q16_ONE * 2);

        let target = IRect::new(120, 80, 20, 20);
        let (sx, sy) = t.content_to_screen_px(130, 90);
        assert!(t.hit_test_content(target, sx, sy));
        assert!(!t.hit_test_content(target, sx - 60, sy - 60));
    }
}
