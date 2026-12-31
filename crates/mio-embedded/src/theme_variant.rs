//! Inheritable control theme variants and override source tracking.
//!
//! Inspired by Godot's `Theme` type variations, this module resolves a chain of
//! `base_default -> ancestor variants -> target variant -> instance override`
//! into a fixed-size [`ResolvedVariant`] with zero heap allocation.

use crate::pixel::Color;

/// Identifier for a theme control type or semantic variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VariantId(pub u16);

/// Maximum supported inheritance chain depth (excluding the implicit default).
pub const MAX_INHERIT_DEPTH: usize = 8;

/// Origin of a resolved style property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ValueSource {
    /// Came from the caller-provided base default style.
    Default,
    /// Inherited from a parent/ancestor variant.
    BaseType(VariantId),
    /// Set directly by the target variant.
    Variant(VariantId),
    /// Overridden at the widget instance level.
    InstanceOverride,
}

/// Partial style overrides for a variant or widget instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StyleOverride {
    pub bg: Option<Color>,
    pub fg: Option<Color>,
    pub border: Option<Color>,
    pub padding: Option<u8>,
    pub font_id: Option<u8>,
}

impl StyleOverride {
    /// Empty override that inherits all properties.
    pub const EMPTY: Self = Self {
        bg: None,
        fg: None,
        border: None,
        padding: None,
        font_id: None,
    };

    #[inline]
    pub const fn with_bg(mut self, bg: Color) -> Self {
        self.bg = Some(bg);
        self
    }

    #[inline]
    pub const fn with_fg(mut self, fg: Color) -> Self {
        self.fg = Some(fg);
        self
    }

    #[inline]
    pub const fn with_border(mut self, border: Color) -> Self {
        self.border = Some(border);
        self
    }

    #[inline]
    pub const fn with_padding(mut self, padding: u8) -> Self {
        self.padding = Some(padding);
        self
    }

    #[inline]
    pub const fn with_font_id(mut self, font_id: u8) -> Self {
        self.font_id = Some(font_id);
        self
    }
}

/// Concrete resolved style properties for a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedStyle {
    pub bg: Color,
    pub fg: Color,
    pub border: Color,
    pub padding: u8,
    pub font_id: u8,
}

/// Per-field source attribution for a [`ResolvedStyle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StyleSources {
    pub bg: ValueSource,
    pub fg: ValueSource,
    pub border: ValueSource,
    pub padding: ValueSource,
    pub font_id: ValueSource,
}

impl StyleSources {
    /// All fields attributed to [`ValueSource::Default`].
    pub const DEFAULT: Self = Self {
        bg: ValueSource::Default,
        fg: ValueSource::Default,
        border: ValueSource::Default,
        padding: ValueSource::Default,
        font_id: ValueSource::Default,
    };
}

/// Definition of a theme variant node in a flat static table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VariantDef {
    pub id: VariantId,
    pub parent: Option<VariantId>,
    pub style: StyleOverride,
}

/// Fully resolved variant with final values and per-field source attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedVariant {
    pub id: VariantId,
    pub style: ResolvedStyle,
    pub sources: StyleSources,
}

/// Errors reported while validating or resolving variant inheritance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ThemeError {
    /// The requested target variant ID was not found in `defs`.
    VariantNotFound { variant: VariantId },
    /// A variant references a parent ID that does not exist in `defs`.
    MissingParent {
        variant: VariantId,
        parent: VariantId,
    },
    /// A cycle was detected in the inheritance chain.
    Cycle { variant: VariantId },
    /// The inheritance chain exceeded [`MAX_INHERIT_DEPTH`].
    DepthExceeded {
        variant: VariantId,
        max_depth: usize,
    },
    /// Two entries in `defs` share the same [`VariantId`].
    DuplicateId { variant: VariantId },
}

/// Returns the Flash byte delta for adding `variant_count` resolved variants
/// compared to a table without them.
#[inline]
pub const fn flash_delta_bytes(variant_count: usize) -> usize {
    variant_count.saturating_mul(core::mem::size_of::<ResolvedVariant>())
}

