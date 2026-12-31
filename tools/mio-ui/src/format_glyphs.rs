//! Derive required dynamic glyph sets from runtime format declarations.
//!
//! Static UI text collection misses runtime-formatted characters such as minus
//! signs, decimal separators, units, and overflow markers. This module turns
//! declarative [`FormatSpec`] entries into a deduplicated character set with
//! per-character origin tracking, while refusing to report complete coverage
//! for unbounded numeric inputs that lack an explicit fallback range.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

fn default_decimal_separator() -> char {
    '.'
}

/// Declarative specification for a runtime-formatted value.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct FormatSpec {
    /// Logical identifier used in origin labels and diagnostics.
    pub id: String,
    /// Inclusive lower bound. `None` or non-finite marks the input as unbounded.
    #[serde(default)]
    pub min: Option<f64>,
    /// Inclusive upper bound. `None` or non-finite marks the input as unbounded.
    #[serde(default)]
    pub max: Option<f64>,
    /// Number of fractional digits formatted after the decimal separator.
    #[serde(default)]
    pub precision: u8,
    /// Decimal separator character (defaults to `'.'`; e.g. `','` for localized formats).
    #[serde(default = "default_decimal_separator")]
    pub decimal_separator: char,
    /// Optional thousands grouping separator (e.g. `','` or `' '`).
    #[serde(default)]
    pub grouping_separator: Option<char>,
    /// Optional unit string appended after the number (e.g. `"°C"`, `"%"`).
    #[serde(default)]
    pub unit: Option<String>,
    /// Optional prefix string prepended before the number.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Optional suffix string appended after the unit.
    #[serde(default)]
    pub suffix: Option<String>,
    /// Whether positive numbers explicitly display a `'+'` sign.
    #[serde(default)]
    pub show_plus: bool,
    /// Special runtime strings such as overflow or error markers (`"OVF"`, `"ERR"`, `"--"`).
    #[serde(default)]
    pub special_values: Vec<String>,
    /// Explicit fallback character set required when `min` or `max` is unbounded.
    #[serde(default)]
    pub fallback_range: Option<String>,
}

/// Diagnostic emitted when an unbounded format spec lacks an explicit fallback range.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FallbackRequirement {
    pub spec_id: String,
    pub reason: String,
}

/// Result of deriving required glyphs from a set of [`FormatSpec`] entries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FormatGlyphReport {
    /// Sorted, deduplicated string of all required characters.
    pub chars: String,
    /// Mapping from each required character to its sorted origin labels (`"<id>:<kind>"`).
    pub origins: BTreeMap<char, Vec<String>>,
    /// `true` only when every unbounded input declares an explicit `fallback_range`.
    pub complete: bool,
    /// Missing fallback declarations for unbounded inputs.
    pub fallback_requirements: Vec<FallbackRequirement>,
}

impl FormatGlyphReport {
    /// Returns `true` if every character in `text` is present in the derived glyph set.
    #[allow(dead_code)]
    pub fn covers(&self, text: &str) -> bool {
        text.chars().all(|ch| self.origins.contains_key(&ch))
    }
}

fn add_char(origins: &mut BTreeMap<char, BTreeSet<String>>, ch: char, source: String) {
    origins.entry(ch).or_default().insert(source);
}

fn add_str(origins: &mut BTreeMap<char, BTreeSet<String>>, text: &str, source: &str) {
    for ch in text.chars() {
        add_char(origins, ch, source.to_string());
    }
}

