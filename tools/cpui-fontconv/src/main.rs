//! `cpui-fontconv`: Offline TTF/OTF/TTC to `#![no_std]` `1 / 2 / 4 / 8 bpp` anti-aliased
//! proportional & CJK subset font converter for `mio-embedded` (Rust equivalent of LVGL's
//! `lv_font_conv`).
//!
//! Example:
//!   cargo run -p cpui-fontconv -- \
//!     --font /path/to/HarmonyOS_Sans_SC_Bold.ttf \
//!     --size 16 --bpp 4 --hint --gamma 0.80 --name FONT_CJK_16_4BPP --ascii \
//!     --chars "嵌入式系统状态设置动画帧率确认取消" \
//!     --out my_font.rs --bin-out .
//!
//! Pixel-perfect small CJK on 1-bit OLEDs: `--bitmap-strike` copies the font's hand-hinted
//! embedded `EBDT` 1-bit strikes (e.g. Fusion Pixel Font's `*.ms.bitmap.ttf`) instead of rasterizing
//! outlines, which lose strokes at 12 px. `--size` is then the strike's pixels-per-em:
//!   cargo run -p cpui-fontconv -- --font fusion-pixel-12px-proportional-zh_hans.ms.bitmap.ttf \
//!     --size 12 --bpp 1 --bitmap-strike --name FONT_CJK_12_1BPP --ascii --chars-file chars.txt
//! Glyphs the strike lacks come from `--fallback-font` outlines; `--face-index` selects a TTC face.
//!
//! Small-size outline clarity & resource splitting:
//! - `--hint` / `--no-hint`: enable/disable TrueType/CFF hinting via `swash` (default: `--no-hint`).
//! - `--gamma <F32>`: apply a monotone alpha LUT `round(255 * (a/255)^gamma)` before packing
//!   (default: `1.0`; e.g. `0.80` darkens thin stems on light backgrounds across 1/2/4/8 bpp).
//! - `--bin-out <DIR>`: write packed glyph bytes to `<DIR>/<CONST_NAME>.bin` and emit
//!   `data: include_bytes!("...")` in the generated `.rs` instead of an inline byte array.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use swash::scale::{Render as SwashRender, ScaleContext, Source as SwashSource};
use swash::zeno::Format as SwashFormat;