fn find_variant(defs: &[VariantDef], id: VariantId) -> Option<&VariantDef> {
    defs.iter().find(|d| d.id == id)
}

fn check_no_duplicates(defs: &[VariantDef]) -> Result<(), ThemeError> {
    for i in 0..defs.len() {
        for j in (i + 1)..defs.len() {
            if defs[i].id == defs[j].id {
                return Err(ThemeError::DuplicateId {
                    variant: defs[i].id,
                });
            }
        }
    }
    Ok(())
}

fn apply_override(
    style: &mut ResolvedStyle,
    sources: &mut StyleSources,
    ov: StyleOverride,
    source: ValueSource,
) {
    if let Some(bg) = ov.bg {
        style.bg = bg;
        sources.bg = source;
    }
    if let Some(fg) = ov.fg {
        style.fg = fg;
        sources.fg = source;
    }
    if let Some(border) = ov.border {
        style.border = border;
        sources.border = source;
    }
    if let Some(padding) = ov.padding {
        style.padding = padding;
        sources.padding = source;
    }
    if let Some(font_id) = ov.font_id {
        style.font_id = font_id;
        sources.font_id = source;
    }
}

/// Resolves `target` from `defs` using order:
/// `base_default -> ancestors (root to parent) -> target -> instance`.
pub fn resolve_variant(
    defs: &[VariantDef],
    target: VariantId,
    base_default: ResolvedStyle,
    instance: StyleOverride,
) -> Result<ResolvedVariant, ThemeError> {
    check_no_duplicates(defs)?;

    let mut chain = [VariantId(0); MAX_INHERIT_DEPTH];
    let mut chain_len = 0usize;
    let mut current = target;

    loop {
        let Some(def) = find_variant(defs, current) else {
            return Err(if chain_len == 0 {
                ThemeError::VariantNotFound { variant: target }
            } else {
                ThemeError::MissingParent {
                    variant: chain[chain_len - 1],
                    parent: current,
                }
            });
        };

        if chain[..chain_len].contains(&def.id) {
            return Err(ThemeError::Cycle { variant: def.id });
        }

        if chain_len >= MAX_INHERIT_DEPTH {
            return Err(ThemeError::DepthExceeded {
                variant: target,
                max_depth: MAX_INHERIT_DEPTH,
            });
        }

        chain[chain_len] = def.id;
        chain_len += 1;

        match def.parent {
            Some(parent) => current = parent,
            None => break,
        }
    }

    let mut style = base_default;
    let mut sources = StyleSources::DEFAULT;

    // Apply from root ancestor (chain_len - 1) down to target (0).
    for i in (0..chain_len).rev() {
        let id = chain[i];
        let def = find_variant(defs, id).expect("validated variant id");
        let source = if i == 0 {
            ValueSource::Variant(id)
        } else {
            ValueSource::BaseType(id)
        };
        apply_override(&mut style, &mut sources, def.style, source);
    }

    apply_override(
        &mut style,
        &mut sources,
        instance,
        ValueSource::InstanceOverride,
    );

    Ok(ResolvedVariant {
        id: target,
        style,
        sources,
    })
}

