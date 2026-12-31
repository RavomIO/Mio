use anyhow::{Result, bail};
use clap::ValueEnum;
use mio_embedded::{Color, Theme};
use serde::Serialize;

pub const REPORT_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_MONO_THRESHOLD: u8 = 128;
pub const DEFAULT_MIN_RATIO: f64 = 4.5;

pub const METHOD_SUMMARY: &str = "WCAG 2.x relative luminance contrast (L1+0.05)/(L2+0.05) on sRGB; \
RGB565 quantized via 5-6-5 truncation with MSB bit replication; \
mono thresholded via BT.601 luma (0.299*R + 0.587*G + 0.114*B) >= threshold.";

pub const DISCLAIMER: &str =
    "Host-side color math simulation only; not a physical display or panel readability certification.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ThemeSelection {
    All,
    Dark,
    Light,
    Mono,
    MonoLight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<Color> for Rgb {
    fn from(c: Color) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Quantize 8-bit RGB to RGB565 and expand back to 8-bit with bit replication.
    pub const fn quantize_rgb565(self) -> Self {
        let r5 = self.r >> 3;
        let g6 = self.g >> 2;
        let b5 = self.b >> 3;
        Self {
            r: (r5 << 3) | (r5 >> 2),
            g: (g6 << 2) | (g6 >> 4),
            b: (b5 << 3) | (b5 >> 2),
        }
    }

    /// BT.601 perceived luma in 0..=255.
    pub fn luma_bt601(self) -> u8 {
        let luma = 0.299 * f64::from(self.r) + 0.587 * f64::from(self.g) + 0.114 * f64::from(self.b);
        luma.round().clamp(0.0, 255.0) as u8
    }

    /// Threshold to 1-bit monochrome (black or white) using BT.601 luma.
    pub fn to_mono(self, threshold: u8) -> Self {
        if self.luma_bt601() >= threshold {
            Self::new(255, 255, 255)
        } else {
            Self::new(0, 0, 0)
        }
    }
}

fn srgb_channel_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn relative_luminance(rgb: Rgb) -> f64 {
    0.2126 * srgb_channel_to_linear(rgb.r)
        + 0.7152 * srgb_channel_to_linear(rgb.g)
        + 0.0722 * srgb_channel_to_linear(rgb.b)
}

pub fn contrast_ratio(fg: Rgb, bg: Rgb) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

#[derive(Debug, Clone, Serialize)]
pub struct ModeSample {
    pub fg: String,
    pub bg: String,
    pub ratio: f64,
    pub low_contrast: bool,
    pub vanished: bool,
}

