//! `#![no_std]`, zero-heap modifier-chain layout and hit-test contract.
//!
//! Inspired by Jetpack Compose constraint modifiers: ordering of [`Modifier::Size`],
//! [`Modifier::Padding`], [`Modifier::Clip`], and [`Modifier::Clickable`] determines the
//! measured outer bounds, inner content bounds, effective clip rectangle, and clickable
//! hit-test area.
//!
//! Both runtime interpretation ([`resolve_modifiers`]) and compile-time/static expansion
//! ([`expand_modifiers`]) share the exact same `const fn` evaluation logic.

use crate::IRect;

/// Incoming parent constraints for a modifier chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ModifierConstraints {
    pub max_width: i32,
    pub max_height: i32,
}

impl ModifierConstraints {
    /// Creates constraints with maximum width and height in physical pixels.
    #[inline]
    pub const fn new(max_width: i32, max_height: i32) -> Self {
        Self {
            max_width,
            max_height,
        }
    }
}

/// A single layout/interaction modifier step evaluated in order from outside to inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Modifier {
    /// Clamps the current available region to at most `(width, height)`.
    Size { width: i32, height: i32 },
    /// Insets the current region by `(left, top, right, bottom)` pixels.
    Padding {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    },
    /// Intersects the active clip region with the current bounds at this position in the chain.
    Clip,
    /// Records the clickable hit-test region from the current bounds (intersected with any active clip).
    Clickable,
}

impl Modifier {
    /// Creates a [`Modifier::Size`] step.
    #[inline]
    pub const fn size(width: i32, height: i32) -> Self {
        Self::Size { width, height }
    }

    /// Creates a uniform [`Modifier::Padding`] step.
    #[inline]
    pub const fn padding(all: i32) -> Self {
        Self::Padding {
            left: all,
            top: all,
            right: all,
            bottom: all,
        }
    }

