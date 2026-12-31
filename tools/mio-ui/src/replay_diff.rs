use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Pixel comparison mode for frame-by-frame regression diffing.
///
/// RGB565 quantization rule (when [`PixelFormat::Rgb565`] is selected):
/// - Pack RGB888 -> RGB565 by truncating lower bits:
///   `r5 = r >> 3`, `g6 = g >> 2`, `b5 = b >> 3`,
///   `rgb565 = (r5 << 11) | (g6 << 5) | b5`.
/// - Expand RGB565 -> RGB888 using bit replication so `0 -> 0` and max -> `255`:
///   `r8 = (r5 << 3) | (r5 >> 2)`,
///   `g8 = (g6 << 2) | (g6 >> 4)`,
///   `b8 = (b5 << 3) | (b5 >> 2)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PixelFormat {
    #[default]
    Rgb565,
    Rgb888,
}

impl PixelFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rgb565 => "rgb565",
            Self::Rgb888 => "rgb888",
        }
    }
}

/// Convert RGB888 to packed RGB565 (5-6-5 bits, truncating lower bits).
pub fn rgb888_to_rgb565(r: u8, g: u8, b: u8) -> u16 {
    let r5 = (r >> 3) as u16;
    let g6 = (g >> 2) as u16;
    let b5 = (b >> 3) as u16;
    (r5 << 11) | (g6 << 5) | b5
}