impl ModeSample {
    fn eval(fg: Rgb, bg: Rgb, min_ratio: f64) -> Self {
        let ratio = contrast_ratio(fg, bg);
        let vanished = fg == bg;
        Self {
            fg: fg.to_hex(),
            bg: bg.to_hex(),
            ratio: round2(ratio),
            low_contrast: ratio < min_ratio,
            vanished,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PairReport {
    pub role: &'static str,
    pub state: &'static str,
    pub original: ModeSample,
    pub rgb565: ModeSample,
    pub mono: ModeSample,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeReport {
    pub name: &'static str,
    pub source: &'static str,
    pub pairs: Vec<PairReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VanishedMarker {
    pub theme: &'static str,
    pub role: &'static str,
    pub state: &'static str,
    pub mode: &'static str,
    pub fg: String,
    pub bg: String,
    pub ratio: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContrastReport {
    pub schema_version: u32,
    pub command: &'static str,
    pub mono_threshold: u8,
    pub min_ratio: f64,
    pub method: &'static str,
    pub disclaimer: &'static str,
    pub themes: Vec<ThemeReport>,
    pub vanished_markers: Vec<VanishedMarker>,
}

/// Host-side sample light theme (mio-embedded ships DARK, MONO, and MONO_LIGHT).
pub const LIGHT_SAMPLE_THEME: Theme = Theme {
    bg: Color::from_hex(0xF8FAFC),
    surface: Color::from_hex(0xFFFFFF),
    border: Color::from_hex(0xCBD5E1),
    text: Color::from_hex(0x0F172A),
    muted_text: Color::from_hex(0x94A3B8),
    accent: Color::from_hex(0x2563EB),
    accent_text: Color::WHITE,
    bar_bg: Color::from_hex(0xE2E8F0),
    bar_fg: Color::from_hex(0x16A34A),
    warning: Color::from_hex(0xD97706),
    danger: Color::from_hex(0xDC2626),
};

fn theme_pairs(theme: &Theme) -> [(&'static str, &'static str, Color, Color); 8] {
    [
        ("text_on_bg", "normal", theme.text, theme.bg),
        ("text_on_surface", "normal", theme.text, theme.surface),
        (
            "muted_on_surface",
            "disabled",
            theme.muted_text,
            theme.surface,
        ),
        (
            "accent_text_on_accent",
            "selected",
            theme.accent_text,
            theme.accent,
        ),
        ("border_on_surface", "marker", theme.border, theme.surface),
        (
            "warning_on_surface",
            "warning",
            theme.warning,
            theme.surface,
        ),
        ("danger_on_surface", "danger", theme.danger, theme.surface),
        ("bar_fg_on_bar_bg", "active", theme.bar_fg, theme.bar_bg),
    ]
}

fn selected_themes(selection: ThemeSelection) -> Vec<(&'static str, &'static str, Theme)> {
    match selection {
        ThemeSelection::All => vec![
            ("dark", "mio_embedded::Theme::DARK", Theme::DARK),
            ("light", "mio_ui::contrast::LIGHT_SAMPLE_THEME", LIGHT_SAMPLE_THEME),
            ("mono", "mio_embedded::Theme::MONO", Theme::MONO),
            (
                "mono-light",
                "mio_embedded::Theme::MONO_LIGHT",
                Theme::MONO_LIGHT,
            ),
        ],
        ThemeSelection::Dark => vec![("dark", "mio_embedded::Theme::DARK", Theme::DARK)],
        ThemeSelection::Light => vec![(
            "light",
            "mio_ui::contrast::LIGHT_SAMPLE_THEME",
            LIGHT_SAMPLE_THEME,
        )],
        ThemeSelection::Mono => vec![("mono", "mio_embedded::Theme::MONO", Theme::MONO)],
        ThemeSelection::MonoLight => vec![(
            "mono-light",
            "mio_embedded::Theme::MONO_LIGHT",
            Theme::MONO_LIGHT,
        )],
    }
}

pub fn build_report(
    selection: ThemeSelection,
    mono_threshold: u8,
    min_ratio: f64,
) -> Result<ContrastReport> {
    if !min_ratio.is_finite() || min_ratio <= 0.0 || min_ratio > 21.0 {
        bail!("--min-ratio must be in (0, 21]");
    }

    let mut themes = Vec::new();
    let mut vanished_markers = Vec::new();

    for (name, source, theme) in selected_themes(selection) {
        let mut pairs = Vec::new();
        for (role, state, fg_color, bg_color) in theme_pairs(&theme) {
            let fg_orig = Rgb::from(fg_color);
            let bg_orig = Rgb::from(bg_color);
            let original = ModeSample::eval(fg_orig, bg_orig, min_ratio);
            let rgb565 = ModeSample::eval(
                fg_orig.quantize_rgb565(),
                bg_orig.quantize_rgb565(),
                min_ratio,
            );
            let mono = ModeSample::eval(
                fg_orig.to_mono(mono_threshold),
                bg_orig.to_mono(mono_threshold),
                min_ratio,
            );

            for (mode, sample) in [
                ("original", &original),
                ("rgb565", &rgb565),
                ("mono", &mono),
            ] {
                if sample.vanished {
                    vanished_markers.push(VanishedMarker {
                        theme: name,
                        role,
                        state,
                        mode,
                        fg: sample.fg.clone(),
                        bg: sample.bg.clone(),
                        ratio: sample.ratio,
                    });
                }
            }

            pairs.push(PairReport {
                role,
                state,
                original,
                rgb565,
                mono,
            });
        }

        themes.push(ThemeReport {
            name,
            source,
            pairs,
        });
    }

    Ok(ContrastReport {
        schema_version: REPORT_SCHEMA_VERSION,
        command: "contrast",
        mono_threshold,
        min_ratio,
        method: METHOD_SUMMARY,
        disclaimer: DISCLAIMER,
        themes,
        vanished_markers,
    })
}

pub fn format_text_report(report: &ContrastReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Mio 主题对比度与低色深可读性报告 (mono_threshold={}, min_ratio={:.2})\n",
        report.mono_threshold, report.min_ratio
    ));
    out.push_str(&format!("方法: {}\n", report.method));
    out.push_str(&format!("声明: {}\n", report.disclaimer));

    for theme in &report.themes {
        out.push_str(&format!("\n[{}] {}\n", theme.name, theme.source));
        out.push_str(&format!(
            "  {:<22} {:<9} {:<24} {:<24} {}\n",
            "role", "state", "original", "rgb565", "mono"
        ));
        for p in &theme.pairs {
            out.push_str(&format!(
                "  {:<22} {:<9} {:<24} {:<24} {}\n",
                p.role,
                p.state,
                fmt_mode(&p.original),
                fmt_mode(&p.rgb565),
                fmt_mode(&p.mono),
            ));
        }
    }

    out.push_str(&format!(
        "\n易消失状态标记 ({}):\n",
        report.vanished_markers.len()
    ));
    if report.vanished_markers.is_empty() {
        out.push_str("  (无)\n");
    } else {
        for m in &report.vanished_markers {
            out.push_str(&format!(
                "  - {} / {} [{}] ({}): {} on {} (ratio={:.2})\n",
                m.theme, m.role, m.state, m.mode, m.fg, m.bg, m.ratio
            ));
        }
    }
    out
}

fn fmt_mode(m: &ModeSample) -> String {
    let tag = if m.vanished {
        "VANISH"
    } else if m.low_contrast {
        "LOW"
    } else {
        "OK"
    };
    format!("{}/{}:{:.2}[{}]", m.fg, m.bg, m.ratio, tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wcag_contrast_known_values() {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        assert!((contrast_ratio(white, black) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(black, black) - 1.0).abs() < 0.001);
    }

    #[test]
    fn rgb565_quantization_preserves_extremes_and_truncates_midtones() {
        assert_eq!(Rgb::new(0, 0, 0).quantize_rgb565(), Rgb::new(0, 0, 0));
        assert_eq!(
            Rgb::new(255, 255, 255).quantize_rgb565(),
            Rgb::new(255, 255, 255)
        );
        // 0x10 -> r5 = 2 -> (2<<3)|(2>>2) = 16; 0x1C -> g6 = 7 -> (7<<2)|(7>>4) = 28
        let q = Rgb::new(0x10, 0x1C, 0x1A).quantize_rgb565();
        assert_eq!(q.r, 16);
        assert_eq!(q.g, 28);
        assert_eq!(q.b, 24);
    }

    #[test]
    fn mono_threshold_responds_to_custom_value() {
        let mid = Rgb::new(100, 100, 100);
        assert_eq!(mid.to_mono(128), Rgb::new(0, 0, 0));
        assert_eq!(mid.to_mono(64), Rgb::new(255, 255, 255));
    }

    #[test]
    fn build_report_includes_all_themes_and_detects_vanished_markers() {
        let report =
            build_report(ThemeSelection::All, DEFAULT_MONO_THRESHOLD, DEFAULT_MIN_RATIO).unwrap();
        assert_eq!(report.schema_version, 1);
        assert_eq!(report.command, "contrast");
        assert_eq!(report.themes.len(), 4);
        assert!(report.disclaimer.contains("not a physical display"));

        // With default threshold 128, DARK's accent (0x3B82F6, luma ~122) collapses to black
        // or border (0x364154) collapses to black on surface (0x1C222E).
        assert!(!report.vanished_markers.is_empty());
        assert!(
            report
                .vanished_markers
                .iter()
                .any(|m| m.theme == "dark" && m.role == "border_on_surface" && m.mode == "mono")
        );
    }

    #[test]
    fn build_report_rejects_invalid_min_ratio() {
        assert!(build_report(ThemeSelection::Dark, 128, 0.0).is_err());
        assert!(build_report(ThemeSelection::Dark, 128, 22.0).is_err());
        assert!(build_report(ThemeSelection::Dark, 128, f64::NAN).is_err());
    }

    #[test]
    fn json_report_contains_required_fields() {
        let report = build_report(ThemeSelection::Light, 128, 4.5).unwrap();
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["schema_version"], 1);
        assert_eq!(v["command"], "contrast");
        assert_eq!(v["mono_threshold"], 128);
        assert!(v["method"].as_str().unwrap().contains("WCAG"));
        assert!(v["disclaimer"].as_str().unwrap().contains("simulation"));
        assert_eq!(v["themes"].as_array().unwrap().len(), 1);
    }
}
