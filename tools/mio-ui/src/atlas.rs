use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub const ATLAS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
pub struct AtlasInput {
    pub max_width: u16,
    pub max_height: u16,
    #[serde(default = "default_padding")]
    pub padding: u16,
    #[serde(default)]
    pub extrude: u16,
    #[serde(default)]
    pub referenced_groups: Option<Vec<String>>,
    pub sprites: Vec<SpriteInput>,
}

fn default_padding() -> u16 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpriteInput {
    pub id: String,
    pub group: String,
    pub width: u16,
    pub height: u16,
    #[serde(default)]
    pub pixels: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AtlasEntry {
    pub id: String,
    pub group: String,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AtlasManifest {
    pub schema_version: u32,
    pub atlas_width: u16,
    pub atlas_height: u16,
    pub padding: u16,
    pub extrude: u16,
    pub sprite_area: u64,
    pub atlas_area: u64,
    pub padding_overhead: u64,
    pub occupancy_ratio: f64,
    pub culled_groups: Vec<String>,
    pub culled_count: usize,
    pub entries: Vec<AtlasEntry>,
}

#[derive(Debug, Clone)]
pub struct PackedAtlas {
    pub manifest: AtlasManifest,
    pub pixels: Option<Vec<u8>>,
}

pub fn pack_atlas(input: &AtlasInput) -> Result<PackedAtlas> {
    ensure!(
        input.max_width > 0 && input.max_height > 0,
        "atlas dimensions must be positive (got {}x{})",
        input.max_width,
        input.max_height
    );

    let ref_set: Option<BTreeSet<&str>> = input
        .referenced_groups
        .as_ref()
        .map(|groups| groups.iter().map(String::as_str).collect());

    let mut seen_ids = BTreeSet::new();
    let mut culled_groups = BTreeSet::new();
    let mut culled_count = 0usize;
    let mut active: Vec<&SpriteInput> = Vec::new();
    let mut has_pixels = false;

    for sprite in &input.sprites {
        ensure!(
            !sprite.id.trim().is_empty(),
            "sprite id must not be empty"
        );
        ensure!(
            seen_ids.insert(sprite.id.as_str()),
            "duplicate sprite id `{}`",
            sprite.id
        );
        ensure!(
            sprite.width > 0 && sprite.height > 0,
            "sprite `{}` must have positive dimensions (got {}x{})",
            sprite.id,
            sprite.width,
            sprite.height
        );

        if let Some(ref allowed) = ref_set
            && !allowed.contains(sprite.group.as_str())
        {
            culled_groups.insert(sprite.group.clone());
            culled_count += 1;
            continue;
        }

        if let Some(ref px) = sprite.pixels {
            let expected = (sprite.width as usize) * (sprite.height as usize);
            ensure!(
                px.len() == expected,
                "sprite `{}` pixel length mismatch: expected {expected} ({}x{}), got {}",
                sprite.id,
                sprite.width,
                sprite.height,
                px.len()
            );
            has_pixels = true;
        }

        active.push(sprite);
    }

    // Deterministic sort: group asc, height desc, width desc, id asc.
    active.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then_with(|| b.height.cmp(&a.height))
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| a.id.cmp(&b.id))
    });

    let pad = u32::from(input.padding);
    let ext = u32::from(input.extrude);
    let max_w = u32::from(input.max_width);
    let max_h = u32::from(input.max_height);

    let mut cur_x = pad;
    let mut cur_y = pad;
    let mut shelf_h = 0u32;
    let mut used_w = 0u32;
    let mut used_h = 0u32;
    let mut sprite_area = 0u64;

    let mut placements: BTreeMap<&str, (u16, u16, &SpriteInput)> = BTreeMap::new();

    for sprite in &active {
        let box_w = u32::from(sprite.width) + 2 * ext;
        let box_h = u32::from(sprite.height) + 2 * ext;

        if box_w + 2 * pad > max_w || box_h + 2 * pad > max_h {
            bail!(
                "sprite `{}` (group `{}`) exceeds atlas limit: requires {}x{} (with padding {} and extrude {}), max is {}x{}",
                sprite.id,
                sprite.group,
                box_w + 2 * pad,
                box_h + 2 * pad,
                pad,
                ext,
                max_w,
                max_h
            );
        }

        if cur_x + box_w + pad > max_w {
            cur_x = pad;
            cur_y += shelf_h + pad;
            shelf_h = 0;
        }

        if cur_y + box_h + pad > max_h {
            bail!(
                "atlas overflow while packing sprite `{}` (group `{}`): {}x{} does not fit in {}x{} at y={}",
                sprite.id,
                sprite.group,
                box_w,
                box_h,
                max_w,
                max_h,
                cur_y
            );
        }

        let x = (cur_x + ext) as u16;
        let y = (cur_y + ext) as u16;
        placements.insert(sprite.id.as_str(), (x, y, sprite));

        cur_x += box_w + pad;
        shelf_h = shelf_h.max(box_h);
        used_w = used_w.max(cur_x);
        used_h = used_h.max(cur_y + shelf_h + pad);
        sprite_area += u64::from(sprite.width) * u64::from(sprite.height);
    }

    let atlas_width = if active.is_empty() {
        0
    } else {
        used_w.min(max_w) as u16
    };
    let atlas_height = if active.is_empty() {
        0
    } else {
        used_h.min(max_h) as u16
    };

    let atlas_area = u64::from(atlas_width) * u64::from(atlas_height);
    let padding_overhead = atlas_area.saturating_sub(sprite_area);
    let occupancy_ratio = if atlas_area == 0 {
        0.0
    } else {
        sprite_area as f64 / atlas_area as f64
    };

    let mut entries: Vec<AtlasEntry> = placements
        .values()
        .map(|(x, y, s)| AtlasEntry {
            id: s.id.clone(),
            group: s.group.clone(),
            x: *x,
            y: *y,
            w: s.width,
            h: s.height,
        })
        .collect();
    // Stable manifest ordering: (group, id).
    entries.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| a.id.cmp(&b.id)));

    let pixels = if has_pixels && atlas_width > 0 && atlas_height > 0 {
        let aw = atlas_width as usize;
        let ah = atlas_height as usize;
        let mut buf = vec![0u8; aw * ah];
        let ext_i = input.extrude as isize;

        for (x, y, sprite) in placements.values() {
            if let Some(ref src) = sprite.pixels {
                let sw = sprite.width as usize;
                let sh = sprite.height as usize;
                let ox = *x as isize;
                let oy = *y as isize;

                for dy in -ext_i..(sh as isize + ext_i) {
                    let sy = dy.clamp(0, sh as isize - 1) as usize;
                    let dst_y = (oy + dy) as usize;
                    for dx in -ext_i..(sw as isize + ext_i) {
                        let sx = dx.clamp(0, sw as isize - 1) as usize;
                        let dst_x = (ox + dx) as usize;
                        buf[dst_y * aw + dst_x] = src[sy * sw + sx];
                    }
                }
            }
        }
        Some(buf)
    } else {
        None
    };

    Ok(PackedAtlas {
        manifest: AtlasManifest {
            schema_version: ATLAS_SCHEMA_VERSION,
            atlas_width,
            atlas_height,
            padding: input.padding,
            extrude: input.extrude,
            sprite_area,
            atlas_area,
            padding_overhead,
            occupancy_ratio,
            culled_groups: culled_groups.into_iter().collect(),
            culled_count,
            entries,
        },
        pixels,
    })
}

