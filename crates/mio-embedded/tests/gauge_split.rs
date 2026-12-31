use mio_embedded::ui::GaugeScaleCache;
use mio_embedded::{Canvas, Color, IRect, Input, StripBuffer, Theme, Ui, Xrgb8888};

const W: usize = 48;
const H: usize = 48;
const GAUGE_SZ: i32 = 40;

fn render_sweep(use_cache: bool) -> (u32, u64, usize) {
    let theme = Theme::DARK;
    let screen = IRect::new(0, 0, W as i32, H as i32);
    let mut full_px = [Xrgb8888(0); W * H];
    let mut cached_px = [Xrgb8888(0); W * H];
    let mut cache_buf = [Color::BLACK; (GAUGE_SZ as usize) * (GAUGE_SZ as usize)];
    let mut cache = GaugeScaleCache::new(&mut cache_buf);

    let mut dirty_pixels_total: u64 = 0;
    let mut uncached_draws: u32 = 0;

    // Sweep 0 -> 100 -> 0 in steps of 10.
    let mut percents = [0u8; 21];
    for (i, slot) in percents[..=10].iter_mut().enumerate() {
        *slot = (i * 10) as u8;
    }
    for i in 1..=10 {
        percents[10 + i] = ((10 - i) * 10) as u8;
    }

    for &pct in &percents {
        let mut full_surface = StripBuffer::<Xrgb8888>::new(screen, &mut full_px).unwrap();
        full_surface.clear(theme.bg);
        let full_frame = {
            let mut ui = Ui::new(&mut full_surface, screen, theme, Input::default());
            ui.gauge_cached(GAUGE_SZ, pct, "G", None)
        };
        assert!(full_frame.scale_redrawn);
        uncached_draws += 1;

        let mut cached_surface = StripBuffer::<Xrgb8888>::new(screen, &mut cached_px).unwrap();
        cached_surface.clear(theme.bg);
        let frame = {
            let mut ui = Ui::new(&mut cached_surface, screen, theme, Input::default());
            if use_cache {
                ui.gauge_cached(GAUGE_SZ, pct, "G", Some(&mut cache))
            } else {
                ui.gauge_cached(GAUGE_SZ, pct, "G", None)
            }
        };

        let area = (frame.dirty.width().max(0) as u64) * (frame.dirty.height().max(0) as u64);
        dirty_pixels_total += area;

        if !use_cache {
            assert_eq!(full_px, cached_px, "fallback mismatch at pct={pct}");
        }
    }

    let scale_draws = if use_cache {
        cache.scale_draws()
    } else {
        uncached_draws
    };
    let extra_bytes = if use_cache { cache.buffer_bytes() } else { 0 };
    (scale_draws, dirty_pixels_total, extra_bytes)
}

#[test]
fn gauge_cached_reuses_static_scale_and_shrinks_dirty_rect() {
    let (uncached_draws, uncached_dirty, uncached_bytes) = render_sweep(false);
    let (cached_draws, cached_dirty, cached_bytes) = render_sweep(true);

    assert_eq!(uncached_draws, 21);
    assert_eq!(cached_draws, 1);
    assert!(
        cached_dirty < uncached_dirty,
        "expected cached dirty pixels ({cached_dirty}) < uncached ({uncached_dirty})"
    );
    assert_eq!(uncached_bytes, 0);
    assert_eq!(
        cached_bytes,
        (GAUGE_SZ as usize) * (GAUGE_SZ as usize) * core::mem::size_of::<Color>()
    );
}

#[test]
fn gauge_cached_falls_back_when_buffer_too_small() {
    let theme = Theme::DARK;
    let screen = IRect::new(0, 0, W as i32, H as i32);
    let mut px_a = [Xrgb8888(0); W * H];
    let mut px_b = [Xrgb8888(0); W * H];
    let mut tiny = [Color::BLACK; 4];
    let mut cache = GaugeScaleCache::new(&mut tiny);

    let mut sa = StripBuffer::<Xrgb8888>::new(screen, &mut px_a).unwrap();
    sa.clear(theme.bg);
    let fa = Ui::new(&mut sa, screen, theme, Input::default()).gauge_cached(
        GAUGE_SZ,
        60,
        "G",
        None,
    );

    let mut sb = StripBuffer::<Xrgb8888>::new(screen, &mut px_b).unwrap();
    sb.clear(theme.bg);
    let fb = Ui::new(&mut sb, screen, theme, Input::default()).gauge_cached(
        GAUGE_SZ,
        60,
        "G",
        Some(&mut cache),
    );

    assert!(fa.scale_redrawn);
    assert!(fb.scale_redrawn);
    assert_eq!(fb.dirty, fb.rect);
    assert_eq!(cache.scale_draws(), 0);
    assert_eq!(px_a, px_b);
}
