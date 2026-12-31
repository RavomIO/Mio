use mio_embedded::{
    Canvas, CanvasDamage, ClippedCanvas, Color, DamageList, IRect, Input, Rgb565, StripBuffer,
    Theme, Ui, canvas_local_clip,
};

const TILE_W: i32 = 8;
const TILE_H: i32 = 8;
const COLS: usize = 4;
const ROWS: usize = 4;
const CANVAS_W: i32 = (COLS as i32) * TILE_W;
const CANVAS_H: i32 = (ROWS as i32) * TILE_H;

fn tile_local_rect(col: usize, row: usize) -> IRect {
    IRect::new((col as i32) * TILE_W, (row as i32) * TILE_H, TILE_W, TILE_H)
}

fn tile_color(col: usize, row: usize, version: u8) -> Color {
    let r = ((col * 40 + version as usize * 25) % 256) as u8;
    let g = ((row * 50 + version as usize * 35) % 256) as u8;
    let b = (((col + row) * 30 + version as usize * 15) % 256) as u8;
    Color::rgb(r, g, b)
}

fn draw_tiled_canvas<C: Canvas + ?Sized>(
    canvas: &mut C,
    rect: IRect,
    local_clip: IRect,
    versions: &[[u8; COLS]; ROWS],
) -> usize {
    let mut decoded_tiles = 0;
    for (row, row_versions) in versions.iter().enumerate() {
        for (col, &ver) in row_versions.iter().enumerate() {
            let local_tile = tile_local_rect(col, row);
            if local_tile.intersect(local_clip).is_empty() {
                continue;
            }
            decoded_tiles += 1;
            let screen_tile = IRect::new(
                rect.x0 + local_tile.x0,
                rect.y0 + local_tile.y0,
                TILE_W,
                TILE_H,
            );
            canvas.fill_rect(screen_tile, tile_color(col, row, ver));
        }
    }
    decoded_tiles
}

#[test]
fn single_tile_change_decodes_only_changed_tile_and_matches_full_redraw() {
    let mut versions = [[0u8; COLS]; ROWS];
    let screen = IRect::new(0, 0, 64, 64);
    let canvas_rect = IRect::new(10, 12, CANVAS_W, CANVAS_H);

    // Baseline full render.
    let mut fb_buf_a = [Rgb565(0); 64 * 64];
    let mut fb_buf_b = [Rgb565(0); 64 * 64];
    let mut fb_incremental = StripBuffer::new(screen, &mut fb_buf_a).unwrap();
    let mut fb_full = StripBuffer::new(screen, &mut fb_buf_b).unwrap();

    let mut damage: CanvasDamage<4> = CanvasDamage::new();
    let mut out: DamageList<8> = DamageList::new();
    assert!(damage.take_screen_damage(canvas_rect, &mut out));
    assert_eq!(out.as_slice(), &[canvas_rect]);
    out.clear();

    let initial_decoded = draw_tiled_canvas(
        &mut fb_incremental,
        canvas_rect,
        canvas_local_clip(canvas_rect, screen),
        &versions,
    );
    assert_eq!(initial_decoded, COLS * ROWS);

    // Mutate only tile (2, 1) and submit its local dirty rect.
    versions[1][2] = 1;
    damage.push_local(tile_local_rect(2, 1));
    assert!(damage.take_screen_damage(canvas_rect, &mut out));
    assert_eq!(out.len(), 1);

    let mut decoded_on_dirty = 0;
    for dirty in out.as_slice() {
        let mut clipped = ClippedCanvas::new(&mut fb_incremental, *dirty);
        let mut ui = Ui::new(&mut clipped, canvas_rect, Theme::default(), Input::default());
        ui.canvas_area_damaged(CANVAS_W, CANVAS_H, |c, rect, local_clip, _theme| {
            decoded_on_dirty += draw_tiled_canvas(c, rect, local_clip, &versions);
        });
    }
    assert_eq!(decoded_on_dirty, 1, "unrelated tiles must not be decoded");

    // Compare pixels against a full redraw.
    draw_tiled_canvas(
        &mut fb_full,
        canvas_rect,
        canvas_local_clip(canvas_rect, screen),
        &versions,
    );
    assert_eq!(fb_buf_a, fb_buf_b);
}

#[test]
fn empty_change_version_bump_scroll_move_and_overflow() {
    let mut damage: CanvasDamage<2> = CanvasDamage::new();
    let mut out: DamageList<4> = DamageList::new();
    let r0 = IRect::new(4, 4, 32, 32);

    // First commit always emits full rect.
    assert!(damage.take_screen_damage(r0, &mut out));
    assert_eq!(out.as_slice(), &[r0]);
    out.clear();

    // Empty local damage + same version + same rect -> no redraw.
    assert!(!damage.take_screen_damage(r0, &mut out));
    assert!(out.is_empty());

    // Version bump triggers full region rebuild.
    damage.bump_version();
    assert!(damage.take_screen_damage(r0, &mut out));
    assert_eq!(out.as_slice(), &[r0]);
    out.clear();

    // Parent scroll / move emits both old and new screen rects (disjoint here to verify both survive).
    let r1 = IRect::new(4, 40, 32, 32);
    assert!(damage.take_screen_damage(r1, &mut out));
    assert_eq!(out.len(), 2);
    assert!(out.as_slice().contains(&r0));
    assert!(out.as_slice().contains(&r1));
    out.clear();

    // Capacity exhaustion marks overflowed and emits full screen_rect.
    damage.push_local(IRect::new(0, 0, 2, 2));
    damage.push_local(IRect::new(10, 0, 2, 2));
    damage.push_local(IRect::new(20, 0, 2, 2));
    assert!(damage.is_overflowed());
    assert!(damage.take_screen_damage(r1, &mut out));
    assert_eq!(out.as_slice(), &[r1]);
    assert!(!damage.is_overflowed());
}

#[test]
fn external_invalidation_clip_inverse_transforms_to_local_coords() {
    let canvas_rect = IRect::new(10, 10, CANVAS_W, CANVAS_H);
    let external_clip = IRect::new(0, 10, 18, 8); // overlaps only tile (0, 0)
    let local = canvas_local_clip(canvas_rect, external_clip);
    assert_eq!(local, IRect::new(0, 0, 8, 8));

    let disjoint_clip = IRect::new(0, 0, 5, 5);
    assert_eq!(canvas_local_clip(canvas_rect, disjoint_clip), IRect::EMPTY);
}