/// Derive the required dynamic glyph set and per-character origins for `specs`.
#[allow(dead_code)]
pub fn derive_format_glyphs(specs: &[FormatSpec]) -> FormatGlyphReport {
    let mut origins: BTreeMap<char, BTreeSet<String>> = BTreeMap::new();
    let mut fallback_requirements: Vec<FallbackRequirement> = Vec::new();

    for spec in specs {
        let min_bounded = matches!(spec.min, Some(v) if v.is_finite());
        let max_bounded = matches!(spec.max, Some(v) if v.is_finite());
        let is_bounded = min_bounded && max_bounded;

        if !is_bounded {
            match spec.fallback_range.as_deref() {
                Some(fallback) if !fallback.is_empty() => {
                    add_str(&mut origins, fallback, &format!("{}:fallback", spec.id));
                }
                _ => {
                    fallback_requirements.push(FallbackRequirement {
                        spec_id: spec.id.clone(),
                        reason: "unbounded numeric range requires an explicit fallback_range"
                            .to_string(),
                    });
                }
            }
        }

        // Digits 0..=9 are conservatively included for any numeric format.
        add_str(&mut origins, "0123456789", &format!("{}:digits", spec.id));

        // Sign characters: '-' when negative values are possible or lower bound is unknown.
        let may_be_negative = match spec.min {
            Some(v) if v.is_finite() => v < 0.0,
            _ => true,
        };
        if may_be_negative {
            add_char(&mut origins, '-', format!("{}:sign", spec.id));
        }
        if spec.show_plus {
            add_char(&mut origins, '+', format!("{}:sign", spec.id));
        }

        // Decimal separator when fractional digits are requested.
        if spec.precision > 0 {
            add_char(
                &mut origins,
                spec.decimal_separator,
                format!("{}:decimal", spec.id),
            );
        }

        // Optional grouping separator.
        if let Some(sep) = spec.grouping_separator {
            add_char(&mut origins, sep, format!("{}:grouping", spec.id));
        }

        if let Some(ref prefix) = spec.prefix {
            add_str(&mut origins, prefix, &format!("{}:prefix", spec.id));
        }
        if let Some(ref unit) = spec.unit {
            add_str(&mut origins, unit, &format!("{}:unit", spec.id));
        }
        if let Some(ref suffix) = spec.suffix {
            add_str(&mut origins, suffix, &format!("{}:suffix", spec.id));
        }
        for special in &spec.special_values {
            add_str(&mut origins, special, &format!("{}:special", spec.id));
        }
    }

    let chars: String = origins.keys().copied().collect();
    let origins_vec = origins
        .into_iter()
        .map(|(ch, srcs)| (ch, srcs.into_iter().collect()))
        .collect();

    FormatGlyphReport {
        chars,
        origins: origins_vec,
        complete: fallback_requirements.is_empty(),
        fallback_requirements,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounded_spec(id: &str, min: f64, max: f64) -> FormatSpec {
        FormatSpec {
            id: id.to_string(),
            min: Some(min),
            max: Some(max),
            precision: 0,
            decimal_separator: '.',
            grouping_separator: None,
            unit: None,
            prefix: None,
            suffix: None,
            show_plus: false,
            special_values: Vec::new(),
            fallback_range: None,
        }
    }

    #[test]
    fn derives_negative_temp_overflow_percent_and_localized_decimal() {
        let mut temp = bounded_spec("temp_c", -40.0, 125.0);
        temp.precision = 1;
        temp.unit = Some("°C".to_string());
        temp.special_values = vec!["OVF".to_string(), "--".to_string()];

        let mut pct = bounded_spec("battery", 0.0, 100.0);
        pct.unit = Some("%".to_string());

        let mut local = bounded_spec("pressure_eu", 0.0, 10_000.0);
        local.precision = 2;
        local.decimal_separator = ',';
        local.grouping_separator = Some(' ');
        local.unit = Some("kPa".to_string());

        let report = derive_format_glyphs(&[temp, pct, local]);
        assert!(report.complete);
        assert!(report.fallback_requirements.is_empty());

        for sample in ["-12.5°C", "OVF", "--", "100%", "1 013,25kPa"] {
            assert!(
                report.covers(sample),
                "derived glyph set {:?} did not cover sample {:?}",
                report.chars,
                sample
            );
        }

        assert!(report.origins[&'-'].contains(&"temp_c:sign".to_string()));
        assert!(report.origins[&'°'].contains(&"temp_c:unit".to_string()));
        assert!(report.origins[&'O'].contains(&"temp_c:special".to_string()));
        assert!(report.origins[&'%'].contains(&"battery:unit".to_string()));
        assert!(report.origins[&','].contains(&"pressure_eu:decimal".to_string()));
        assert!(report.origins[&' '].contains(&"pressure_eu:grouping".to_string()));
    }

    #[test]
    fn unbounded_input_requires_fallback_range() {
        let mut unbounded = bounded_spec("raw_sensor", 0.0, 0.0);
        unbounded.min = None;
        unbounded.max = None;

        let report = derive_format_glyphs(&[unbounded.clone()]);
        assert!(!report.complete);
        assert_eq!(report.fallback_requirements.len(), 1);
        assert_eq!(report.fallback_requirements[0].spec_id, "raw_sensor");

        // Providing an explicit fallback range satisfies completeness and tracks origin.
        unbounded.fallback_range = Some("?!".to_string());
        let resolved = derive_format_glyphs(&[unbounded]);
        assert!(resolved.complete);
        assert!(resolved.fallback_requirements.is_empty());
        assert!(resolved.covers("?"));
        assert!(resolved.origins[&'?'].contains(&"raw_sensor:fallback".to_string()));
    }

    #[test]
    fn non_negative_bounded_range_omits_minus_sign() {
        let pct = bounded_spec("pct", 0.0, 100.0);
        let report = derive_format_glyphs(&[pct]);
        assert!(report.complete);
        assert!(!report.origins.contains_key(&'-'));
    }
}