/// Resolves all variants in `defs` into `out`, returning the number written.
pub fn resolve_all_into(
    defs: &[VariantDef],
    base_default: ResolvedStyle,
    out: &mut [ResolvedVariant],
) -> Result<usize, ThemeError> {
    check_no_duplicates(defs)?;
    let count = defs.len().min(out.len());
    for i in 0..count {
        out[i] = resolve_variant(defs, defs[i].id, base_default, StyleOverride::EMPTY)?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAY: Color = Color::rgb(128, 128, 128);
    const BLUE: Color = Color::rgb(30, 100, 220);
    const RED: Color = Color::rgb(220, 40, 40);
    const YELLOW: Color = Color::rgb(240, 200, 40);

    const BASE_DEFAULT: ResolvedStyle = ResolvedStyle {
        bg: Color::BLACK,
        fg: Color::WHITE,
        border: GRAY,
        padding: 4,
        font_id: 1,
    };

    const BUTTON: VariantId = VariantId(1);
    const DANGER_BUTTON: VariantId = VariantId(2);
    const SUBTLE_DANGER: VariantId = VariantId(3);

    #[test]
    fn danger_button_inherits_padding_and_font() {
        let defs = [
            VariantDef {
                id: BUTTON,
                parent: None,
                style: StyleOverride::EMPTY
                    .with_bg(BLUE)
                    .with_padding(8)
                    .with_font_id(2),
            },
            VariantDef {
                id: DANGER_BUTTON,
                parent: Some(BUTTON),
                style: StyleOverride::EMPTY.with_bg(RED),
            },
        ];

        let resolved =
            resolve_variant(&defs, DANGER_BUTTON, BASE_DEFAULT, StyleOverride::EMPTY).unwrap();
        assert_eq!(resolved.style.bg, RED);
        assert_eq!(resolved.style.padding, 8);
        assert_eq!(resolved.style.font_id, 2);
        assert_eq!(resolved.style.fg, Color::WHITE);
        assert_eq!(resolved.sources.bg, ValueSource::Variant(DANGER_BUTTON));
        assert_eq!(resolved.sources.padding, ValueSource::BaseType(BUTTON));
        assert_eq!(resolved.sources.font_id, ValueSource::BaseType(BUTTON));
        assert_eq!(resolved.sources.fg, ValueSource::Default);
    }

    #[test]
    fn deep_override_and_instance_override_sources() {
        let defs = [
            VariantDef {
                id: BUTTON,
                parent: None,
                style: StyleOverride::EMPTY
                    .with_bg(BLUE)
                    .with_padding(8)
                    .with_font_id(2),
            },
            VariantDef {
                id: DANGER_BUTTON,
                parent: Some(BUTTON),
                style: StyleOverride::EMPTY
                    .with_bg(RED)
                    .with_border(RED),
            },
            VariantDef {
                id: SUBTLE_DANGER,
                parent: Some(DANGER_BUTTON),
                style: StyleOverride::EMPTY.with_fg(YELLOW),
            },
        ];

        let instance = StyleOverride::EMPTY.with_padding(12);
        let resolved = resolve_variant(&defs, SUBTLE_DANGER, BASE_DEFAULT, instance).unwrap();
        assert_eq!(resolved.style.bg, RED);
        assert_eq!(resolved.style.fg, YELLOW);
        assert_eq!(resolved.style.padding, 12);
        assert_eq!(resolved.style.font_id, 2);
        assert_eq!(resolved.sources.bg, ValueSource::BaseType(DANGER_BUTTON));
        assert_eq!(resolved.sources.fg, ValueSource::Variant(SUBTLE_DANGER));
        assert_eq!(resolved.sources.padding, ValueSource::InstanceOverride);
        assert_eq!(resolved.sources.font_id, ValueSource::BaseType(BUTTON));
    }

    #[test]
    fn missing_parent_is_diagnosed() {
        let defs = [VariantDef {
            id: DANGER_BUTTON,
            parent: Some(BUTTON),
            style: StyleOverride::EMPTY.with_bg(RED),
        }];
        assert_eq!(
            resolve_variant(&defs, DANGER_BUTTON, BASE_DEFAULT, StyleOverride::EMPTY),
            Err(ThemeError::MissingParent {
                variant: DANGER_BUTTON,
                parent: BUTTON,
            })
        );
    }

    #[test]
    fn cycle_is_diagnosed() {
        let defs = [
            VariantDef {
                id: BUTTON,
                parent: Some(DANGER_BUTTON),
                style: StyleOverride::EMPTY,
            },
            VariantDef {
                id: DANGER_BUTTON,
                parent: Some(BUTTON),
                style: StyleOverride::EMPTY,
            },
        ];
        assert_eq!(
            resolve_variant(&defs, BUTTON, BASE_DEFAULT, StyleOverride::EMPTY),
            Err(ThemeError::Cycle { variant: BUTTON })
        );
    }

    #[test]
    fn flash_delta_is_reported() {
        assert_eq!(
            flash_delta_bytes(3),
            3 * core::mem::size_of::<ResolvedVariant>()
        );
    }
}
