use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// A single raw ARGB8888 bitmap frame with an explicit display duration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawFrame {
    pub width: u16,
    pub height: u16,
    pub duration_ms: u32,
    pub pixels: Vec<u32>,
}

/// A changed rectangular tile between two consecutive frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaBlock {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub pixels: Vec<u32>,
}

/// Encoded frame entry in a compiled keyframe/delta animation sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompiledFrame {
    Keyframe {
        duration_ms: u32,
        pixels: Vec<u32>,
    },
    Delta {
        duration_ms: u32,
        blocks: Vec<DeltaBlock>,
    },
    Repeat {
        duration_ms: u32,
    },
}

impl CompiledFrame {
    pub fn duration_ms(&self) -> u32 {
        match self {
            Self::Keyframe { duration_ms, .. }
            | Self::Delta { duration_ms, .. }
            | Self::Repeat { duration_ms } => *duration_ms,
        }
    }
}

/// Compiled animation with seekable keyframes and changed-block deltas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledAnimation {
    pub width: u16,
    pub height: u16,
    pub tile_size: u16,
    pub keyframe_interval: usize,
    pub frames: Vec<CompiledFrame>,
    pub keyframe_indices: Vec<usize>,
}

/// Storage and worst-case seek decode budget for a compiled animation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimStats {
    pub frame_count: usize,
    pub keyframe_count: usize,
    pub delta_frame_count: usize,
    pub repeat_frame_count: usize,
    pub raw_bytes: usize,
    pub encoded_bytes: usize,
    pub worst_decode_pixels: usize,
    pub worst_decode_frames: usize,
}

/// Header size (bytes) accounted per frame entry and per delta block.
const FRAME_HEADER_BYTES: usize = 8;
const BLOCK_HEADER_BYTES: usize = 8;

/// Compiles raw ARGB8888 frames into a sequence of keyframes, delta blocks, and repeat markers.
///
/// Frame 0 is always emitted as a keyframe. Subsequent frames are emitted as keyframes every
/// `keyframe_interval` frames, as `Repeat` when pixel-identical to the previous frame, or as
/// `Delta` containing only changed tiles (including opaque-to-transparent clears).
pub fn compile_animation(
    frames: &[RawFrame],
    tile_size: u16,
    keyframe_interval: usize,
) -> Result<CompiledAnimation> {
    ensure!(!frames.is_empty(), "animation must contain at least one frame");
    ensure!(tile_size > 0, "tile_size must be greater than zero");
    ensure!(keyframe_interval > 0, "keyframe_interval must be greater than zero");

    let width = frames[0].width;
    let height = frames[0].height;
    ensure!(width > 0 && height > 0, "frame dimensions must be non-zero");

    let expected_len = usize::from(width) * usize::from(height);
    for (idx, frame) in frames.iter().enumerate() {
        ensure!(
            frame.width == width && frame.height == height,
            "frame {idx} dimensions {}x{} do not match {}x{}",
            frame.width,
            frame.height,
            width,
            height
        );
        ensure!(
            frame.pixels.len() == expected_len,
            "frame {idx} pixel count {} does not match {}",
            frame.pixels.len(),
            expected_len
        );
    }

    let mut compiled = Vec::with_capacity(frames.len());
    let mut keyframe_indices = Vec::new();

    for (idx, frame) in frames.iter().enumerate() {
        if idx == 0 || idx % keyframe_interval == 0 {
            keyframe_indices.push(idx);
            compiled.push(CompiledFrame::Keyframe {
                duration_ms: frame.duration_ms,
                pixels: frame.pixels.clone(),
            });
            continue;
        }

        let prev = &frames[idx - 1];
        let blocks = diff_tiles(prev, frame, tile_size);
        if blocks.is_empty() {
            compiled.push(CompiledFrame::Repeat {
                duration_ms: frame.duration_ms,
            });
        } else {
            compiled.push(CompiledFrame::Delta {
                duration_ms: frame.duration_ms,
                blocks,
            });
        }
    }

    Ok(CompiledAnimation {
        width,
        height,
        tile_size,
        keyframe_interval,
        frames: compiled,
        keyframe_indices,
    })
}