pub fn run_pack_atlas(manifest_path: &Path, out_dir: &Path, json_output: bool) -> Result<()> {
    let raw = fs::read_to_string(manifest_path)?;
    let input: AtlasInput = serde_json::from_str(&raw)?;
    let packed = pack_atlas(&input)?;

    fs::create_dir_all(out_dir)?;
    let manifest_out = out_dir.join("atlas.manifest.json");
    let manifest_json = serde_json::to_string_pretty(&packed.manifest)?;
    fs::write(&manifest_out, format!("{manifest_json}\n"))?;

    if let Some(ref px) = packed.pixels {
        fs::write(out_dir.join("atlas.bin"), px)?;
    }

    if json_output {
        println!("{manifest_json}");
    } else {
        println!(
            "packed {} sprite(s) into {}x{} (padding={}, extrude={}, overhead={} px², occupancy={:.1}%, culled={})",
            packed.manifest.entries.len(),
            packed.manifest.atlas_width,
            packed.manifest.atlas_height,
            packed.manifest.padding,
            packed.manifest.extrude,
            packed.manifest.padding_overhead,
            packed.manifest.occupancy_ratio * 100.0,
            packed.manifest.culled_count,
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sprites() -> Vec<SpriteInput> {
        vec![
            SpriteInput {
                id: "play".into(),
                group: "media".into(),
                width: 4,
                height: 4,
                pixels: Some(vec![0xAA; 16]),
            },
            SpriteInput {
                id: "pause".into(),
                group: "media".into(),
                width: 4,
                height: 6,
                pixels: Some(vec![0xBB; 24]),
            },
            SpriteInput {
                id: "wifi".into(),
                group: "status".into(),
                width: 5,
                height: 5,
                pixels: Some(vec![0xCC; 25]),
            },
            SpriteInput {
                id: "unused_icon".into(),
                group: "debug".into(),
                width: 8,
                height: 8,
                pixels: Some(vec![0xDD; 64]),
            },
        ]
    }

    #[test]
    fn order_independent_manifest_and_pixels() {
        let input_a = AtlasInput {
            max_width: 32,
            max_height: 32,
            padding: 1,
            extrude: 1,
            referenced_groups: Some(vec!["media".into(), "status".into()]),
            sprites: sample_sprites(),
        };

        let mut reversed = sample_sprites();
        reversed.reverse();
        let input_b = AtlasInput {
            sprites: reversed,
            ..input_a.clone()
        };

        let packed_a = pack_atlas(&input_a).expect("pack a");
        let packed_b = pack_atlas(&input_b).expect("pack b");

        assert_eq!(packed_a.manifest, packed_b.manifest);
        assert_eq!(packed_a.pixels, packed_b.pixels);
        assert_eq!(packed_a.manifest.culled_groups, vec!["debug"]);
        assert_eq!(packed_a.manifest.culled_count, 1);
        assert_eq!(packed_a.manifest.entries.len(), 3);
    }

    #[test]
    fn border_extrude_prevents_bleeding() {
        let input = AtlasInput {
            max_width: 24,
            max_height: 16,
            padding: 1,
            extrude: 1,
            referenced_groups: None,
            sprites: vec![
                SpriteInput {
                    id: "left".into(),
                    group: "ui".into(),
                    width: 2,
                    height: 2,
                    pixels: Some(vec![0x11; 4]),
                },
                SpriteInput {
                    id: "right".into(),
                    group: "ui".into(),
                    width: 2,
                    height: 2,
                    pixels: Some(vec![0x99; 4]),
                },
            ],
        };

        let packed = pack_atlas(&input).expect("pack");
        let px = packed.pixels.expect("pixels");
        let aw = packed.manifest.atlas_width as usize;

        for e in &packed.manifest.entries {
            let expected = if e.id == "left" { 0x11 } else { 0x99 };
            // Check 1px extruded ring around each sprite.
            for y in (e.y - 1)..=(e.y + e.h) {
                for x in (e.x - 1)..=(e.x + e.w) {
                    assert_eq!(
                        px[y as usize * aw + x as usize],
                        expected,
                        "bleed detected around `{}` at ({x},{y})",
                        e.id
                    );
                }
            }
        }
    }

    #[test]
    fn overflow_diagnostic_reports_sprite_and_limits() {
        let input = AtlasInput {
            max_width: 10,
            max_height: 10,
            padding: 1,
            extrude: 1,
            referenced_groups: None,
            sprites: vec![SpriteInput {
                id: "huge".into(),
                group: "ui".into(),
                width: 8,
                height: 8,
                pixels: None,
            }],
        };

        let err = pack_atlas(&input).expect_err("must overflow");
        let msg = err.to_string();
        assert!(msg.contains("huge"), "missing sprite id in: {msg}");
        assert!(msg.contains("10x10"), "missing limit in: {msg}");
    }

    #[test]
    fn padding_overhead_is_computed() {
        let input = AtlasInput {
            max_width: 32,
            max_height: 32,
            padding: 2,
            extrude: 0,
            referenced_groups: None,
            sprites: vec![SpriteInput {
                id: "dot".into(),
                group: "ui".into(),
                width: 4,
                height: 4,
                pixels: None,
            }],
        };

        let packed = pack_atlas(&input).expect("pack");
        assert_eq!(packed.manifest.sprite_area, 16);
        assert_eq!(packed.manifest.atlas_width, 8);
        assert_eq!(packed.manifest.atlas_height, 8);
        assert_eq!(packed.manifest.atlas_area, 64);
        assert_eq!(packed.manifest.padding_overhead, 48);
        assert!((packed.manifest.occupancy_ratio - 0.25).abs() < 1e-9);
    }
}