    /// Creates an asymmetric [`Modifier::Padding`] step.
    #[inline]
    pub const fn padding_edges(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self::Padding {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// Validation error returned when a modifier chain contains invalid dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ModifierError {
    NegativeConstraints {
        max_width: i32,
        max_height: i32,
    },
    NegativeSize {
        width: i32,
        height: i32,
    },
    NegativePadding {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    },
}

/// Resolved layout, clip, and hit-test contract produced by evaluating a modifier chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ModifierLayout {
    pub outer: IRect,
    pub content: IRect,
    pub clip: Option<IRect>,
    pub hit: Option<IRect>,
    pub measured_width: i32,
    pub measured_height: i32,
}

impl ModifierLayout {
    /// Returns `true` if physical pixel `(x, y)` hits the clickable region.
    #[inline]
    pub const fn hit_test(&self, x: i32, y: i32) -> bool {
        match self.hit {
            Some(rect) => rect.contains(x, y),
            None => false,
        }
    }
}

#[inline]
const fn min_i32(a: i32, b: i32) -> i32 {
    if a < b { a } else { b }
}

/// Evaluates a slice of [`Modifier`] steps from outside to inside.
///
/// Works in both `const` and runtime contexts with zero heap allocation.
pub const fn resolve_modifiers(
    origin_x: i32,
    origin_y: i32,
    constraints: ModifierConstraints,
    modifiers: &[Modifier],
) -> Result<ModifierLayout, ModifierError> {
    if constraints.max_width < 0 || constraints.max_height < 0 {
        return Err(ModifierError::NegativeConstraints {
            max_width: constraints.max_width,
            max_height: constraints.max_height,
        });
    }

    let mut cur_x = origin_x;
    let mut cur_y = origin_y;
    let mut cur_w = constraints.max_width;
    let mut cur_h = constraints.max_height;

    let mut pad_x: i32 = 0;
    let mut pad_y: i32 = 0;
    let mut clip: Option<IRect> = None;
    let mut hit: Option<IRect> = None;

    let mut i = 0;
    while i < modifiers.len() {
        match modifiers[i] {
            Modifier::Size { width, height } => {
                if width < 0 || height < 0 {
                    return Err(ModifierError::NegativeSize { width, height });
                }
                cur_w = min_i32(width, cur_w);
                cur_h = min_i32(height, cur_h);
            }
            Modifier::Padding {
                left,
                top,
                right,
                bottom,
            } => {
                if left < 0 || top < 0 || right < 0 || bottom < 0 {
                    return Err(ModifierError::NegativePadding {
                        left,
                        top,
                        right,
                        bottom,
                    });
                }
                let inset_l = min_i32(left, cur_w);
                let inset_t = min_i32(top, cur_h);
                let h_sum = left.saturating_add(right);
                let v_sum = top.saturating_add(bottom);
                cur_x = cur_x.saturating_add(inset_l);
                cur_y = cur_y.saturating_add(inset_t);
                cur_w = cur_w.saturating_sub(h_sum);
                if cur_w < 0 {
                    cur_w = 0;
                }
                cur_h = cur_h.saturating_sub(v_sum);
                if cur_h < 0 {
                    cur_h = 0;
                }
                pad_x = pad_x.saturating_add(h_sum);
                pad_y = pad_y.saturating_add(v_sum);
            }
            Modifier::Clip => {
                let rect = if cur_w <= 0 || cur_h <= 0 {
                    IRect::EMPTY
                } else {
                    IRect::new(cur_x, cur_y, cur_w, cur_h)
                };
                clip = Some(match clip {
                    Some(prev) => prev.intersect(rect),
                    None => rect,
                });
            }
            Modifier::Clickable => {
                let rect = if cur_w <= 0 || cur_h <= 0 {
                    IRect::EMPTY
                } else {
                    IRect::new(cur_x, cur_y, cur_w, cur_h)
                };
                hit = Some(match clip {
                    Some(c) => c.intersect(rect),
                    None => rect,
                });
            }
        }
        i += 1;
    }

    let measured_width = min_i32(cur_w.saturating_add(pad_x), constraints.max_width);
    let measured_height = min_i32(cur_h.saturating_add(pad_y), constraints.max_height);
    let outer = IRect::new(origin_x, origin_y, measured_width, measured_height);
    let content = IRect::new(cur_x, cur_y, cur_w, cur_h);

    Ok(ModifierLayout {
        outer,
        content,
        clip,
        hit,
        measured_width,
        measured_height,
    })
}

/// Statically expands a fixed-length modifier chain into a [`ModifierLayout`].
#[inline]
pub const fn expand_modifiers<const N: usize>(
    origin_x: i32,
    origin_y: i32,
    constraints: ModifierConstraints,
    modifiers: [Modifier; N],
) -> Result<ModifierLayout, ModifierError> {
    resolve_modifiers(origin_x, origin_y, constraints, &modifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARENT: ModifierConstraints = ModifierConstraints::new(100, 80);

    #[test]
    fn padding_then_size_vs_size_then_padding() {
        let pad_then_size = resolve_modifiers(
            0,
            0,
            PARENT,
            &[Modifier::padding(10), Modifier::size(40, 30), Modifier::Clickable],
        )
        .unwrap();

        let size_then_pad = resolve_modifiers(
            0,
            0,
            PARENT,
            &[Modifier::size(40, 30), Modifier::padding(10), Modifier::Clickable],
        )
        .unwrap();

        // Padding before Size: content is 40x30 at (10,10), outer expands to 60x50.
        assert_eq!(pad_then_size.measured_width, 60);
        assert_eq!(pad_then_size.measured_height, 50);
        assert_eq!(pad_then_size.outer, IRect::new(0, 0, 60, 50));
        assert_eq!(pad_then_size.content, IRect::new(10, 10, 40, 30));
        assert_eq!(pad_then_size.hit, Some(IRect::new(10, 10, 40, 30)));
        assert!(pad_then_size.hit_test(35, 15));
        assert!(!pad_then_size.hit_test(5, 5));

        // Size before Padding: outer is 40x30, content shrinks to 20x10 at (10,10).
        assert_eq!(size_then_pad.measured_width, 40);
        assert_eq!(size_then_pad.measured_height, 30);
        assert_eq!(size_then_pad.outer, IRect::new(0, 0, 40, 30));
        assert_eq!(size_then_pad.content, IRect::new(10, 10, 20, 10));
        assert_eq!(size_then_pad.hit, Some(IRect::new(10, 10, 20, 10)));
        assert!(!size_then_pad.hit_test(35, 15));
        assert!(size_then_pad.hit_test(20, 15));
    }

    #[test]
    fn huge_padding_clamps_to_parent_and_empties_content() {
        const STATIC_LAYOUT: Result<ModifierLayout, ModifierError> = expand_modifiers(
            0,
            0,
            ModifierConstraints::new(100, 80),
            [Modifier::size(40, 30), Modifier::padding(50), Modifier::Clip, Modifier::Clickable],
        );
        let dynamic_layout = resolve_modifiers(
            0,
            0,
            PARENT,
            &[Modifier::size(40, 30), Modifier::padding(50), Modifier::Clip, Modifier::Clickable],
        );

        assert_eq!(STATIC_LAYOUT, dynamic_layout);
        let layout = dynamic_layout.unwrap();
        assert_eq!(layout.measured_width, 100);
        assert_eq!(layout.measured_height, 80);
        assert!(layout.content.is_empty());
        assert_eq!(layout.clip, Some(IRect::EMPTY));
        assert_eq!(layout.hit, Some(IRect::EMPTY));
        assert!(!layout.hit_test(0, 0));
    }

    #[test]
    fn static_expansion_matches_runtime_interpreter() {
        const CHAIN: [Modifier; 4] = [
            Modifier::padding_edges(4, 6, 8, 10),
            Modifier::Clip,
            Modifier::size(50, 40),
            Modifier::Clickable,
        ];
        const STATIC_RESULT: Result<ModifierLayout, ModifierError> =
            expand_modifiers(10, 20, PARENT, CHAIN);
        let runtime_result = resolve_modifiers(10, 20, PARENT, &CHAIN);
        assert_eq!(STATIC_RESULT, runtime_result);

        let layout = runtime_result.unwrap();
        assert_eq!(layout.clip, Some(IRect::new(14, 26, 88, 64)));
        assert_eq!(layout.content, IRect::new(14, 26, 50, 40));
        assert_eq!(layout.hit, Some(IRect::new(14, 26, 50, 40)));
    }

    #[test]
    fn rejects_invalid_dimensions() {
        assert_eq!(
            resolve_modifiers(0, 0, ModifierConstraints::new(-1, 80), &[]),
            Err(ModifierError::NegativeConstraints {
                max_width: -1,
                max_height: 80,
            })
        );
        assert_eq!(
            resolve_modifiers(0, 0, PARENT, &[Modifier::size(-5, 10)]),
            Err(ModifierError::NegativeSize {
                width: -5,
                height: 10,
            })
        );
        assert_eq!(
            resolve_modifiers(0, 0, PARENT, &[Modifier::padding_edges(1, -2, 3, 4)]),
            Err(ModifierError::NegativePadding {
                left: 1,
                top: -2,
                right: 3,
                bottom: 4,
            })
        );
    }
}