fn diff_tiles(prev: &RawFrame, curr: &RawFrame, tile_size: u16) -> Vec<DeltaBlock> {
    let w = prev.width;
    let h = prev.height;
    let stride = usize::from(w);
    let mut blocks = Vec::new();

    let mut ty = 0u16;
    while ty < h {
        let bh = tile_size.min(h - ty);
        let mut tx = 0u16;
        while tx < w {
            let bw = tile_size.min(w - tx);
            let mut changed = false;

            'scan: for row in 0..bh {
                let start = usize::from(ty + row) * stride + usize::from(tx);
                let end = start + usize::from(bw);
                if prev.pixels[start..end] != curr.pixels[start..end] {
                    changed = true;
                    break 'scan;
                }
            }

            if changed {
                let mut pixels = Vec::with_capacity(usize::from(bw) * usize::from(bh));
                for row in 0..bh {
                    let start = usize::from(ty + row) * stride + usize::from(tx);
                    let end = start + usize::from(bw);
                    pixels.extend_from_slice(&curr.pixels[start..end]);
                }
                blocks.push(DeltaBlock {
                    x: tx,
                    y: ty,
                    w: bw,
                    h: bh,
                    pixels,
                });
            }

            tx = tx.saturating_add(tile_size);
        }
        ty = ty.saturating_add(tile_size);
    }

    blocks
}

fn apply_frame(fb: &mut [u32], width: u16, frame: &CompiledFrame) -> usize {
    let stride = usize::from(width);
    match frame {
        CompiledFrame::Keyframe { pixels, .. } => {
            fb.copy_from_slice(pixels);
            pixels.len()
        }
        CompiledFrame::Delta { blocks, .. } => {
            let mut written = 0usize;
            for block in blocks {
                let bw = usize::from(block.w);
                for row in 0..usize::from(block.h) {
                    let dst_start = (usize::from(block.y) + row) * stride + usize::from(block.x);
                    let src_start = row * bw;
                    fb[dst_start..dst_start + bw]
                        .copy_from_slice(&block.pixels[src_start..src_start + bw]);
                }
                written += block.pixels.len();
            }
            written
        }
        CompiledFrame::Repeat { .. } => 0,
    }
}

/// Decodes all frames sequentially from index 0.
pub fn decode_sequential(anim: &CompiledAnimation) -> Vec<Vec<u32>> {
    let pixel_count = usize::from(anim.width) * usize::from(anim.height);
    let mut fb = vec![0u32; pixel_count];
    let mut out = Vec::with_capacity(anim.frames.len());
    for frame in &anim.frames {
        apply_frame(&mut fb, anim.width, frame);
        out.push(fb.clone());
    }
    out
}

/// Seeks to `target` by restoring from the nearest preceding keyframe and replaying deltas.
///
/// Does not depend on any previously held or discarded transport buffer.
pub fn seek_frame(anim: &CompiledAnimation, target: usize) -> Result<Vec<u32>> {
    if target >= anim.frames.len() {
        bail!(
            "target frame {target} out of range (len {})",
            anim.frames.len()
        );
    }

    let kf_pos = anim
        .keyframe_indices
        .partition_point(|&k| k <= target)
        .checked_sub(1)
        .ok_or_else(|| anyhow::anyhow!("animation has no keyframe at or before frame {target}"))?;
    let kf_idx = anim.keyframe_indices[kf_pos];

    let pixel_count = usize::from(anim.width) * usize::from(anim.height);
    let mut fb = vec![0u32; pixel_count];
    for frame in &anim.frames[kf_idx..=target] {
        apply_frame(&mut fb, anim.width, frame);
    }
    Ok(fb)
}

