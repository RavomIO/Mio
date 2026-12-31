//! Static resource, license, buffer-budget, and CJK glyph subset checker (`mio-ui check`).

use crate::project::{BufferBudget, ProjectConfig};
use anyhow::{Context, Result};
use mio_embedded::{
    FONT_CJK_12_1BPP, FONT_CJK_15_4BPP, FONT_CJK_20_4BPP, IRect, PackedFont, ScreenTier,
    VisibilityMask,
};
use serde::Serialize;
use std::{fs, path::Path};

/// Default cross-screen matrix for layout overflow and reachability diagnostics.
#[cfg_attr(not(test), allow(dead_code))]
pub const DEFAULT_LAYOUT_SCREENS: &[(i32, i32)] = &[(128, 64), (284, 240), (320, 240)];

/// A declarative layout node evaluated across screen tiers.
#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct LayoutNodeInput {
    pub id: String,
    pub rect: IRect,
    pub visibility: VisibilityMask,
    pub interactive: bool,
    pub focusable: bool,
    /// When `true`, expected clipping or overflow is explicitly ignored.
    pub ignore_clip: bool,
}

/// A cross-screen geometry or focus-reachability diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct LayoutDiagnostic {
    pub kind: &'static str,
    pub node_id: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub tier: &'static str,
    pub rect: [i32; 4],
    pub message: String,
}

#[cfg_attr(not(test), allow(dead_code))]
fn tier_name(tier: ScreenTier) -> &'static str {
    match tier {
        ScreenTier::Compact => "compact",
        ScreenTier::Medium => "medium",
        ScreenTier::Large => "large",
    }
}

/// Checks layout nodes across a matrix of screen sizes using [`ScreenTier`] and [`VisibilityMask`].
///
/// Reports:
/// - `zero_area`: node width or height is `<= 0`
/// - `fully_clipped`: visible node does not intersect the screen at all (unless `ignore_clip`)
/// - `out_of_bounds`: visible node extends outside the screen bounds (unless `ignore_clip`)
/// - `unreachable_focus`: interactive node is not focusable
#[cfg_attr(not(test), allow(dead_code))]
pub fn check_layout_across_screens(
    nodes: &[LayoutNodeInput],
    screens: &[(i32, i32)],
) -> Vec<LayoutDiagnostic> {
    let mut diagnostics = Vec::new();
    for &(w, h) in screens {
        let screen = IRect::new(0, 0, w, h);
        let tier = ScreenTier::from_rect(screen);
        let tname = tier_name(tier);
        for node in nodes {
            if !node.visibility.matches(tier) {
                continue;
            }
            let r = node.rect;
            let rect_arr = [r.x0, r.y0, r.x1, r.y1];

            if r.width() <= 0 || r.height() <= 0 {
                diagnostics.push(LayoutDiagnostic {
                    kind: "zero_area",
                    node_id: node.id.clone(),
                    screen_width: w,
                    screen_height: h,
                    tier: tname,
                    rect: rect_arr,
                    message: format!(
                        "node '{}' has zero/negative area {:?} on {}x{} ({})",
                        node.id, rect_arr, w, h, tname
                    ),
                });
            } else if !node.ignore_clip {
                let clipped = r.intersect(screen);
                if clipped.width() <= 0 || clipped.height() <= 0 {
                    diagnostics.push(LayoutDiagnostic {
                        kind: "fully_clipped",
                        node_id: node.id.clone(),
                        screen_width: w,
                        screen_height: h,
                        tier: tname,
                        rect: rect_arr,
                        message: format!(
                            "node '{}' is fully clipped {:?} outside {}x{} ({})",
                            node.id, rect_arr, w, h, tname
                        ),
                    });
                } else if r.x0 < screen.x0
                    || r.y0 < screen.y0
                    || r.x1 > screen.x1
                    || r.y1 > screen.y1
                {
                    diagnostics.push(LayoutDiagnostic {
                        kind: "out_of_bounds",
                        node_id: node.id.clone(),
                        screen_width: w,
                        screen_height: h,
                        tier: tname,
                        rect: rect_arr,
                        message: format!(
                            "node '{}' overflows bounds {:?} on {}x{} ({})",
                            node.id, rect_arr, w, h, tname
                        ),
                    });
                }
            }

            if node.interactive && !node.focusable {
                diagnostics.push(LayoutDiagnostic {
                    kind: "unreachable_focus",
                    node_id: node.id.clone(),
                    screen_width: w,
                    screen_height: h,
                    tier: tname,
                    rect: rect_arr,
                    message: format!(
                        "interactive node '{}' has no reachable focus {:?} on {}x{} ({})",
                        node.id, rect_arr, w, h, tname
                    ),
                });
            }
        }
    }
    diagnostics
}