/// Expand packed RGB565 back to RGB888 via bit replication.
pub fn rgb565_to_rgb888(c: u16) -> [u8; 3] {
    let r5 = ((c >> 11) & 0x1F) as u8;
    let g6 = ((c >> 5) & 0x3F) as u8;
    let b5 = (c & 0x1F) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

/// Normalize an RGB888 pixel according to the active comparison format.
pub fn normalize_pixel(rgb: [u8; 3], format: PixelFormat) -> [u8; 3] {
    match format {
        PixelFormat::Rgb565 => rgb565_to_rgb888(rgb888_to_rgb565(rgb[0], rgb[1], rgb[2])),
        PixelFormat::Rgb888 => rgb,
    }
}

/// In-memory RGB888 image (row-major, 3 bytes per pixel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbImage {
    pub fn from_rgb(width: u32, height: u32, data: Vec<u8>) -> Result<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(3))
            .ok_or_else(|| anyhow::anyhow!("图像尺寸溢出：{width}x{height}"))?;
        ensure!(
            data.len() == expected,
            "图像字节数不匹配：期望 {expected}，实际 {}",
            data.len()
        );
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 3;
        [self.data[idx], self.data[idx + 1], self.data[idx + 2]]
    }

    /// Encode as binary PPM (`P6`).
    pub fn to_ppm_bytes(&self) -> Vec<u8> {
        let header = format!("P6\n{} {}\n255\n", self.width, self.height);
        let mut out = Vec::with_capacity(header.len() + self.data.len());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(&self.data);
        out
    }

    /// Decode a binary PPM (`P6`, maxval 255) image.
    pub fn from_ppm_bytes(bytes: &[u8]) -> Result<Self> {
        let mut cursor = 0usize;
        let mut next_token = || -> Result<&[u8]> {
            while cursor < bytes.len() {
                let b = bytes[cursor];
                if b.is_ascii_whitespace() {
                    cursor += 1;
                } else if b == b'#' {
                    while cursor < bytes.len() && bytes[cursor] != b'\n' {
                        cursor += 1;
                    }
                } else {
                    break;
                }
            }
            let start = cursor;
            while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            ensure!(start < cursor, "PPM 文件头不完整");
            Ok(&bytes[start..cursor])
        };

        let magic = next_token()?;
        ensure!(magic == b"P6", "仅支持 binary PPM (P6) 格式");
        let w: u32 = std::str::from_utf8(next_token()?)?.parse()?;
        let h: u32 = std::str::from_utf8(next_token()?)?.parse()?;
        let maxval: u32 = std::str::from_utf8(next_token()?)?.parse()?;
        ensure!(maxval == 255, "仅支持 maxval=255 的 PPM，实际为 {maxval}");
        ensure!(
            cursor < bytes.len() && bytes[cursor].is_ascii_whitespace(),
            "PPM 像素数据前缺少空白分隔符"
        );
        cursor += 1;
        Self::from_rgb(w, h, bytes[cursor..].to_vec())
    }

    pub fn load_ppm(path: &Path) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("读取 PPM 失败：{}", path.display()))?;
        Self::from_ppm_bytes(&raw).with_context(|| format!("解析 PPM 失败：{}", path.display()))
    }

    pub fn save_ppm(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建差异图目录失败：{}", parent.display()))?;
        }
        fs::write(path, self.to_ppm_bytes())
            .with_context(|| format!("写入 PPM 失败：{}", path.display()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DiffBbox {
    pub min_x: u32,
    pub min_y: u32,
    pub max_x: u32,
    pub max_y: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PixelDiff {
    pub first_x: u32,
    pub first_y: u32,
    pub expected_rgb: [u8; 3],
    pub actual_rgb: [u8; 3],
    pub bbox: DiffBbox,
    pub diff_pixels: usize,
    pub total_pixels: usize,
    #[serde(skip)]
    pub diff_image: RgbImage,
}

/// Compare two images pixel-by-pixel using `format`.
/// Returns `Ok(None)` when all pixels match, or `Ok(Some(PixelDiff))` with
/// the first mismatch coordinate, bounding box, count, and highlighted diff image.
pub fn compare_images(
    expected: &RgbImage,
    actual: &RgbImage,
    format: PixelFormat,
) -> Result<Option<PixelDiff>> {
    ensure!(
        expected.width == actual.width && expected.height == actual.height,
        "帧尺寸不一致：期望 {}x{}，实际 {}x{}",
        expected.width,
        expected.height,
        actual.width,
        actual.height
    );

    let width = expected.width;
    let height = expected.height;
    let mut first: Option<(u32, u32, [u8; 3], [u8; 3])> = None;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut diff_pixels = 0usize;
    let mut diff_data = Vec::with_capacity(expected.data.len());

    for y in 0..height {
        for x in 0..width {
            let e = normalize_pixel(expected.pixel(x, y), format);
            let a = normalize_pixel(actual.pixel(x, y), format);
            if e != a {
                diff_pixels += 1;
                if first.is_none() {
                    first = Some((x, y, e, a));
                }
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                // Highlight mismatching pixels in bright magenta.
                diff_data.extend_from_slice(&[255, 0, 255]);
            } else {
                // Dim matching pixels to grayscale / 4 for visual context.
                let luma = ((u16::from(e[0]) + u16::from(e[1]) + u16::from(e[2])) / 12) as u8;
                diff_data.extend_from_slice(&[luma, luma, luma]);
            }
        }
    }

    let Some((first_x, first_y, expected_rgb, actual_rgb)) = first else {
        return Ok(None);
    };

    Ok(Some(PixelDiff {
        first_x,
        first_y,
        expected_rgb,
        actual_rgb,
        bbox: DiffBbox {
            min_x,
            min_y,
            max_x,
            max_y,
        },
        diff_pixels,
        total_pixels: (width as usize) * (height as usize),
        diff_image: RgbImage::from_rgb(width, height, diff_data)?,
    }))
}

#[derive(Debug, Clone, Deserialize)]
pub struct FrameDiffEntry {
    pub timestamp_ms: u64,
    pub label: String,
    pub reference: PathBuf,
    pub actual: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FrameDiffManifest {
    pub case: String,
    #[serde(default)]
    pub pixel_format: PixelFormat,
    pub frames: Vec<FrameDiffEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameDiffFailure {
    pub frame: usize,
    pub timestamp_ms: u64,
    pub label: String,
    pub pixel_format: &'static str,
    pub first_x: u32,
    pub first_y: u32,
    pub expected_rgb: [u8; 3],
    pub actual_rgb: [u8; 3],
    pub bbox: DiffBbox,
    pub diff_pixels: usize,
    pub total_pixels: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_image: Option<String>,
}

/// Run frame-by-frame pixel comparison for a TOML manifest.
/// Stops at the first mismatching frame and optionally writes its diff PPM.
pub fn run_manifest_diff(
    manifest_path: &Path,
    format_override: Option<PixelFormat>,
    diff_out_dir: Option<&Path>,
) -> Result<(String, usize, PixelFormat, Option<FrameDiffFailure>)> {
    let raw = fs::read_to_string(manifest_path)
        .with_context(|| format!("读取帧差异清单失败：{}", manifest_path.display()))?;
    let manifest: FrameDiffManifest = toml::from_str(&raw)
        .with_context(|| format!("解析帧差异清单失败：{}", manifest_path.display()))?;
    if manifest.frames.is_empty() {
        bail!("帧差异清单 `{}` 未包含任何帧", manifest_path.display());
    }
    let format = format_override.unwrap_or(manifest.pixel_format);
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));

    for (idx, entry) in manifest.frames.iter().enumerate() {
        let ref_path = base_dir.join(&entry.reference);
        let act_path = base_dir.join(&entry.actual);
        let expected = RgbImage::load_ppm(&ref_path)?;
        let actual = RgbImage::load_ppm(&act_path)?;
        if let Some(diff) = compare_images(&expected, &actual, format)? {
            let diff_image_path = if let Some(out_dir) = diff_out_dir {
                let p = out_dir.join(format!("diff_f{:03}_t{}ms.ppm", idx, entry.timestamp_ms));
                diff.diff_image.save_ppm(&p)?;
                Some(p.display().to_string())
            } else {
                None
            };
            return Ok((
                manifest.case,
                idx + 1,
                format,
                Some(FrameDiffFailure {
                    frame: idx,
                    timestamp_ms: entry.timestamp_ms,
                    label: entry.label.clone(),
                    pixel_format: format.as_str(),
                    first_x: diff.first_x,
                    first_y: diff.first_y,
                    expected_rgb: diff.expected_rgb,
                    actual_rgb: diff.actual_rgb,
                    bbox: diff.bbox,
                    diff_pixels: diff.diff_pixels,
                    total_pixels: diff.total_pixels,
                    diff_image: diff_image_path,
                }),
            ));
        }
    }

    Ok((manifest.case, manifest.frames.len(), format, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_image(w: u32, h: u32, rgb: [u8; 3]) -> RgbImage {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..(w * h) {
            data.extend_from_slice(&rgb);
        }
        RgbImage::from_rgb(w, h, data).unwrap()
    }

    fn set_pixel(img: &mut RgbImage, x: u32, y: u32, rgb: [u8; 3]) {
        let idx = ((y * img.width + x) * 3) as usize;
        img.data[idx..idx + 3].copy_from_slice(&rgb);
    }

    #[test]
    fn rgb565_quantization_truncates_and_replicates() {
        assert_eq!(rgb565_to_rgb888(rgb888_to_rgb565(0, 0, 0)), [0, 0, 0]);
        assert_eq!(
            rgb565_to_rgb888(rgb888_to_rgb565(255, 255, 255)),
            [255, 255, 255]
        );
        // Low bits are ignored in RGB565: 0b1000_0000 vs 0b1000_0111 in R
        let a = solid_image(2, 2, [0x80, 0x40, 0x20]);
        let b = solid_image(2, 2, [0x87, 0x43, 0x27]);
        assert!(compare_images(&a, &b, PixelFormat::Rgb565).unwrap().is_none());
        assert!(compare_images(&a, &b, PixelFormat::Rgb888).unwrap().is_some());
    }

    #[test]
    fn manifest_pass_and_intermediate_frame_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let ref_dir = tmp.path().join("ref");
        let act_dir = tmp.path().join("act");
        let out_dir = tmp.path().join("out");
        fs::create_dir_all(&ref_dir).unwrap();
        fs::create_dir_all(&act_dir).unwrap();

        let f0 = solid_image(8, 6, [10, 20, 30]);
        let f1_ref = solid_image(8, 6, [100, 120, 140]);
        let mut f1_bad = f1_ref.clone();
        set_pixel(&mut f1_bad, 2, 1, [255, 0, 0]);
        set_pixel(&mut f1_bad, 5, 4, [255, 0, 0]);
        let f2 = solid_image(8, 6, [200, 210, 220]);

        f0.save_ppm(&ref_dir.join("f0.ppm")).unwrap();
        f1_ref.save_ppm(&ref_dir.join("f1.ppm")).unwrap();
        f2.save_ppm(&ref_dir.join("f2.ppm")).unwrap();

        f0.save_ppm(&act_dir.join("f0.ppm")).unwrap();
        f1_ref.save_ppm(&act_dir.join("f1_ok.ppm")).unwrap();
        f1_bad.save_ppm(&act_dir.join("f1_bad.ppm")).unwrap();
        f2.save_ppm(&act_dir.join("f2.ppm")).unwrap();

        let ok_manifest = tmp.path().join("ok.toml");
        fs::write(
            &ok_manifest,
            r#"
case = "anim_ok"
pixel_format = "rgb565"

[[frames]]
timestamp_ms = 0
label = "start"
reference = "ref/f0.ppm"
actual = "act/f0.ppm"

[[frames]]
timestamp_ms = 16
label = "mid"
reference = "ref/f1.ppm"
actual = "act/f1_ok.ppm"

[[frames]]
timestamp_ms = 32
label = "end"
reference = "ref/f2.ppm"
actual = "act/f2.ppm"
"#,
        )
        .unwrap();

        let (case, checked, fmt, failure) =
            run_manifest_diff(&ok_manifest, None, Some(&out_dir)).unwrap();
        assert_eq!(case, "anim_ok");
        assert_eq!(checked, 3);
        assert_eq!(fmt, PixelFormat::Rgb565);
        assert!(failure.is_none());

        // Intermediate frame differs while start (t=0) and end (t=32) match.
        let bad_manifest = tmp.path().join("bad.toml");
        fs::write(
            &bad_manifest,
            r#"
case = "anim_mid_drift"
pixel_format = "rgb565"

[[frames]]
timestamp_ms = 0
label = "start"
reference = "ref/f0.ppm"
actual = "act/f0.ppm"

[[frames]]
timestamp_ms = 16
label = "mid"
reference = "ref/f1.ppm"
actual = "act/f1_bad.ppm"

[[frames]]
timestamp_ms = 32
label = "end"
reference = "ref/f2.ppm"
actual = "act/f2.ppm"
"#,
        )
        .unwrap();

        let (case, checked, _, failure) =
            run_manifest_diff(&bad_manifest, None, Some(&out_dir)).unwrap();
        assert_eq!(case, "anim_mid_drift");
        assert_eq!(checked, 2);
        let diff = failure.expect("must detect intermediate frame mismatch");
        assert_eq!(diff.frame, 1);
        assert_eq!(diff.timestamp_ms, 16);
        assert_eq!(diff.label, "mid");
        assert_eq!((diff.first_x, diff.first_y), (2, 1));
        assert_eq!(
            diff.bbox,
            DiffBbox {
                min_x: 2,
                min_y: 1,
                max_x: 5,
                max_y: 4,
            }
        );
        assert_eq!(diff.diff_pixels, 2);
        assert_eq!(diff.total_pixels, 48);
        let diff_path = PathBuf::from(diff.diff_image.expect("diff image written"));
        assert!(diff_path.is_file());
        let saved = RgbImage::load_ppm(&diff_path).unwrap();
        assert_eq!(saved.pixel(2, 1), [255, 0, 255]);
        assert_eq!(saved.pixel(5, 4), [255, 0, 255]);
    }
}