/// Computes storage size and worst-case seek decode work for a compiled animation.
pub fn compute_stats(anim: &CompiledAnimation) -> AnimStats {
    let frame_pixels = usize::from(anim.width) * usize::from(anim.height);
    let raw_bytes = anim.frames.len() * frame_pixels * 4;

    let mut keyframe_count = 0usize;
    let mut delta_frame_count = 0usize;
    let mut repeat_frame_count = 0usize;
    let mut encoded_bytes = 0usize;

    for frame in &anim.frames {
        encoded_bytes += FRAME_HEADER_BYTES;
        match frame {
            CompiledFrame::Keyframe { pixels, .. } => {
                keyframe_count += 1;
                encoded_bytes += pixels.len() * 4;
            }
            CompiledFrame::Delta { blocks, .. } => {
                delta_frame_count += 1;
                for block in blocks {
                    encoded_bytes += BLOCK_HEADER_BYTES + block.pixels.len() * 4;
                }
            }
            CompiledFrame::Repeat { .. } => {
                repeat_frame_count += 1;
            }
        }
    }

    let mut worst_decode_pixels = 0usize;
    let mut worst_decode_frames = 0usize;
    for target in 0..anim.frames.len() {
        let kf_pos = anim
            .keyframe_indices
            .partition_point(|&k| k <= target)
            .saturating_sub(1);
        let kf_idx = anim.keyframe_indices[kf_pos];
        let mut pixels_written = 0usize;
        for frame in &anim.frames[kf_idx..=target] {
            pixels_written += match frame {
                CompiledFrame::Keyframe { pixels, .. } => pixels.len(),
                CompiledFrame::Delta { blocks, .. } => {
                    blocks.iter().map(|b| b.pixels.len()).sum()
                }
                CompiledFrame::Repeat { .. } => 0,
            };
        }
        let frames_applied = target - kf_idx + 1;
        worst_decode_pixels = worst_decode_pixels.max(pixels_written);
        worst_decode_frames = worst_decode_frames.max(frames_applied);
    }

    AnimStats {
        frame_count: anim.frames.len(),
        keyframe_count,
        delta_frame_count,
        repeat_frame_count,
        raw_bytes,
        encoded_bytes,
        worst_decode_pixels,
        worst_decode_frames,
    }
}

