use anyhow::{Context, Result, anyhow, ensure};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::Instant;

/// Result summary for a discrete rotated-icon angle atlas.
#[derive(Debug, Clone, Serialize)]
pub struct AngleAtlasReport {
    pub icon: String,
    pub size: i32,
    pub steps: usize,
    pub flash_bytes: usize,
    pub max_angle_error_deg: f32,
    pub max_center_drift_px: f32,
    pub wrap_index_359_9: usize,
    pub wrap_index_360_0: usize,
    pub wrap_mean_abs_diff: f32,
    pub step0_mean_abs_diff: f32,
    pub atlas_lookup_ns: u64,
    pub runtime_rotate_ns: u64,
}

/// Map an angle in degrees (any real value) to the nearest discrete atlas index in `0..steps`.
pub fn angle_to_index(angle_deg: f32, steps: usize) -> usize {
    if steps == 0 {
        return 0;
    }
    let normalized = angle_deg.rem_euclid(360.0);
    let step_deg = 360.0 / steps as f32;
    let idx = (normalized / step_deg).round() as usize;
    idx % steps
}

/// Rotate a square 8-bpp alpha mask around its center using bilinear interpolation.
pub fn rotate_mask_bilinear(src: &[u8], size: usize, angle_deg: f32, dst: &mut [u8]) {
    debug_assert_eq!(src.len(), size * size);
    debug_assert_eq!(dst.len(), size * size);

    if size == 0 {
        return;
    }

    let rad = angle_deg.to_radians();
    let (sin_a, cos_a) = rad.sin_cos();
    let center = (size as f32 - 1.0) * 0.5;
    let max_coord = (size - 1) as isize;

    for y in 0..size {
        let dy = y as f32 - center;
        for x in 0..size {
            let dx = x as f32 - center;
            // Inverse rotation to sample from source.
            let sx = dx * cos_a + dy * sin_a + center;
            let sy = -dx * sin_a + dy * cos_a + center;

            let x0 = sx.floor() as isize;
            let y0 = sy.floor() as isize;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;

            let sample = |ix: isize, iy: isize| -> f32 {
                if ix < 0 || iy < 0 || ix > max_coord || iy > max_coord {
                    0.0
                } else {
                    src[iy as usize * size + ix as usize] as f32
                }
            };

            let v00 = sample(x0, y0);
            let v10 = sample(x0 + 1, y0);
            let v01 = sample(x0, y0 + 1);
            let v11 = sample(x0 + 1, y0 + 1);

            let top = v00 + (v10 - v00) * fx;
            let bottom = v01 + (v11 - v01) * fx;
            let val = top + (bottom - top) * fy;

            dst[y * size + x] = val.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Compute the alpha-weighted centroid of a square 8-bpp mask.
pub fn mask_centroid(mask: &[u8], size: usize) -> Option<(f32, f32)> {
    let mut sum_w = 0.0f64;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;

    for y in 0..size {
        for x in 0..size {
            let w = mask[y * size + x] as f64;
            if w > 0.0 {
                sum_w += w;
                sum_x += w * x as f64;
                sum_y += w * y as f64;
            }
        }
    }

    if sum_w == 0.0 {
        None
    } else {
        Some(((sum_x / sum_w) as f32, (sum_y / sum_w) as f32))
    }
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f32 {
    if a.is_empty() {
        return 0.0;
    }
    let sum: u64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y) as u64)
        .sum();
    sum as f32 / a.len() as f32
}

/// Bake a contiguous discrete angle atlas for a single icon and return its metrics report.
pub fn bake_angle_atlas(
    icon: mio_embedded::IconName,
    size: i32,
    steps: usize,
    ss: u8,
    gamma_x100: u16,
    out_dir: &Path,
) -> Result<AngleAtlasReport> {
    ensure!(size > 0, "图标尺寸必须大于 0（当前为 {size}）");
    ensure!(steps >= 2, "离散角度数 `--steps` 必须 >= 2（当前为 {steps}）");

    let side = size as usize;
    let frame_len = side
        .checked_mul(side)
        .ok_or_else(|| anyhow!("图标 `{}:{size}` 尺寸过大", icon.name()))?;
    let total_len = frame_len
        .checked_mul(steps)
        .ok_or_else(|| anyhow!("图集 `{}:{size}` x {steps} 缓冲区溢出", icon.name()))?;

    let mut base_mask = vec![0u8; frame_len];
    let written = mio_embedded::rasterize_icon_ssaa(icon, size, ss, gamma_x100, &mut base_mask)
        .ok_or_else(|| anyhow!("烘焙基础图标 `{}:{size}` 失败", icon.name()))?;
    base_mask.truncate(written);

    let base_centroid = mask_centroid(&base_mask, side).unwrap_or(((side - 1) as f32 * 0.5, (side - 1) as f32 * 0.5));
    let mut atlas = vec![0u8; total_len];
    let mut max_center_drift_px = 0.0f32;

    for i in 0..steps {
        let angle = (i as f32) * (360.0 / steps as f32);
        let offset = i * frame_len;
        let frame = &mut atlas[offset..offset + frame_len];
        rotate_mask_bilinear(&base_mask, side, angle, frame);

        if let Some((cx, cy)) = mask_centroid(frame, side) {
            let drift = ((cx - base_centroid.0).powi(2) + (cy - base_centroid.1).powi(2)).sqrt();
            if drift > max_center_drift_px {
                max_center_drift_px = drift;
            }
        }
    }

    fs::create_dir_all(out_dir)
        .with_context(|| format!("无法创建输出目录 {}", out_dir.display()))?;
    let file_name = format!("{}{}_{}.atlas", icon.name(), size, steps);
    let file_path = out_dir.join(&file_name);
    fs::write(&file_path, &atlas)
        .with_context(|| format!("写入角度图集失败：{}", file_path.display()))?;

    let frame_0 = &atlas[..frame_len];
    let frame_1 = &atlas[frame_len..2 * frame_len];
    let frame_last = &atlas[(steps - 1) * frame_len..steps * frame_len];
    let wrap_mean_abs_diff = mean_abs_diff(frame_last, frame_0);
    let step0_mean_abs_diff = mean_abs_diff(frame_0, frame_1);

    // Lightweight benchmark on the same input (200 iterations).
    const ITERS: u32 = 200;
    let mut scratch = vec![0u8; frame_len];
    let t_lookup = Instant::now();
    for i in 0..ITERS {
        let idx = (i as usize) % steps;
        let off = idx * frame_len;
        scratch.copy_from_slice(&atlas[off..off + frame_len]);
    }
    let atlas_lookup_ns = t_lookup.elapsed().as_nanos() as u64 / u64::from(ITERS);

    let t_rotate = Instant::now();
    for i in 0..ITERS {
        let angle = ((i as usize) % steps) as f32 * (360.0 / steps as f32);
        rotate_mask_bilinear(&base_mask, side, angle, &mut scratch);
    }
    let runtime_rotate_ns = t_rotate.elapsed().as_nanos() as u64 / u64::from(ITERS);

    Ok(AngleAtlasReport {
        icon: icon.name().to_string(),
        size,
        steps,
        flash_bytes: total_len,
        max_angle_error_deg: 180.0 / steps as f32,
        max_center_drift_px,
        wrap_index_359_9: angle_to_index(359.9, steps),
        wrap_index_360_0: angle_to_index(360.0, steps),
        wrap_mean_abs_diff,
        step0_mean_abs_diff,
        atlas_lookup_ns,
        runtime_rotate_ns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angle_to_index_wraps_across_zero() {
        for steps in [16usize, 32, 64] {
            assert_eq!(angle_to_index(0.0, steps), 0);
            assert_eq!(angle_to_index(360.0, steps), 0);
            assert_eq!(angle_to_index(359.9, steps), 0);
            assert_eq!(angle_to_index(-0.1, steps), 0);
            assert_eq!(angle_to_index(180.0, steps), steps / 2);
        }
    }

    #[test]
    fn compare_16_32_64_angle_atlases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut prev_flash = 0usize;
        let mut prev_err = f32::MAX;

        for steps in [16usize, 32, 64] {
            let report = bake_angle_atlas(
                mio_embedded::IconName::ChevronUp,
                16,
                steps,
                4,
                85,
                dir.path(),
            )
            .expect("bake_angle_atlas");

            assert_eq!(report.flash_bytes, steps * 16 * 16);
            assert!(report.flash_bytes > prev_flash);
            assert!(report.max_angle_error_deg < prev_err);
            assert_eq!(report.wrap_index_359_9, 0);
            assert_eq!(report.wrap_index_360_0, 0);
            assert!(report.max_center_drift_px < 1.5);
            assert!(
                dir.path()
                    .join(format!("ChevronUp16_{steps}.atlas"))
                    .exists()
            );

            prev_flash = report.flash_bytes;
            prev_err = report.max_angle_error_deg;
        }
    }
}