#[derive(Debug, Clone)]
struct Spec {
    font_path: PathBuf,
    face_index: u32,
    px_size: f32,
    bpp: u8,
    const_name: String,
    include_ascii: bool,
    extra_chars: String,
    threshold: f32,
    bitmap_strike: bool,
    fallback_font: Option<PathBuf>,
    hint: bool,
    gamma: f32,
    bin_out_dir: Option<PathBuf>,
    char_sources: BTreeMap<char, BTreeSet<String>>,
    strict: bool,
    coverage_report: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MissingGlyph {
    ch: char,
    sources: Vec<String>,
}

fn record_chars_with_source(
    text: &str,
    source_name: &str,
    extra_chars: &mut String,
    char_sources: &mut BTreeMap<char, BTreeSet<String>>,
) {
    extra_chars.push_str(text);
    let mut line = 1usize;
    let mut col = 1usize;
    for ch in text.chars() {
        if ch == '\n' {
            line += 1;
            col = 1;
            continue;
        }
        if !ch.is_control() {
            char_sources
                .entry(ch)
                .or_default()
                .insert(format!("{source_name}:{line}:{col}"));
        }
        col += 1;
    }
}

fn format_missing_report(missing: &[MissingGlyph]) -> String {
    let mut out = String::new();
    for m in missing {
        let srcs = if m.sources.is_empty() {
            "<builtin>".to_string()
        } else {
            m.sources.join(", ")
        };
        let _ = writeln!(out, "  U+{:04X} '{}' @ {srcs}", m.ch as u32, m.ch);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GlyphEntry {
    ch: char,
    advance_x: u8,
    offset_x: i8,
    offset_y: i8,
    width: u8,
    height: u8,
    data_offset: u32,
}

#[derive(Debug, Clone)]
struct RasterizedGlyph {
    offset_x: i8,
    offset_y: i8,
    width: u8,
    height: u8,
    alphas: Vec<u8>,
}

#[derive(Debug, Clone)]
struct ConvertedFont {
    rust_src: String,
    packed_data: Vec<u8>,
    #[cfg(test)]
    line_height: u8,
    #[cfg(test)]
    ascent: u8,
    #[cfg(test)]
    bpp: u8,
    #[cfg(test)]
    glyphs: Vec<GlyphEntry>,
    #[cfg(test)]
    strike_hits: usize,
    #[cfg(test)]
    missing_glyphs: Vec<MissingGlyph>,
}

/// Builds a 256-entry alpha gamma lookup table: `a_out = round(255 * (a / 255)^gamma)`.
///
/// Guarantees exact endpoints (`0 -> 0`, `255 -> 255`) and monotonic non-decreasing values.
/// Values `< 1.0` (e.g. `0.80`) boost midtone coverage for dark-on-light stem darkening;
/// `1.0` produces the exact identity mapping.
fn build_gamma_lut(gamma: f32) -> [u8; 256] {
    assert!(
        gamma.is_finite() && gamma > 0.0,
        "gamma must be finite and > 0"
    );
    let mut lut = [0u8; 256];
    lut[0] = 0;
    lut[255] = 255;
    let g = f64::from(gamma);
    for (i, slot) in lut.iter_mut().enumerate().take(255).skip(1) {
        let norm = (i as f64) / 255.0;
        *slot = (norm.powf(g) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

fn apply_gamma_lut(alphas: &mut [u8], lut: &[u8; 256]) {
    for a in alphas {
        *a = lut[*a as usize];
    }
}

fn pack_samples(alphas: &[u8], bpp: u8, out: &mut Vec<u8>) {
    match bpp {
        8 => out.extend_from_slice(alphas),
        4 => {
            for chunk in alphas.chunks(2) {
                let a0 = (u16::from(chunk[0]) * 15 + 127) / 255;
                let a1 = if chunk.len() > 1 {
                    (u16::from(chunk[1]) * 15 + 127) / 255
                } else {
                    0
                };
                out.push(((a0 as u8) << 4) | (a1 as u8));
            }
        }
        2 => {
            for chunk in alphas.chunks(4) {
                let mut byte = 0u8;
                for (i, &a) in chunk.iter().enumerate() {
                    let q = ((u16::from(a) * 3 + 127) / 255) as u8;
                    byte |= q << (6 - i * 2);
                }
                out.push(byte);
            }
        }
        1 => {
            for chunk in alphas.chunks(8) {
                let mut byte = 0u8;
                for (i, &a) in chunk.iter().enumerate() {
                    if a >= 128 {
                        byte |= 1 << (7 - i);
                    }
                }
                out.push(byte);
            }
        }
        _ => panic!("unsupported bpp {bpp} (must be 1, 2, 4, or 8)"),
    }
}

/// Decodes an embedded 1-bit `EBDT` bitmap into 0/255 alpha samples (`width * height`).
fn decode_mono_strike(img: &ttf_parser::RasterGlyphImage<'_>) -> Option<Vec<u8>> {
    let (w, h) = (img.width as usize, img.height as usize);
    let row_bits = match img.format {
        ttf_parser::RasterImageFormat::BitmapMono => w.div_ceil(8) * 8,
        ttf_parser::RasterImageFormat::BitmapMonoPacked => w,
        _ => return None,
    };
    let mut alphas = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let bit = y * row_bits + x;
            let byte = *img.data.get(bit / 8)?;
            if (byte >> (7 - bit % 8)) & 1 != 0 {
                alphas[y * w + x] = 255;
            }
        }
    }
    Some(alphas)
}

fn rasterize_ab_glyph(
    font: &FontVec,
    scale: PxScale,
    gid: ab_glyph::GlyphId,
    ascent: i32,
) -> Option<RasterizedGlyph> {
    let glyph = gid.with_scale_and_position(scale, ab_glyph::point(0.0, ascent as f32));
    let outlined = font.outline_glyph(glyph)?;
    let bb = outlined.px_bounds();
    let gw = (bb.max.x - bb.min.x).round().max(0.0) as usize;
    let gh = (bb.max.y - bb.min.y).round().max(0.0) as usize;
    if gw == 0 || gh == 0 || gw > 255 || gh > 255 {
        return None;
    }
    let mut alphas = vec![0u8; gw * gh];
    outlined.draw(|x, y, cov| {
        let ix = x as usize;
        let iy = y as usize;
        if ix < gw && iy < gh {
            alphas[iy * gw + ix] = (cov.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    let ox = (bb.min.x.round() as i32).clamp(-128, 127) as i8;
    let oy = (bb.min.y.round() as i32).clamp(-128, 127) as i8;
    Some(RasterizedGlyph {
        offset_x: ox,
        offset_y: oy,
        width: gw as u8,
        height: gh as u8,
        alphas,
    })
}

fn rasterize_swash_hinted(
    scale_ctx: &mut ScaleContext,
    font: swash::FontRef<'_>,
    ppem: f32,
    gid: u16,
    ascent: i32,
) -> Option<RasterizedGlyph> {
    let mut scaler = scale_ctx.builder(font).size(ppem).hint(true).build();
    let img = SwashRender::new(&[SwashSource::Outline])
        .format(SwashFormat::Alpha)
        .render(&mut scaler, gid)?;
    let gw = img.placement.width as usize;
    let gh = img.placement.height as usize;
    if gw == 0 || gh == 0 || gw > 255 || gh > 255 || img.data.len() != gw * gh {
        return None;
    }
    let ox = img.placement.left.clamp(-128, 127) as i8;
    // `swash` renders outlines with `Origin::BottomLeft`, so `placement.top` is the top edge
    // above the baseline (y-up). Convert to pixels down from top of the line box.
    let oy = (ascent - img.placement.top).clamp(-128, 127) as i8;
    Some(RasterizedGlyph {
        offset_x: ox,
        offset_y: oy,
        width: gw as u8,
        height: gh as u8,
        alphas: img.data,
    })
}

/// Lexically normalizes a path (resolving `.` and `..`) without requiring it to exist on disk.
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.is_absolute() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Computes the `include_bytes!("...")` path relative to the generated `.rs` file's parent dir.
fn relative_include_path(out_rs: Option<&Path>, bin_dir: &Path, bin_filename: &str) -> String {
    let Some(out_rs) = out_rs else {
        return bin_filename.to_string();
    };
    let out_parent = out_rs
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let abs_out = normalize_path(&if out_parent.is_absolute() {
        out_parent.to_path_buf()
    } else {
        cwd.join(out_parent)
    });
    let abs_bin = normalize_path(&if bin_dir.is_absolute() {
        bin_dir.to_path_buf()
    } else {
        cwd.join(bin_dir)
    });

    let out_comps: Vec<Component<'_>> = abs_out.components().collect();
    let bin_comps: Vec<Component<'_>> = abs_bin.components().collect();

    // If roots differ (e.g. different Windows drives), fall back to the raw bin path.
    if out_comps.first() != bin_comps.first() {
        return bin_dir
            .join(bin_filename)
            .to_string_lossy()
            .replace('\\', "/");
    }

    let common = out_comps
        .iter()
        .zip(bin_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();

    let mut parts: Vec<String> = Vec::new();
    for _ in common..out_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &bin_comps[common..] {
        parts.push(comp.as_os_str().to_string_lossy().into_owned());
    }
    parts.push(bin_filename.to_string());
    parts.join("/")
}

struct FallbackData {
    raw: Vec<u8>,
    font: FontVec,
    scale: PxScale,
    swash_ppem: f32,
}

fn convert_font(
    spec: &Spec,
    emit_header: bool,
    out_rs_path: Option<&Path>,
) -> Result<ConvertedFont, String> {
    if !matches!(spec.bpp, 1 | 2 | 4 | 8) {
        return Err(format!(
            "unsupported --bpp {} (must be 1, 2, 4, or 8)",
            spec.bpp
        ));
    }
    if !spec.px_size.is_finite() || spec.px_size <= 0.0 {
        return Err(format!("bad --size {}: must be finite and > 0", spec.px_size));
    }
    if !spec.gamma.is_finite() || spec.gamma <= 0.0 {
        return Err(format!("bad --gamma {}: must be finite and > 0", spec.gamma));
    }
    if spec.bitmap_strike && spec.bpp != 1 {
        return Err("--bitmap-strike requires --bpp 1".into());
    }

    let raw = fs::read(&spec.font_path)
        .map_err(|e| format!("failed to read {}: {e}", spec.font_path.display()))?;
    let face = ttf_parser::Face::parse(&raw, spec.face_index)
        .map_err(|e| format!("failed to parse face {}: {e}", spec.face_index))?;
    let font = FontVec::try_from_vec_and_index(raw.clone(), spec.face_index)
        .map_err(|e| format!("failed to parse TTF/OTF {}: {e}", spec.font_path.display()))?;
    let swash_primary = if spec.hint {
        Some(swash::FontRef::from_index(&raw, spec.face_index as usize).ok_or_else(|| {
            format!(
                "failed to load {} face {} into swash",
                spec.font_path.display(),
                spec.face_index
            )
        })?)
    } else {
        None
    };

    let ppem = spec.px_size.round() as u16;
    let fallback_data = match &spec.fallback_font {
        Some(p) => {
            let fb_raw = fs::read(p).map_err(|e| format!("failed to read {}: {e}", p.display()))?;
            let fb_font = FontVec::try_from_vec(fb_raw.clone())
                .map_err(|e| format!("failed to parse fallback {}: {e}", p.display()))?;
            let fb_upem = fb_font.units_per_em().unwrap_or(1000.0);
            let fb_height = fb_font.height_unscaled().max(1.0);
            let (fb_scale, fb_swash_ppem) = if spec.bitmap_strike {
                (PxScale::from(spec.px_size * fb_height / fb_upem), spec.px_size)
            } else {
                (PxScale::from(spec.px_size), spec.px_size * fb_upem / fb_height)
            };
            Some(FallbackData {
                raw: fb_raw,
                font: fb_font,
                scale: fb_scale,
                swash_ppem: fb_swash_ppem,
            })
        }
        None => None,
    };
    let swash_fallback = match (&fallback_data, spec.hint) {
        (Some(fb), true) => Some(swash::FontRef::from_index(&fb.raw, 0).ok_or_else(|| {
            format!(
                "failed to load fallback font {} into swash",
                spec.fallback_font
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            )
        })?),
        _ => None,
    };

    // Collect deduplicated sorted Unicode scalar values (`BTreeSet<char>` guarantees ascending order!)
    let mut charset = BTreeSet::new();
    if spec.include_ascii {
        for c in ' '..='~' {
            charset.insert(c);
        }
    }
    for c in spec.extra_chars.chars() {
        if !c.is_control() {
            charset.insert(c);
        }
    }

    // Outline mode: `--size` is the line height (`ab_glyph::PxScale`). Strike mode: `--size` is
    // the strike's pixels-per-em, so scale outlines (advances / fallback glyphs) to the same em.
    let upem = font.units_per_em().unwrap_or(1000.0);
    let height_unscaled = font.height_unscaled().max(1.0);
    let (scale, swash_ppem) = if spec.bitmap_strike {
        (PxScale::from(spec.px_size * height_unscaled / upem), spec.px_size)
    } else {
        (PxScale::from(spec.px_size), spec.px_size * upem / height_unscaled)
    };
    let scaled = font.as_scaled(scale);
    let mut ascent = scaled.ascent().ceil().max(1.0) as i32;
    let mut descent = scaled.descent().floor().min(0.0) as i32;
    if spec.bitmap_strike {
        // Pixel fonts often declare generous vertical metrics (blank rows above the ink); size the
        // line to the strike bitmaps' real ink extents so 12px text fits 12-13px OLED rows.
        let extents = charset.iter().filter_map(|&ch| {
            let gid = ttf_parser::GlyphId(scaled.glyph_id(ch).0);
            let img = face.glyph_raster_image(gid, ppem)?;
            (img.pixels_per_em == ppem && img.height > 0)
                .then(|| (i32::from(img.y) + i32::from(img.height), i32::from(img.y)))
        });
        let (top, bottom) = extents.fold((i32::MIN, i32::MAX), |(t, b), (gt, gb)| {
            (t.max(gt), b.min(gb))
        });
        if top > bottom {
            ascent = top.max(1);
            descent = bottom.min(0);
        }
    }
    let min_line = if spec.bitmap_strike {
        1
    } else {
        spec.px_size.ceil() as i32
    };
    let line_height = (ascent - descent).max(min_line).clamp(1, 255) as u8;
    let ascent_u8 = ascent.clamp(1, 255) as u8;

    let gamma_lut = build_gamma_lut(spec.gamma);
    let mut scale_ctx = ScaleContext::new();

    let mut glyph_entries = Vec::with_capacity(charset.len());
    let mut packed_data: Vec<u8> = Vec::new();
    let mut strike_hits = 0usize;
    let mut missing_glyphs: Vec<MissingGlyph> = Vec::new();
    let total_requested = charset.len();

    for ch in charset {
        let gid = scaled.glyph_id(ch);
        let fb_gid = fallback_data.as_ref().map(|fb| fb.font.glyph_id(ch));
        let has_primary = gid.0 != 0 || ch == ' ';
        let has_fallback = fb_gid.is_some_and(|g| g.0 != 0);

        if !has_primary && !has_fallback {
            let sources = spec
                .char_sources
                .get(&ch)
                .map(|s| s.iter().cloned().collect())
                .unwrap_or_default();
            missing_glyphs.push(MissingGlyph { ch, sources });
            continue;
        }

        let primary_adv = scaled.h_advance(gid).round().clamp(1.0, 255.0) as u8;
        let data_offset = packed_data.len() as u32;

        if spec.bitmap_strike
            && has_primary
            && let Some(img) = face.glyph_raster_image(ttf_parser::GlyphId(gid.0), ppem)
            && img.pixels_per_em == ppem
        {
            if img.width == 0 || img.height == 0 {
                glyph_entries.push(GlyphEntry {
                    ch,
                    advance_x: primary_adv,
                    offset_x: 0,
                    offset_y: 0,
                    width: 0,
                    height: 0,
                    data_offset,
                });
                strike_hits += 1;
                continue;
            }
            if let Some(alphas) = decode_mono_strike(&img) {
                pack_samples(&alphas, 1, &mut packed_data);
                // `img.y` is the bitmap's bottom edge above the baseline (y-up).
                let top = ascent - (i32::from(img.y) + i32::from(img.height));
                glyph_entries.push(GlyphEntry {
                    ch,
                    advance_x: primary_adv,
                    offset_x: i32::from(img.x).clamp(-128, 127) as i8,
                    offset_y: top.clamp(-128, 127) as i8,
                    width: img.width.min(255) as u8,
                    height: img.height.min(255) as u8,
                    data_offset,
                });
                strike_hits += 1;
                continue;
            }
        }

        // Choose fallback outline when:
        // - bitmap-strike mode lacked a strike for `ch` and fallback provides `ch`, OR
        // - primary font lacks `ch` and fallback provides `ch` (both hinted and unhinted modes).
        let use_fallback = has_fallback && (spec.bitmap_strike || !has_primary);

        let (adv, raster) = if use_fallback {
            let fb = fallback_data.as_ref().expect("fallback checked above");
            let fgid = fb_gid.expect("fallback gid checked above");
            let fadv = fb
                .font
                .as_scaled(fb.scale)
                .h_advance(fgid)
                .round()
                .clamp(1.0, 255.0) as u8;
            let raster = if let Some(sfb) = swash_fallback {
                rasterize_swash_hinted(&mut scale_ctx, sfb, fb.swash_ppem, fgid.0, ascent)
            } else {
                rasterize_ab_glyph(&fb.font, fb.scale, fgid, ascent)
            };
            (fadv, raster)
        } else {
            let raster = if let Some(sp) = swash_primary {
                rasterize_swash_hinted(&mut scale_ctx, sp, swash_ppem, gid.0, ascent)
            } else {
                rasterize_ab_glyph(&font, scale, gid, ascent)
            };
            (primary_adv, raster)
        };

        if let Some(mut raster) = raster {
            apply_gamma_lut(&mut raster.alphas, &gamma_lut);
            if spec.bpp == 1 {
                for a in &mut raster.alphas {
                    *a = if (f32::from(*a) / 255.0) >= spec.threshold {
                        255
                    } else {
                        0
                    };
                }
            }
            pack_samples(&raster.alphas, spec.bpp, &mut packed_data);
            glyph_entries.push(GlyphEntry {
                ch,
                advance_x: adv,
                offset_x: raster.offset_x,
                offset_y: raster.offset_y,
                width: raster.width,
                height: raster.height,
                data_offset,
            });
            continue;
        }

        glyph_entries.push(GlyphEntry {
            ch,
            advance_x: adv,
            offset_x: 0,
            offset_y: 0,
            width: 0,
            height: 0,
            data_offset,
        });
    }

    let mut code = String::new();
    if emit_header {
        let _ = writeln!(
            code,
            "// @generated by `tools/cpui-fontconv` — `#![no_std]` zero-heap PackedFont data.\n\
             use crate::font::{{PackedFont, PackedGlyph}};\n"
        );
    }

    let name = &spec.const_name;
    let bin_filename = format!("{name}.bin");
    let include_expr = spec.bin_out_dir.as_deref().map(|bin_dir| {
        let rel = relative_include_path(out_rs_path, bin_dir, &bin_filename);
        format!("include_bytes!(\"{rel}\")")
    });

    let _ = writeln!(
        code,
        "/// `{px}px` `{bpp}-bpp` subset font ({count} glyphs, {bytes} bytes bitmap data).",
        px = spec.px_size as u32,
        bpp = spec.bpp,
        count = glyph_entries.len(),
        bytes = packed_data.len()
    );
    let _ = writeln!(code, "pub static {name}: PackedFont = PackedFont {{");
    let _ = writeln!(code, "    line_height: {line_height},");
    let _ = writeln!(code, "    ascent: {ascent_u8},");
    let _ = writeln!(code, "    bpp: {},", spec.bpp);
    let _ = writeln!(code, "    glyphs: &{name}_GLYPHS,");
    if let Some(expr) = &include_expr {
        let _ = writeln!(code, "    data: {expr},");
    } else {
        let _ = writeln!(code, "    data: &{name}_DATA,");
    }
    let _ = writeln!(code, "    kern_pairs: &[],");
    let _ = writeln!(code, "}};\n");

    let _ = writeln!(
        code,
        "static {name}_GLYPHS: [PackedGlyph; {}] = [",
        glyph_entries.len()
    );
    for g in &glyph_entries {
        let _ = writeln!(
            code,
            "    PackedGlyph {{ ch: '\\u{{{:04X}}}', advance_x: {}, offset_x: {}, offset_y: {}, width: {}, height: {}, data_offset: {} }},",
            g.ch as u32, g.advance_x, g.offset_x, g.offset_y, g.width, g.height, g.data_offset
        );
    }
    let _ = writeln!(code, "];");

    if include_expr.is_none() {
        code.push('\n');
        let _ = writeln!(code, "#[rustfmt::skip]");
        let _ = writeln!(code, "static {name}_DATA: [u8; {}] = [", packed_data.len());
        for chunk in packed_data.chunks(16) {
            code.push_str("    ");
            for (idx, &b) in chunk.iter().enumerate() {
                if idx > 0 {
                    code.push(' ');
                }
                let _ = write!(code, "0x{b:02X},");
            }
            code.push('\n');
        }
        let _ = writeln!(code, "];");
    }

    eprintln!(
        "[cpui-fontconv] Generated {name}: {}px {}-bpp (hint={}, gamma={:.2}), {} glyphs ({} from embedded bitmap strike), {} bytes bitmap (.rodata)",
        spec.px_size,
        spec.bpp,
        spec.hint,
        spec.gamma,
        glyph_entries.len(),
        strike_hits,
        packed_data.len()
    );

    if spec.coverage_report || !missing_glyphs.is_empty() {
        eprintln!(
            "[cpui-fontconv] Coverage {name}: requested={total_requested} covered={} missing={} bitmap_bytes={}",
            glyph_entries.len(),
            missing_glyphs.len(),
            packed_data.len()
        );
        if !missing_glyphs.is_empty() {
            eprint!("{}", format_missing_report(&missing_glyphs));
        }
    }

    if spec.strict && !missing_glyphs.is_empty() {
        return Err(format!(
            "strict mode: {} missing glyph(s) in {name}:\n{}",
            missing_glyphs.len(),
            format_missing_report(&missing_glyphs)
        ));
    }

    Ok(ConvertedFont {
        rust_src: code,
        packed_data,
        #[cfg(test)]
        line_height,
        #[cfg(test)]
        ascent: ascent_u8,
        #[cfg(test)]
        bpp: spec.bpp,
        #[cfg(test)]
        glyphs: glyph_entries,
        #[cfg(test)]
        strike_hits,
        #[cfg(test)]
        missing_glyphs,
    })
}

struct CliConfig {
    spec: Spec,
    out_path: Option<PathBuf>,
    append: bool,
}

fn parse_args(args: &[String]) -> Result<CliConfig, String> {
    let mut font_path: Option<PathBuf> = None;
    let mut px_size = 16.0f32;
    let mut bpp = 4u8;
    let mut const_name = String::from("CUSTOM_FONT");
    let mut include_ascii = false;
    let mut extra_chars = String::new();
    let mut threshold = 0.42f32;
    let mut out_path: Option<PathBuf> = None;
    let mut append = false;
    let mut face_index = 0u32;
    let mut bitmap_strike = false;
    let mut fallback_font: Option<PathBuf> = None;
    let mut hint = false;
    let mut gamma = 1.0f32;
    let mut bin_out_dir: Option<PathBuf> = None;
    let mut char_sources: BTreeMap<char, BTreeSet<String>> = BTreeMap::new();
    let mut strict = false;
    let mut coverage_report = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--font" if i + 1 < args.len() => {
                font_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--size" if i + 1 < args.len() => {
                px_size = args[i + 1].parse().map_err(|e| format!("bad --size: {e}"))?;
                i += 2;
            }
            "--bpp" if i + 1 < args.len() => {
                bpp = args[i + 1].parse().map_err(|e| format!("bad --bpp: {e}"))?;
                i += 2;
            }
            "--name" if i + 1 < args.len() => {
                const_name = args[i + 1].clone();
                i += 2;
            }
            "--ascii" => {
                include_ascii = true;
                i += 1;
            }
            "--chars" if i + 1 < args.len() => {
                record_chars_with_source(
                    &args[i + 1],
                    "<--chars>",
                    &mut extra_chars,
                    &mut char_sources,
                );
                i += 2;
            }
            "--chars-file" if i + 1 < args.len() => {
                let path = &args[i + 1];
                let txt = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                record_chars_with_source(&txt, path, &mut extra_chars, &mut char_sources);
                i += 2;
            }
            "--strict" => {
                strict = true;
                i += 1;
            }
            "--coverage-report" => {
                coverage_report = true;
                i += 1;
            }
            "--threshold" if i + 1 < args.len() => {
                threshold = args[i + 1]
                    .parse()
                    .map_err(|e| format!("bad --threshold: {e}"))?;
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--append" => {
                append = true;
                i += 1;
            }
            "--bitmap-strike" => {
                bitmap_strike = true;
                i += 1;
            }
            "--fallback-font" if i + 1 < args.len() => {
                fallback_font = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--face-index" if i + 1 < args.len() => {
                face_index = args[i + 1]
                    .parse()
                    .map_err(|e| format!("bad --face-index: {e}"))?;
                i += 2;
            }
            "--hint" => {
                hint = true;
                i += 1;
            }
            "--no-hint" => {
                hint = false;
                i += 1;
            }
            "--gamma" if i + 1 < args.len() => {
                gamma = args[i + 1]
                    .parse()
                    .map_err(|e| format!("bad --gamma: {e}"))?;
                if !gamma.is_finite() || gamma <= 0.0 {
                    return Err(format!("bad --gamma {gamma}: must be finite and > 0"));
                }
                i += 2;
            }
            "--bin-out" if i + 1 < args.len() => {
                bin_out_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }

    let font_path = font_path.ok_or_else(|| {
        "usage: cpui-fontconv --font <TTF/OTF> --size <PX> --bpp <1|2|4|8> --name <CONST> \
         [--ascii] [--chars <STR>] [--chars-file <FILE>] [--hint|--no-hint] [--gamma <F32>] \
         [--bitmap-strike] [--fallback-font <TTF/OTF>] [--face-index <N>] \
         [--strict] [--coverage-report] [--out <FILE.rs>] [--append] [--bin-out <DIR>]"
            .to_string()
    })?;

    Ok(CliConfig {
        spec: Spec {
            font_path,
            face_index,
            px_size,
            bpp,
            const_name,
            include_ascii,
            extra_chars,
            threshold,
            bitmap_strike,
            fallback_font,
            hint,
            gamma,
            bin_out_dir,
            char_sources,
            strict,
            coverage_report,
        },
        out_path,
        append,
    })
}

fn run_with_args(args: &[String]) -> Result<ConvertedFont, String> {
    let cfg = parse_args(args)?;
    let emit_header = if cfg.append {
        match &cfg.out_path {
            Some(path) => !path.exists(),
            None => false,
        }
    } else {
        true
    };

    let converted = convert_font(&cfg.spec, emit_header, cfg.out_path.as_deref())?;

    if let Some(bin_dir) = &cfg.spec.bin_out_dir {
        fs::create_dir_all(bin_dir)
            .map_err(|e| format!("failed to create {}: {e}", bin_dir.display()))?;
        let bin_path = bin_dir.join(format!("{}.bin", cfg.spec.const_name));
        fs::write(&bin_path, &converted.packed_data)
            .map_err(|e| format!("failed to write {}: {e}", bin_path.display()))?;
    }

    if let Some(path) = &cfg.out_path {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        if cfg.append && path.exists() {
            let mut existing = fs::read_to_string(path).map_err(|e| e.to_string())?;
            existing.push_str(&converted.rust_src);
            fs::write(path, existing).map_err(|e| e.to_string())?;
        } else {
            fs::write(path, &converted.rust_src).map_err(|e| e.to_string())?;
        }
    } else {
        print!("{}", converted.rust_src);
    }

    Ok(converted)
}

fn main() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    run_with_args(&args)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "cpui-fontconv-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn workspace_font(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/cpui-test/fonts")
            .join(name)
    }

    fn unpack_samples(packed: &[u8], count: usize, bpp: u8) -> Vec<u8> {
        let mask = ((1u16 << bpp) - 1) as u8;
        let pixels_per_byte = 8 / usize::from(bpp);
        let mut out = Vec::with_capacity(count);
        for idx in 0..count {
            let byte = packed[idx / pixels_per_byte];
            let shift = 8 - usize::from(bpp) * ((idx % pixels_per_byte) + 1);
            out.push((byte >> shift) & mask);
        }
        out
    }

    fn verify_packed_font_integrity(font: &ConvertedFont) {
        assert!(font.line_height > 0);
        assert!(font.ascent > 0);
        assert!(matches!(font.bpp, 1 | 2 | 4 | 8));

        // Glyphs MUST be strictly sorted ascending by `ch` for binary search in `PackedFont`.
        for pair in font.glyphs.windows(2) {
            assert!(
                pair[0].ch < pair[1].ch,
                "glyphs not sorted: {:?} >= {:?}",
                pair[0].ch,
                pair[1].ch
            );
        }

        // Every glyph's data_offset + byte_len must match contiguous packed_data slices.
        let mut cursor = 0usize;
        for g in &font.glyphs {
            assert_eq!(g.data_offset as usize, cursor);
            let bits = usize::from(g.width) * usize::from(g.height) * usize::from(font.bpp);
            let byte_len = bits.div_ceil(8);
            assert!(cursor + byte_len <= font.packed_data.len());
            cursor += byte_len;
        }
        assert_eq!(cursor, font.packed_data.len());
    }

    #[test]
    fn pack_samples_all_bpps_exact() {
        // 8 bpp: lossless copy
        let samples_8 = [0u8, 1, 64, 127, 128, 200, 255];
        let mut out = Vec::new();
        pack_samples(&samples_8, 8, &mut out);
        assert_eq!(out, samples_8);

        // 4 bpp: MSB-first nibble packing, odd length zero-padded
        // 0 -> 0, 85 -> 5, 170 -> 10 (0xA), 255 -> 15 (0xF), 128 -> (128*15+127)/255 = 8
        let samples_4 = [0u8, 85, 170, 255, 128];
        out.clear();
        pack_samples(&samples_4, 4, &mut out);
        assert_eq!(out, [0x05, 0xAF, 0x80]);
        assert_eq!(unpack_samples(&out, samples_4.len(), 4), [0, 5, 10, 15, 8]);

        // 2 bpp: MSB-first 4 pixels/byte, non-multiple-of-4 zero-padded
        // 0 -> 0, 85 -> 1, 170 -> 2, 255 -> 3, 200 -> (200*3+127)/255 = 2
        let samples_2 = [0u8, 85, 170, 255, 200];
        out.clear();
        pack_samples(&samples_2, 2, &mut out);
        // Byte 0: 00_01_10_11 = 0x1B; Byte 1: 10_00_00_00 = 0x80
        assert_eq!(out, [0x1B, 0x80]);
        assert_eq!(unpack_samples(&out, samples_2.len(), 2), [0, 1, 2, 3, 2]);

        // 1 bpp: MSB-first 8 pixels/byte, threshold >= 128
        let samples_1 = [0u8, 127, 128, 255, 0, 255, 0, 128, 255];
        out.clear();
        pack_samples(&samples_1, 1, &mut out);
        // Byte 0: 0011_0101 = 0x35; Byte 1: 1000_0000 = 0x80
        assert_eq!(out, [0x35, 0x80]);
        assert_eq!(
            unpack_samples(&out, samples_1.len(), 1),
            [0, 0, 1, 1, 0, 1, 0, 1, 1]
        );
    }

    #[test]
    fn gamma_lut_identity_and_darkening_monotone() {
        let id = build_gamma_lut(1.0);
        for (i, &v) in id.iter().enumerate() {
            assert_eq!(v, i as u8, "gamma=1.0 must be identity at {i}");
        }

        let dark = build_gamma_lut(0.80);
        assert_eq!(dark[0], 0);
        assert_eq!(dark[255], 255);
        for i in 0..255 {
            assert!(
                dark[i] <= dark[i + 1],
                "gamma=0.80 LUT not monotone at {i}: {} > {}",
                dark[i],
                dark[i + 1]
            );
        }
        for (i, &v) in dark.iter().enumerate() {
            assert!(
                v >= i as u8,
                "gamma=0.80 must boost coverage: lut[{i}] = {v} < {i}"
            );
        }
        // Check midtone formula explicitly: round(255 * (128/255)^0.80) == 147
        assert_eq!(dark[128], 147);
        assert!(dark[64] > 64);
        assert!(dark[192] > 192);

        // Lightening gamma (> 1.0) also preserves endpoints and monotonicity
        let light = build_gamma_lut(1.5);
        assert_eq!(light[0], 0);
        assert_eq!(light[255], 255);
        for i in 0..255 {
            assert!(light[i] <= light[i + 1]);
            assert!(light[i] <= i as u8);
        }
    }

    #[test]
    fn gamma_boosts_packed_samples_across_all_bpps() {
        let raw = [0u8, 40, 80, 110, 128, 160, 210, 255];
        let lut = build_gamma_lut(0.80);
        let mut boosted = raw;
        apply_gamma_lut(&mut boosted, &lut);

        for bpp in [1u8, 2, 4, 8] {
            let mut packed_linear = Vec::new();
            let mut packed_boosted = Vec::new();
            pack_samples(&raw, bpp, &mut packed_linear);
            pack_samples(&boosted, bpp, &mut packed_boosted);

            let u_lin = unpack_samples(&packed_linear, raw.len(), bpp);
            let u_boo = unpack_samples(&packed_boosted, raw.len(), bpp);
            for (l, b) in u_lin.iter().zip(u_boo.iter()) {
                assert!(b >= l, "bpp={bpp}: boosted {b} < linear {l}");
            }
            assert!(
                u_boo.iter().map(|&v| u32::from(v)).sum::<u32>()
                    > u_lin.iter().map(|&v| u32::from(v)).sum::<u32>(),
                "bpp={bpp}: gamma=0.80 should increase total quantized alpha"
            );
        }
    }

    #[test]
    fn hinted_rasterization_with_bundled_ttf_and_gamma() {
        let inter = workspace_font("Inter-Regular.ttf");
        assert!(inter.is_file(), "expected bundled font {}", inter.display());

        let base_spec = |hint: bool, gamma: f32| Spec {
            font_path: inter.clone(),
            face_index: 0,
            px_size: 13.0,
            bpp: 4,
            const_name: "INTER_13".into(),
            include_ascii: true,
            extra_chars: String::new(),
            threshold: 0.42,
            bitmap_strike: false,
            fallback_font: None,
            hint,
            gamma,
            bin_out_dir: None,
            char_sources: BTreeMap::new(),
            strict: false,
            coverage_report: false,
        };

        let unhinted = convert_font(&base_spec(false, 1.0), true, None).expect("unhinted");
        let hinted = convert_font(&base_spec(true, 1.0), true, None).expect("hinted");
        let hinted_dark = convert_font(&base_spec(true, 0.80), true, None).expect("hinted+gamma");

        verify_packed_font_integrity(&unhinted);
        verify_packed_font_integrity(&hinted);
        verify_packed_font_integrity(&hinted_dark);

        assert_eq!(unhinted.glyphs.len(), hinted.glyphs.len());
        assert_eq!(hinted.glyphs.len(), hinted_dark.glyphs.len());
        assert!(hinted.glyphs.len() >= 90);
        assert!(!hinted.packed_data.is_empty());

        // Hinting changes rasterized output compared to unhinted ab_glyph outlines.
        assert_ne!(unhinted.packed_data, hinted.packed_data);

        // Dark-on-light gamma=0.80 boosts total 4-bpp alpha coverage vs gamma=1.0.
        let sum_4bpp = |font: &ConvertedFont| -> u64 {
            font.glyphs
                .iter()
                .map(|g| {
                    let count = usize::from(g.width) * usize::from(g.height);
                    let byte_len = (count * 4).div_ceil(8);
                    let slice =
                        &font.packed_data[g.data_offset as usize..g.data_offset as usize + byte_len];
                    unpack_samples(slice, count, 4)
                        .into_iter()
                        .map(u64::from)
                        .sum::<u64>()
                })
                .sum()
        };
        assert!(
            sum_4bpp(&hinted_dark) > sum_4bpp(&hinted),
            "gamma=0.80 should darken hinted glyphs"
        );
    }

    #[test]
    fn hinted_fallback_font_recovers_missing_glyphs() {
        let primary = workspace_font("GeistMono-Regular.ttf");
        let fallback = workspace_font("Inter-Regular.ttf");
        assert!(primary.is_file() && fallback.is_file());

        // Find a Unicode character present in Inter-Regular but absent from GeistMono-Regular.
        let p_bytes = fs::read(&primary).expect("read primary");
        let f_bytes = fs::read(&fallback).expect("read fallback");
        let p_font = FontVec::try_from_vec(p_bytes).expect("parse primary");
        let f_font = FontVec::try_from_vec(f_bytes).expect("parse fallback");

        let fallback_only = ('\u{00A0}'..='\u{26FF}')
            .find(|&ch| p_font.glyph_id(ch).0 == 0 && f_font.glyph_id(ch).0 != 0)
            .expect("Inter should have at least one glyph absent in GeistMono");

        let mut extra = String::from("AB");
        extra.push(fallback_only);

        let without_fb = convert_font(
            &Spec {
                font_path: primary.clone(),
                face_index: 0,
                px_size: 14.0,
                bpp: 4,
                const_name: "NO_FB".into(),
                include_ascii: false,
                extra_chars: extra.clone(),
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: None,
                hint: true,
                gamma: 0.80,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("without fallback");

        let with_fb = convert_font(
            &Spec {
                font_path: primary,
                face_index: 0,
                px_size: 14.0,
                bpp: 4,
                const_name: "WITH_FB".into(),
                include_ascii: false,
                extra_chars: extra,
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: Some(fallback),
                hint: true,
                gamma: 0.80,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("with fallback");

        verify_packed_font_integrity(&without_fb);
        verify_packed_font_integrity(&with_fb);
        assert!(without_fb.glyphs.iter().all(|g| g.ch != fallback_only));
        let fb_entry = with_fb
            .glyphs
            .iter()
            .find(|g| g.ch == fallback_only)
            .expect("fallback glyph should be included");
        assert!(fb_entry.width > 0 && fb_entry.height > 0);
    }

    #[test]
    fn hinted_cjk_ttf_external_if_present() {
        let cjk_path = Path::new(
            "/home/waya/Projects/Arcraven/CATCAT/assets/fonts/ResourceHanRoundedCN-Bold.ttf",
        );
        if !cjk_path.is_file() {
            eprintln!("skipping external CJK font test (absent: {})", cjk_path.display());
            return;
        }

        let chars = "嵌入式系统状态设置0123ABC";
        let linear = convert_font(
            &Spec {
                font_path: cjk_path.to_path_buf(),
                face_index: 0,
                px_size: 14.0,
                bpp: 4,
                const_name: "CJK_14_LIN".into(),
                include_ascii: false,
                extra_chars: chars.into(),
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: None,
                hint: true,
                gamma: 1.0,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("CJK hinted linear");

        let darkened = convert_font(
            &Spec {
                font_path: cjk_path.to_path_buf(),
                face_index: 0,
                px_size: 14.0,
                bpp: 4,
                const_name: "CJK_14_DARK".into(),
                include_ascii: false,
                extra_chars: chars.into(),
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: None,
                hint: true,
                gamma: 0.80,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("CJK hinted gamma=0.80");

        verify_packed_font_integrity(&linear);
        verify_packed_font_integrity(&darkened);
        assert_eq!(linear.glyphs.len(), chars.chars().count());
        assert!(linear.glyphs.iter().all(|g| g.width > 0 && g.height > 0));
        assert_ne!(linear.packed_data, darkened.packed_data);
    }

    #[test]
    fn bin_out_single_and_append_multi_font_layout() {
        let font = workspace_font("Inter-Regular.ttf");
        let dir = temp_dir("bin-out");

        // 1. Same directory `--out <dir>/single.rs --bin-out <dir>`
        let single_rs = dir.join("single.rs");
        let args = vec![
            "cpui-fontconv".into(),
            "--font".into(),
            font.display().to_string(),
            "--size".into(),
            "14".into(),
            "--bpp".into(),
            "4".into(),
            "--hint".into(),
            "--gamma".into(),
            "0.80".into(),
            "--name".into(),
            "FONT_SINGLE_14".into(),
            "--chars".into(),
            "Hello 123".into(),
            "--out".into(),
            single_rs.display().to_string(),
            "--bin-out".into(),
            dir.display().to_string(),
        ];
        let conv_single = run_with_args(&args).expect("single bin-out run");
        verify_packed_font_integrity(&conv_single);

        let single_bin = dir.join("FONT_SINGLE_14.bin");
        assert!(single_bin.is_file());
        let bin_bytes = fs::read(&single_bin).expect("read single bin");
        assert_eq!(bin_bytes, conv_single.packed_data);

        let rs_text = fs::read_to_string(&single_rs).expect("read single rs");
        assert!(rs_text.contains("data: include_bytes!(\"FONT_SINGLE_14.bin\"),"));
        assert!(!rs_text.contains("FONT_SINGLE_14_DATA"));

        // 2. Subdirectory `--bin-out <dir>/bins` with multi-font `--append`
        let multi_rs = dir.join("multi.rs");
        let bins_dir = dir.join("bins");
        let run1 = run_with_args(&[
            "cpui-fontconv".into(),
            "--font".into(),
            font.display().to_string(),
            "--size".into(),
            "12".into(),
            "--bpp".into(),
            "2".into(),
            "--hint".into(),
            "--name".into(),
            "FONT_12".into(),
            "--chars".into(),
            "0123456789".into(),
            "--out".into(),
            multi_rs.display().to_string(),
            "--bin-out".into(),
            bins_dir.display().to_string(),
        ])
        .expect("multi run 1");

        let run2 = run_with_args(&[
            "cpui-fontconv".into(),
            "--font".into(),
            font.display().to_string(),
            "--size".into(),
            "18".into(),
            "--bpp".into(),
            "4".into(),
            "--hint".into(),
            "--gamma".into(),
            "0.80".into(),
            "--name".into(),
            "FONT_18".into(),
            "--chars".into(),
            "ABCDEF".into(),
            "--out".into(),
            multi_rs.display().to_string(),
            "--append".into(),
            "--bin-out".into(),
            bins_dir.display().to_string(),
        ])
        .expect("multi run 2");

        verify_packed_font_integrity(&run1);
        verify_packed_font_integrity(&run2);
        assert_eq!(fs::read(bins_dir.join("FONT_12.bin")).unwrap(), run1.packed_data);
        assert_eq!(fs::read(bins_dir.join("FONT_18.bin")).unwrap(), run2.packed_data);

        let multi_text = fs::read_to_string(&multi_rs).unwrap();
        assert_eq!(multi_text.matches("use crate::font::{PackedFont, PackedGlyph};").count(), 1);
        assert!(multi_text.contains("data: include_bytes!(\"bins/FONT_12.bin\"),"));
        assert!(multi_text.contains("data: include_bytes!(\"bins/FONT_18.bin\"),"));
        assert!(!multi_text.contains("_DATA"));

        // 3. Sibling directory `--out <dir>/src/sib.rs --bin-out <dir>/assets`
        let sib_rs = dir.join("src").join("sib.rs");
        let assets_dir = dir.join("assets");
        let run_sib = run_with_args(&[
            "cpui-fontconv".into(),
            "--font".into(),
            font.display().to_string(),
            "--size".into(),
            "14".into(),
            "--bpp".into(),
            "4".into(),
            "--name".into(),
            "FONT_SIB".into(),
            "--chars".into(),
            "XYZ".into(),
            "--out".into(),
            sib_rs.display().to_string(),
            "--bin-out".into(),
            assets_dir.display().to_string(),
        ])
        .expect("sibling bin-out");
        assert_eq!(
            fs::read(assets_dir.join("FONT_SIB.bin")).unwrap(),
            run_sib.packed_data
        );
        let sib_text = fs::read_to_string(&sib_rs).unwrap();
        assert!(sib_text.contains("data: include_bytes!(\"../assets/FONT_SIB.bin\"),"));
        // Verify the emitted include_bytes! path resolves relative to `sib.rs`'s directory to the
        // exact `.bin` file written on disk.
        let resolved_bin = sib_rs.parent().unwrap().join("../assets/FONT_SIB.bin");
        assert_eq!(fs::read(&resolved_bin).unwrap(), run_sib.packed_data);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bitmap_strike_validation_and_1bpp_gamma_darkening() {
        let font = workspace_font("Inter-Regular.ttf");
        let fallback = workspace_font("GeistMono-Regular.ttf");

        // --bitmap-strike with bpp != 1 must error cleanly
        let err = convert_font(
            &Spec {
                font_path: font.clone(),
                face_index: 0,
                px_size: 12.0,
                bpp: 4,
                const_name: "BAD_STRIKE".into(),
                include_ascii: false,
                extra_chars: "A".into(),
                threshold: 0.42,
                bitmap_strike: true,
                fallback_font: None,
                hint: false,
                gamma: 1.0,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        );
        assert!(err.is_err());

        // --bitmap-strike --bpp 1 with fallback (no embedded EBDT strike in Inter -> falls back)
        let strike_fb = convert_font(
            &Spec {
                font_path: font.clone(),
                face_index: 0,
                px_size: 12.0,
                bpp: 1,
                const_name: "STRIKE_FB".into(),
                include_ascii: false,
                extra_chars: "ABC".into(),
                threshold: 0.42,
                bitmap_strike: true,
                fallback_font: Some(fallback),
                hint: true,
                gamma: 1.0,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("bitmap-strike fallback");
        verify_packed_font_integrity(&strike_fb);
        assert_eq!(strike_fb.strike_hits, 0);
        assert_eq!(strike_fb.glyphs.len(), 3);

        // 1-bpp outline mode also benefits from --gamma 0.80 stem darkening
        let linear_1bpp = convert_font(
            &Spec {
                font_path: font.clone(),
                face_index: 0,
                px_size: 14.0,
                bpp: 1,
                const_name: "MONO_LIN".into(),
                include_ascii: true,
                extra_chars: String::new(),
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: None,
                hint: true,
                gamma: 1.0,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("1bpp linear");
        let dark_1bpp = convert_font(
            &Spec {
                font_path: font,
                face_index: 0,
                px_size: 14.0,
                bpp: 1,
                const_name: "MONO_DARK".into(),
                include_ascii: true,
                extra_chars: String::new(),
                threshold: 0.42,
                bitmap_strike: false,
                fallback_font: None,
                hint: true,
                gamma: 0.80,
                bin_out_dir: None,
                char_sources: BTreeMap::new(),
                strict: false,
                coverage_report: false,
            },
            true,
            None,
        )
        .expect("1bpp dark");
        verify_packed_font_integrity(&linear_1bpp);
        verify_packed_font_integrity(&dark_1bpp);
        let bits_lin: u32 = linear_1bpp.packed_data.iter().map(|b| b.count_ones()).sum();
        let bits_dark: u32 = dark_1bpp.packed_data.iter().map(|b| b.count_ones()).sum();
        assert!(
            bits_dark > bits_lin,
            "1-bpp gamma=0.80 should increase inked pixels ({bits_dark} vs {bits_lin})"
        );
    }

    #[test]
    fn cli_flag_parsing_and_validation() {
        let base = vec![
            "cpui-fontconv".into(),
            "--font".into(),
            "dummy.ttf".into(),
        ];

        // Default: backward-compatible no-hint, gamma=1.0, no bin-out
        let cfg = parse_args(&base).expect("defaults");
        assert!(!cfg.spec.hint);
        assert_eq!(cfg.spec.gamma, 1.0);
        assert!(cfg.spec.bin_out_dir.is_none());

        // --hint / --no-hint last-flag-wins
        let mut a1 = base.clone();
        a1.extend(["--hint".into(), "--no-hint".into()]);
        assert!(!parse_args(&a1).unwrap().spec.hint);

        let mut a2 = base.clone();
        a2.extend(["--no-hint".into(), "--hint".into()]);
        assert!(parse_args(&a2).unwrap().spec.hint);

        // Invalid gamma values rejected
        for bad in ["0", "-0.8", "NaN", "inf"] {
            let mut a = base.clone();
            a.extend(["--gamma".into(), bad.into()]);
            assert!(parse_args(&a).is_err(), "expected error for --gamma {bad}");
        }
    }

    #[test]
    fn coverage_check_dedups_locates_and_enforces_strict_mode() {
        let primary = workspace_font("GeistMono-Regular.ttf");
        let fallback = workspace_font("Inter-Regular.ttf");
        let p_bytes = fs::read(&primary).expect("read primary");
        let f_bytes = fs::read(&fallback).expect("read fallback");
        let p_font = FontVec::try_from_vec(p_bytes).expect("parse primary");
        let f_font = FontVec::try_from_vec(f_bytes).expect("parse fallback");

        let fallback_only = ('\u{00A0}'..='\u{26FF}')
            .find(|&ch| p_font.glyph_id(ch).0 == 0 && f_font.glyph_id(ch).0 != 0)
            .expect("Inter should have at least one glyph absent in GeistMono");

        let dir = temp_dir("coverage");
        let en_file = dir.join("en.txt");
        let zh_file = dir.join("zh.txt");
        fs::write(&en_file, format!("AAB\n{fallback_only}{fallback_only}")).unwrap();
        fs::write(&zh_file, format!("BC{fallback_only}")).unwrap();

        let base_args = vec![
            "cpui-fontconv".into(),
            "--font".into(),
            primary.display().to_string(),
            "--size".into(),
            "14".into(),
            "--bpp".into(),
            "4".into(),
            "--name".into(),
            "COV_TEST".into(),
            "--chars-file".into(),
            en_file.display().to_string(),
            "--chars-file".into(),
            zh_file.display().to_string(),
            "--coverage-report".into(),
        ];

        // Non-strict mode succeeds and reports deduplicated missing glyph with sorted sources.
        let conv = run_with_args(&base_args).expect("non-strict should succeed");
        verify_packed_font_integrity(&conv);
        assert_eq!(conv.missing_glyphs.len(), 1);
        let m = &conv.missing_glyphs[0];
        assert_eq!(m.ch, fallback_only);
        assert_eq!(
            m.sources,
            vec![
                format!("{}:2:1", en_file.display()),
                format!("{}:2:2", en_file.display()),
                format!("{}:1:3", zh_file.display()),
            ]
        );

        // Strict mode fails with codepoint and source location in error message.
        let mut strict_args = base_args.clone();
        strict_args.push("--strict".into());
        let err = run_with_args(&strict_args).expect_err("strict should fail");
        assert!(err.contains(&format!("U+{:04X}", fallback_only as u32)));
        assert!(err.contains(&en_file.display().to_string()));
        assert!(err.contains(&zh_file.display().to_string()));

        // Strict mode passes once fallback font supplies the missing glyph.
        strict_args.extend(["--fallback-font".into(), fallback.display().to_string()]);
        let conv_fb = run_with_args(&strict_args).expect("strict with fallback should pass");
        verify_packed_font_integrity(&conv_fb);
        assert!(conv_fb.missing_glyphs.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