/// Builds a reproducible minimal 16x16 boot-animation sample containing:
/// - transparent clear (opaque -> 0x0000_0000)
/// - exact duplicate (repeat) frames
/// - unequal frame durations
pub fn sample_boot_animation() -> Vec<RawFrame> {
    let w = 16u16;
    let h = 16u16;
    let bg = 0xFF10_1820u32;
    let fg = 0xFF40_C0FFu32;
    let transparent = 0x0000_0000u32;

    let fill_rect = |buf: &mut [u32], x: u16, y: u16, rw: u16, rh: u16, color: u32| {
        for row in y..(y + rh) {
            for col in x..(x + rw) {
                buf[usize::from(row) * usize::from(w) + usize::from(col)] = color;
            }
        }
    };

    let mut f0 = vec![bg; usize::from(w) * usize::from(h)];
    fill_rect(&mut f0, 0, 0, 4, 4, fg);

    // Transparent clear of the top-left 4x4 block.
    let mut f1 = f0.clone();
    fill_rect(&mut f1, 0, 0, 4, 4, transparent);

    // Exact duplicate of f1 (should encode as Repeat).
    let f2 = f1.clone();

    // Small progress indicator update with unequal duration.
    let mut f3 = f2.clone();
    fill_rect(&mut f3, 4, 12, 4, 4, fg);

    // Keyframe boundary (when keyframe_interval == 4) with extended bar.
    let mut f4 = f3.clone();
    fill_rect(&mut f4, 8, 12, 4, 4, fg);

    // Repeat with longer hold duration.
    let f5 = f4.clone();

    vec![
        RawFrame {
            width: w,
            height: h,
            duration_ms: 40,
            pixels: f0,
        },
        RawFrame {
            width: w,
            height: h,
            duration_ms: 80,
            pixels: f1,
        },
        RawFrame {
            width: w,
            height: h,
            duration_ms: 80,
            pixels: f2,
        },
        RawFrame {
            width: w,
            height: h,
            duration_ms: 120,
            pixels: f3,
        },
        RawFrame {
            width: w,
            height: h,
            duration_ms: 60,
            pixels: f4,
        },
        RawFrame {
            width: w,
            height: h,
            duration_ms: 200,
            pixels: f5,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_compiles_with_transparent_clear_repeats_and_unequal_durations() {
        let raw = sample_boot_animation();
        let anim = compile_animation(&raw, 4, 4).expect("compile sample");

        assert_eq!(anim.keyframe_indices, vec![0, 4]);
        assert!(matches!(anim.frames[0], CompiledFrame::Keyframe { duration_ms: 40, .. }));
        assert!(matches!(anim.frames[1], CompiledFrame::Delta { duration_ms: 80, .. }));
        assert!(matches!(anim.frames[2], CompiledFrame::Repeat { duration_ms: 80 }));
        assert!(matches!(anim.frames[3], CompiledFrame::Delta { duration_ms: 120, .. }));
        assert!(matches!(anim.frames[4], CompiledFrame::Keyframe { duration_ms: 60, .. }));
        assert!(matches!(anim.frames[5], CompiledFrame::Repeat { duration_ms: 200 }));

        // Verify frame 1 recorded only the single 4x4 transparent-clear block.
        if let CompiledFrame::Delta { blocks, .. } = &anim.frames[1] {
            assert_eq!(blocks.len(), 1);
            assert_eq!((blocks[0].x, blocks[0].y, blocks[0].w, blocks[0].h), (0, 0, 4, 4));
            assert!(blocks[0].pixels.iter().all(|&p| p == 0x0000_0000));
        }

        // Verify frame-by-frame durations are preserved.
        let durations: Vec<u32> = anim.frames.iter().map(CompiledFrame::duration_ms).collect();
        assert_eq!(durations, vec![40, 80, 80, 120, 60, 200]);
    }

    #[test]
    fn sequential_decode_and_random_seek_match_raw_frames() {
        let raw = sample_boot_animation();
        let anim = compile_animation(&raw, 4, 4).expect("compile sample");

        let seq = decode_sequential(&anim);
        assert_eq!(seq.len(), raw.len());
        for (i, frame) in raw.iter().enumerate() {
            assert_eq!(seq[i], frame.pixels, "sequential mismatch at frame {i}");
        }

        // Deterministic pseudo-random seek order including backwards jumps across keyframes.
        for &target in &[5, 2, 0, 3, 4, 1, 5, 3, 0] {
            let sought = seek_frame(&anim, target).expect("seek");
            assert_eq!(sought, raw[target].pixels, "seek mismatch at frame {target}");
        }
    }

    #[test]
    fn stats_report_compression_and_worst_case_decode_budget() {
        let raw = sample_boot_animation();
        let anim = compile_animation(&raw, 4, 4).expect("compile sample");
        let stats = compute_stats(&anim);

        assert_eq!(stats.frame_count, 6);
        assert_eq!(stats.keyframe_count, 2);
        assert_eq!(stats.delta_frame_count, 2);
        assert_eq!(stats.repeat_frame_count, 2);
        assert_eq!(stats.raw_bytes, 6 * 16 * 16 * 4);
        assert!(stats.encoded_bytes < stats.raw_bytes);
        assert_eq!(stats.worst_decode_frames, 4);
        // Keyframe 0 (256 px) + delta 1 (16 px) + repeat 2 (0 px) + delta 3 (16 px).
        assert_eq!(stats.worst_decode_pixels, 256 + 16 + 16);
    }

    #[test]
    fn rejects_invalid_inputs() {
        assert!(compile_animation(&[], 4, 4).is_err());
        let raw = sample_boot_animation();
        assert!(compile_animation(&raw, 0, 4).is_err());
        assert!(compile_animation(&raw, 4, 0).is_err());
        let anim = compile_animation(&raw, 4, 4).expect("compile sample");
        assert!(seek_frame(&anim, raw.len()).is_err());
    }
}