#[derive(Debug, Clone, Serialize)]
pub struct MissingGlyph {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub ch: char,
    pub codepoint: String,
    pub literal: String,
    pub remedy: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub schema_version: u32,
    pub command: &'static str,
    pub status: &'static str,
    pub project: String,
    pub display: String,
    pub font: String,
    pub font_glyph_count: usize,
    pub font_rodata_bytes: usize,
    pub buffer_budget: BufferBudget,
    pub resources_ok: bool,
    pub missing_resources: Vec<String>,
    pub scanned_files: Vec<String>,
    pub missing_glyphs: Vec<MissingGlyph>,
}

fn select_font(name: &str) -> &'static PackedFont {
    match name {
        "cjk-12-1bpp" => &FONT_CJK_12_1BPP,
        "cjk-20-4bpp" => &FONT_CJK_20_4BPP,
        _ => &FONT_CJK_15_4BPP,
    }
}

fn char_is_covered(font: &PackedFont, ch: char) -> bool {
    if matches!(ch, '\n' | '\r' | '\t') || (' '..='~').contains(&ch) {
        return true;
    }
    font.lookup(ch).is_some()
}

struct ExtractedLiteral {
    line: usize,
    column: usize,
    value: String,
}

/// Extracts string and character literals from Rust source while skipping `//` and `/* ... */` comments.
fn extract_rust_literals(src: &str) -> Vec<ExtractedLiteral> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;

    let advance = |idx: &mut usize, ln: &mut usize, cl: &mut usize, chs: &[char]| -> Option<char> {
        if *idx >= chs.len() {
            return None;
        }
        let c = chs[*idx];
        *idx += 1;
        if c == '\n' {
            *ln += 1;
            *cl = 1;
        } else {
            *cl += 1;
        }
        Some(c)
    };

    while i < n {
        let start_line = line;
        let start_col = col;
        let c = chars[i];

        // Line comment `//...`
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while let Some(ch) = advance(&mut i, &mut line, &mut col, &chars) {
                if ch == '\n' {
                    break;
                }
            }
            continue;
        }

        // Nested block comment `/* ... */`
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if chars[i] == '/' && i + 1 < n && chars[i + 1] == '*' {
                    depth += 1;
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                } else if chars[i] == '*' && i + 1 < n && chars[i + 1] == '/' {
                    depth -= 1;
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                } else {
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                }
            }
            continue;
        }

        // Raw string literal `r###"..."###`
        if c == 'r' && i + 1 < n && (chars[i + 1] == '"' || chars[i + 1] == '#') {
            let mut look = i + 1;
            let mut hashes = 0usize;
            while look < n && chars[look] == '#' {
                hashes += 1;
                look += 1;
            }
            if look < n && chars[look] == '"' {
                for _ in 0..=(hashes + 1) {
                    let _ = advance(&mut i, &mut line, &mut col, &chars);
                }
                let mut val = String::new();
                while i < n {
                    if chars[i] == '"' {
                        let mut matched = true;
                        for h in 0..hashes {
                            if i + 1 + h >= n || chars[i + 1 + h] != '#' {
                                matched = false;
                                break;
                            }
                        }
                        if matched {
                            for _ in 0..=hashes {
                                let _ = advance(&mut i, &mut line, &mut col, &chars);
                            }
                            break;
                        }
                    }
                    if let Some(ch) = advance(&mut i, &mut line, &mut col, &chars) {
                        val.push(ch);
                    }
                }
                out.push(ExtractedLiteral {
                    line: start_line,
                    column: start_col,
                    value: val,
                });
                continue;
            }
        }

        // Standard string literal `"..."`
        if c == '"' {
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            let mut val = String::new();
            while let Some(ch) = advance(&mut i, &mut line, &mut col, &chars) {
                if ch == '"' {
                    break;
                }
                if ch == '\\' {
                    if let Some(esc) = advance(&mut i, &mut line, &mut col, &chars) {
                        match esc {
                            'n' => val.push('\n'),
                            'r' => val.push('\r'),
                            't' => val.push('\t'),
                            '\\' | '"' | '\'' => val.push(esc),
                            'u' if i < n && chars[i] == '{' => {
                                let _ = advance(&mut i, &mut line, &mut col, &chars);
                                let mut hex = String::new();
                                while let Some(hc) = advance(&mut i, &mut line, &mut col, &chars) {
                                    if hc == '}' {
                                        break;
                                    }
                                    hex.push(hc);
                                }
                                if let Ok(code) = u32::from_str_radix(hex.trim(), 16)
                                    && let Some(uc) = char::from_u32(code)
                                {
                                    val.push(uc);
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    val.push(ch);
                }
            }
            out.push(ExtractedLiteral {
                line: start_line,
                column: start_col,
                value: val,
            });
            continue;
        }

        // Character literal `'x'` (distinguished from Rust lifetime `'a` by closing `'`)
        if c == '\'' && i + 2 < n && chars[i + 1] != '\\' && chars[i + 2] == '\'' {
            let ch = chars[i + 1];
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            let _ = advance(&mut i, &mut line, &mut col, &chars);
            out.push(ExtractedLiteral {
                line: start_line,
                column: start_col,
                value: ch.to_string(),
            });
            continue;
        }

        let _ = advance(&mut i, &mut line, &mut col, &chars);
    }

    out
}

pub fn run_static_check(root: &Path, cfg: &ProjectConfig) -> Result<CheckReport> {
    let font = select_font(&cfg.font);
    let mut missing_resources = Vec::new();
    for required in [
        "Cargo.toml",
        "runtime/LICENSE",
        "runtime/NOTICE",
        "runtime/TRADEMARKS.md",
        "runtime/crates/mio-embedded/Cargo.toml",
        "tests/baseline.toml",
    ] {
        if !root.join(required).is_file() {
            missing_resources.push(required.to_owned());
        }
    }

    let mut scanned_files = Vec::new();
    let mut missing_glyphs = Vec::new();

    for rel in &cfg.sources {
        let path = root.join(rel);
        if !path.is_file() {
            missing_resources.push(rel.clone());
            continue;
        }
        let content = fs::read_to_string(&path)
            .with_context(|| format!("无法读取源文件 {}", path.display()))?;
        scanned_files.push(rel.clone());

        for lit in extract_rust_literals(&content) {
            for ch in lit.value.chars() {
                if !char_is_covered(font, ch) {
                    let codepoint = format!("U+{:04X}", ch as u32);
                    missing_glyphs.push(MissingGlyph {
                        file: rel.clone(),
                        line: lit.line,
                        column: lit.column,
                        ch,
                        codepoint,
                        literal: lit.value.clone(),
                        remedy: format!(
                            "将“{ch}”加入字库子集后使用 cpui-fontconv 重新生成 `{}`",
                            cfg.font
                        ),
                    });
                }
            }
        }
    }

    let resources_ok = missing_resources.is_empty();
    let ok = resources_ok && missing_glyphs.is_empty();
    Ok(CheckReport {
        schema_version: 1,
        command: "check",
        status: if ok { "ok" } else { "error" },
        project: cfg.name.clone(),
        display: cfg.display.as_str().to_owned(),
        font: cfg.font.clone(),
        font_glyph_count: font.glyphs.len(),
        font_rodata_bytes: font.data.len(),
        buffer_budget: cfg.display.buffer_budget(),
        resources_ok,
        missing_resources,
        scanned_files,
        missing_glyphs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(
        id: &str,
        rect: IRect,
        visibility: VisibilityMask,
        interactive: bool,
        focusable: bool,
        ignore_clip: bool,
    ) -> LayoutNodeInput {
        LayoutNodeInput {
            id: id.to_owned(),
            rect,
            visibility,
            interactive,
            focusable,
            ignore_clip,
        }
    }

    #[test]
    fn default_screens_cover_required_tiers() {
        assert_eq!(DEFAULT_LAYOUT_SCREENS, &[(128, 64), (284, 240), (320, 240)]);
    }

    #[test]
    fn detects_overflow_zero_area_clipped_and_unreachable_focus() {
        let nodes = vec![
            node(
                "ok_btn",
                IRect::new(4, 4, 40, 16),
                VisibilityMask::ALL,
                true,
                true,
                false,
            ),
            node(
                "zero_box",
                IRect::new(10, 10, 0, 12),
                VisibilityMask::ALL,
                false,
                false,
                false,
            ),
            node(
                "clipped_far",
                IRect::new(400, 10, 30, 12),
                VisibilityMask::ALL,
                false,
                false,
                false,
            ),
            node(
                "overflow_x",
                IRect::new(100, 10, 40, 12),
                VisibilityMask::ALL,
                false,
                false,
                false,
            ),
            node(
                "no_focus_btn",
                IRect::new(8, 24, 40, 16),
                VisibilityMask::ALL,
                true,
                false,
                false,
            ),
        ];

        let diags = check_layout_across_screens(&nodes, DEFAULT_LAYOUT_SCREENS);

        assert!(diags.iter().any(|d| d.kind == "zero_area"
            && d.node_id == "zero_box"
            && (d.screen_width, d.screen_height) == (128, 64)));
        assert!(diags.iter().any(|d| d.kind == "fully_clipped"
            && d.node_id == "clipped_far"
            && (d.screen_width, d.screen_height) == (284, 240)));
        assert!(diags.iter().any(|d| d.kind == "out_of_bounds"
            && d.node_id == "overflow_x"
            && (d.screen_width, d.screen_height) == (128, 64)
            && d.rect == [100, 10, 140, 22]));
        assert!(!diags.iter().any(|d| d.kind == "out_of_bounds"
            && d.node_id == "overflow_x"
            && (d.screen_width, d.screen_height) == (320, 240)));
        assert!(diags.iter().any(|d| d.kind == "unreachable_focus"
            && d.node_id == "no_focus_btn"
            && (d.screen_width, d.screen_height) == (320, 240)));
        assert!(!diags.iter().any(|d| d.node_id == "ok_btn"));
    }

    #[test]
    fn respects_visibility_mask_and_ignore_clip() {
        let nodes = vec![
            node(
                "medium_only_panel",
                IRect::new(150, 10, 80, 40),
                VisibilityMask::MEDIUM_AND_UP,
                false,
                false,
                false,
            ),
            node(
                "expected_clip",
                IRect::new(120, 10, 40, 20),
                VisibilityMask::ALL,
                false,
                false,
                true,
            ),
        ];

        let diags = check_layout_across_screens(&nodes, DEFAULT_LAYOUT_SCREENS);
        assert!(diags.is_empty(), "expected no diagnostics, got {diags:?}");
    }
}
