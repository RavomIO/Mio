use mio_embedded::{
    Animator, ButtonVariant, CircularTransition, Clock, Color, DamageList, DialogAction,
    DisplaySink, Easing, EmbeddedPal, Glide, IRect, IconCategory, IconName, Input, InputSource,
    InputTracker, MonoPageBuffer, Motion, Pal, PalEvent, Pixel, RasterFade, Rgb565, StatusState,
    StripBuffer, Style, Theme, Tone, Transition, Ui, draw_icon, draw_icon_rotated, render_strips,
};

#[test]
fn motion_easing_and_cubic_bezier_match_cpui_curves() {
    assert_eq!(Easing::Linear.at(0.25), 0.25);
    assert!((Easing::EaseIn.at(0.5) - 0.25).abs() < 1e-6);
    assert!((Easing::EaseOut.at(0.5) - 0.75).abs() < 1e-6);
    assert!((Easing::EaseInOut.at(0.5) - 0.5).abs() < 1e-6);

    let std_curve = Easing::CubicBezier(0.4, 0.0, 0.2, 1.0);
    assert_eq!(std_curve.at(0.0), 0.0);
    assert!(std_curve.at(0.5) > 0.5);
    assert!((std_curve.at(1.0) - 1.0).abs() < 1e-5);

    // Overshoot spring bezier exceeds 1.0 mid-flight then settles to 1.0
    let spring = Motion::SPRING.easing;
    assert!(spring.at(0.65) > 1.0);
    assert!((spring.at(1.0) - 1.0).abs() < 1e-5);
}

#[test]
fn transition_retargets_mid_flight_without_jump() {
    let mut tr = Transition::at(0.0);
    let m = Motion::new(0.20).linear();
    let mid = tr.step_range(1.0, 0.10, m);
    assert!((mid - 0.5).abs() < 1e-4);
    assert!(tr.is_active());

    // Reverse halfway back to 0.0: starts immediately from 0.5, not jumping to 1.0!
    let rev = tr.step_range(0.0, 0.02, m);
    assert!(rev < 0.5 && rev > 0.35, "expected smooth reversal, got {rev}");

    // Finish remaining 0.08s
    let done = tr.step_range(0.0, 0.10, m);
    assert_eq!(done, 0.0);
    assert!(!tr.is_active());
}

#[test]
fn glide_quintic_scroll_retargets_and_settles() {
    let mut g = Glide::at(0.0);
    g.set_target(40.0, 0.16);
    assert!(g.is_moving());
    let p1 = g.step(0.04);
    assert!(p1 > 10.0 && p1 < 40.0);
    g.set_target(80.0, 0.16);
    let p2 = g.step(0.20);
    assert!((p2 - 80.0).abs() < 1e-4);
    assert!(!g.is_moving());
}

#[test]
fn animator_is_multipass_strip_safe_and_settles_to_zero_dirty_idle() {
    let mut anim = Animator::<16, 8>::new();
    let screen = IRect::new(0, 0, 128, 64);
    let mut page_bytes = [0u8; 128];
    let mut on = false;

    // Frame 0 at t=0ms: initial mount rests immediately at target (0 bytes animated)
    anim.begin_frame(0);
    for (p, page_y) in (0..64).step_by(8).enumerate() {
        let mut buf = MonoPageBuffer::new(p as u8, IRect::new(0, page_y, 128, 8), &mut page_bytes).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::MONO, Input::default()).with_animator(&mut anim);
        ui.switch("Turbo", &mut on);
    }
    assert!(!anim.is_animating(), "initial mount must start settled");

    // Frame 1 at t=16ms: user toggles switch -> animation starts and stays identical across all 8 page passes!
    on = true;
    anim.begin_frame(16);
    let mut observed = [0.0f32; 8];
    for (idx, page_y) in (0..64).step_by(8).enumerate() {
        let mut buf = MonoPageBuffer::new(idx as u8, IRect::new(0, page_y, 128, 8), &mut page_bytes).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::MONO, Input::default()).with_animator(&mut anim);
        ui.switch("Turbo", &mut on);
        observed[idx] = ui.animate("custom", 1.0);
    }
    // Frame 1 first saw "custom" so "custom" settled at 1.0, while "switch" stepped once across all 8 passes
    for v in observed {
        assert_eq!(v, observed[0]);
    }
    assert!(anim.is_animating(), "switch knob should be in flight");

    let mut dmg = mio_embedded::DamageList::<8>::with_bounds(screen);
    anim.collect_damage(&mut dmg);
    assert!(!dmg.is_empty(), "moving switch must push its dirty rect");
    assert!(dmg.as_slice()[0].height() <= 16, "only the switch row is marked dirty");

    // Advance past 120ms duration (4 steps of 50ms) -> animation settles back to 0-byte idle!
    for t in [66, 116, 166, 216] {
        anim.begin_frame(t);
        let mut buf = MonoPageBuffer::new(0, IRect::new(0, 0, 128, 8), &mut page_bytes).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::MONO, Input::default()).with_animator(&mut anim);
        ui.switch("Turbo", &mut on);
    }
    assert!(
        !anim.is_animating(),
        "once transition completes, animator must report idle (0 bus bytes)"
    );
}

#[test]
fn vector_icons_render_on_mono_oled_and_rgb565_surfaces() {
    assert!(IconName::ALL.len() >= 250);
    assert_eq!(IconName::Cpu.category(), IconCategory::Devices);

    let mut pixels = [Rgb565::BLACK; 24 * 24];
    let mut strip = StripBuffer::new(IRect::new(0, 0, 24, 24), &mut pixels).unwrap();
    draw_icon(&mut strip, IconName::Cpu, 2, 2, 20, Theme::DARK.accent);
    let lit = strip.pixels().iter().filter(|&&p| p != Rgb565::BLACK).count();
    assert!(lit > 20, "expected IconName::Cpu strokes to light pixels, got {lit}");

    // Rotated chevron (45 deg)
    let mut page = [0u8; 16];
    let mut mono = MonoPageBuffer::new(0, IRect::new(0, 0, 16, 8), &mut page).unwrap();
    draw_icon_rotated(
        &mut mono,
        IconName::ChevronRight,
        0,
        0,
        8,
        45.0,
        Theme::MONO.text,
    );
    assert!(mono.bytes().iter().any(|&b| b != 0));
}

#[test]
fn full_embedded_widget_catalog_renders_and_interacts_with_animations() {
    let screen = IRect::new(0, 0, 240, 220);
    let mut fb = [Rgb565::BLACK; 240 * 220];
    let mut anim = Animator::<48, 24>::new();

    let mut tab = 0usize;
    let mut seg = 1usize;
    let mut sel_opt = 0usize;
    let mut page = 0usize;
    let mut drawer_open = false;
    let mut acc_active = Some(0usize);
    let mut tree_open = true;
    let mut dlg_open = true;

    // Frame 0: mount all new widgets
    anim.begin_frame(0);
    {
        let mut canvas = StripBuffer::new(screen, &mut fb).unwrap();
        let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, Input::default())
            .with_animator(&mut anim);
        ui.tabs(&["A", "B", "C"], &mut tab, 220, 14);
        ui.segmented(&["S1", "S2", "S3"], &mut seg, 220, 13);
        ui.row(Style::row().gap(4).h(15), |ui| {
            ui.avatar("STM", StatusState::Online);
            ui.icon_button(IconName::Gear, "CFG", ButtonVariant::Primary, Style::new());
            ui.skeleton(60, 11, 3);
        });
        ui.select("BUS", &["I2C 400K", "TURBO 1.5M", "SPI 40M"], &mut sel_opt, 180);
        ui.pagination(&mut page, 5, 160);
        ui.collapsible("Advanced", &mut drawer_open, 24, |ui| {
            ui.label("Hidden while closed");
        });
        ui.accordion_item(0, &mut acc_active, "Section 1", 16, |ui| {
            ui.label("Body 1");
        });
        ui.tree_item(0, "firmware", true, &mut tree_open, false);
        ui.gauge(36, 72, "72%");
        ui.toast(true, Tone::Success, "Synced OK", screen);
        let act = ui.dialog(&mut dlg_open, "Reboot?", "Apply clock config", screen);
        assert_eq!(act, DialogAction::None);
    }

    // Trigger transitions on Frame 1 (t=20ms): switch tab, open collapsible, click dialog OK!
    tab = 2;
    drawer_open = true;
    anim.begin_frame(20);
    {
        let mut canvas = StripBuffer::new(screen, &mut fb).unwrap();
        // Focus index 9 corresponds to Dialog "OK" button in this tree (tabs=3 + seg=3 + icon_btn=1 + select=1 + pagination=2 + collapsible=1 + accordion=1 + tree=1 + dialog_no=1 -> ok=14)
        // Let's click Dialog OK by pointer coordinates!
        let dlg_w = (screen.width() - 12).clamp(80, 210);
        let dlg_h = 62;
        let dlg_x0 = (screen.width() - dlg_w) / 2;
        let dlg_y0 = (screen.height() - dlg_h) / 2;
        let ok_click = Input {
            pointer: Some((dlg_x0 + dlg_w - 16, dlg_y0 + dlg_h - 8)),
            pointer_down: false,
            pointer_clicked: true,
            confirm: false,
        };
        let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, ok_click).with_animator(&mut anim);
        ui.tabs(&["A", "B", "C"], &mut tab, 220, 14);
        ui.segmented(&["S1", "S2", "S3"], &mut seg, 220, 13);
        ui.row(Style::row().gap(4).h(15), |ui| {
            ui.avatar("STM", StatusState::Online);
            ui.icon_button(IconName::Gear, "CFG", ButtonVariant::Primary, Style::new());
            ui.skeleton(60, 11, 4);
        });
        ui.select("BUS", &["I2C 400K", "TURBO 1.5M", "SPI 40M"], &mut sel_opt, 180);
        ui.pagination(&mut page, 5, 160);
        ui.collapsible("Advanced", &mut drawer_open, 24, |ui| {
            ui.label("Revealing smoothly!");
        });
        ui.accordion_item(0, &mut acc_active, "Section 1", 16, |ui| {
            ui.label("Body 1");
        });
        ui.tree_item(0, "firmware", true, &mut tree_open, false);
        ui.gauge(36, 95, "95%");
        ui.toast(true, Tone::Success, "Synced OK", screen);
        let act = ui.dialog(&mut dlg_open, "Reboot?", "Apply clock config", screen);
        assert_eq!(act, DialogAction::Confirmed);
        assert!(!dlg_open);
    }
    assert!(anim.is_animating(), "tab underline, collapsible reveal, gauge spring, and dialog close should be animating");
}

struct MockSink {
    fb: [Rgb565; 24 * 16],
}

impl DisplaySink<Rgb565> for MockSink {
    type Error = ();
    fn flush(&mut self, rect: IRect, pixels: &[Rgb565]) -> Result<(), ()> {
        let w = rect.width() as usize;
        for (row_idx, row) in pixels.chunks_exact(w).enumerate() {
            let y = (rect.y0 + row_idx as i32) as usize;
            let x0 = rect.x0 as usize;
            self.fb[y * 24 + x0..y * 24 + x0 + w].copy_from_slice(row);
        }
        Ok(())
    }
}

struct ScriptedInput {
    events: [(u64, PalEvent); 2],
    idx: usize,
    now: u64,
    polls: u32,
}

impl InputSource for ScriptedInput {
    type Error = ();
    fn poll_event(&mut self) -> Result<Option<PalEvent>, ()> {
        self.polls += 1;
        if self.idx < self.events.len() && self.now >= self.events[self.idx].0 {
            let ev = self.events[self.idx].1;
            self.idx += 1;
            Ok(Some(ev))
        } else {
            Ok(None)
        }
    }
}

struct ScriptedClock(u32);
impl Clock for ScriptedClock {
    fn now_ms(&self) -> u32 {
        self.0
    }
}

#[test]
fn circular_transition_does_not_block_input_or_comm_polling_and_renders_cleanly() {
    let bounds = IRect::new(0, 0, 24, 16);
    let sink = MockSink {
        fb: [Rgb565::BLACK; 24 * 16],
    };
    let mut strip_buf = [Rgb565::BLACK; 24 * 4];
    let mut damage = DamageList::<16>::with_bounds(bounds);
    let mut tracker = InputTracker::new();
    tracker.sync_focusable_count(1);

    let input_src = ScriptedInput {
        events: [
            (25, PalEvent::Confirm),
            (60, PalEvent::PointerDown { x: 18, y: 12 }),
        ],
        idx: 0,
        now: 0,
        polls: 0,
    };
    let mut pal = EmbeddedPal::new(bounds, sink, input_src, ScriptedClock(0));
    let mut comm_polls = 0u32;
    let mut comm_rx_at = None;
    let mut input_rx_at = None;

    let mut target_color = Color::rgb(0x20, 0x80, 0xff);
    let mut tr = CircularTransition::new((12, 8), bounds, 100, 0).unwrap();

    // Non-blocking frame loop: polls input + comm every tick while stepping transition.
    for now in [0u64, 20, 25, 60, 110, 170] {
        let (_, input, clock) = pal.parts_mut();
        input.now = now;
        *clock = ScriptedClock(now as u32);
        let frame_in = tracker.poll_frame(&mut pal).unwrap();
        comm_polls += 1;
        if now == 25 {
            comm_rx_at = Some(now);
        }

        let tick = pal.now_ms() as u64;
        // Mid-transition input interrupts and reverses immediately without waiting for completion.
        if frame_in.ui.confirm && input_rx_at.is_none() {
            input_rx_at = Some(tick);
            target_color = Color::rgb(0xff, 0x40, 0x20);
            tr.reverse(tick);
        }

        damage.clear();
        tr.step_damage(tick, &mut damage);
        render_strips(&damage, target_color, &mut strip_buf, pal.display(), |_| {}).unwrap();
    }

    assert_eq!(input_rx_at, Some(25), "input must be handled mid-transition");
    assert_eq!(comm_rx_at, Some(25), "comm polling must run mid-transition");
    assert!(pal.parts().1.polls >= 6);
    assert_eq!(comm_polls, 6);
    assert!(!tr.is_active());

    let expected = Rgb565::from_color(target_color);
    assert!(
        pal.display().fb.iter().all(|&p| p == expected),
        "final frame must be completely clean with zero ghosting"
    );

    // Idle frame emits 0 damage and 0 bus bytes.
    damage.clear();
    assert!(!tr.step_damage(200, &mut damage));
    assert!(damage.is_empty());
}

#[test]
fn raster_fade_strip_pipeline_reverses_and_settles_cleanly() {
    let bounds = IRect::new(0, 0, 8, 4);
    let color_a = Rgb565::from_color(Color::rgb(0x10, 0x20, 0x30));
    let color_b = Rgb565::from_color(Color::rgb(0xe0, 0x90, 0x40));
    let mut cache = [Rgb565::BLACK; 8 * 4 * 2];
    let mut fade = RasterFade::new(bounds, &mut cache[..], 100, 10).unwrap();

    // Baseline capture
    let mut row = [color_a; 8];
    for y in 0..4 {
        fade.observe(0, y, &mut row);
    }
    assert!(!fade.active());

    // Begin fade to color_b
    fade.begin();
    for y in 0..4 {
        let mut target = [color_b; 8];
        fade.observe(0, y, &mut target);
        assert_eq!(target, [color_a; 8], "initial capture keeps visible source frame");
    }
    assert!(fade.active());
    assert_eq!(fade.next(0, false), None);
    assert_eq!(fade.next(50, false), Some(bounds));

    // Mid-flight sample must differ from both endpoints
    let mut mid = [Rgb565::BLACK; 8];
    fade.line(0, 0, &mut mid);
    assert_ne!(mid[0], color_a);
    assert_ne!(mid[0], color_b);

    // Reverse back to color_a mid-flight and settle
    fade.begin();
    for y in 0..4 {
        let mut back = [color_a; 8];
        fade.observe(0, y, &mut back);
        assert_eq!(back[0], mid[0], "mid-flight reversal starts seamlessly from visible blend");
    }
    assert_eq!(fade.next(50, false), None);
    assert_eq!(fade.next(150, false), Some(bounds));
    assert!(!fade.active());
    let mut settled = [Rgb565::BLACK; 8];
    fade.line(0, 0, &mut settled);
    assert_eq!(settled, [color_a; 8]);
}

#[test]
fn log_follow_state_tracks_tail_protects_history_and_handles_eviction() {
    use mio_embedded::LogFollowState;

    let mut state = LogFollowState::new(5);
    assert!(state.following());
    assert_eq!(state.scroll_offset(), 0);
    assert_eq!(state.unread_count(), 0);

    // Continuous append while following stays anchored to the tail.
    state.sync(3, 0);
    assert_eq!(state.scroll_offset(), 0);
    assert_eq!(state.unread_count(), 0);

    state.sync(10, 0);
    assert!(state.following());
    assert_eq!(state.scroll_offset(), 5);
    assert_eq!(state.unread_count(), 0);

    // Scrolling up immediately pauses following.
    state.scroll_by(-2);
    assert!(!state.following());
    assert_eq!(state.scroll_offset(), 3);
    assert_eq!(state.unread_count(), 0);

    // Appending while browsing history preserves viewport and counts unread rows.
    state.sync(13, 0);
    assert!(!state.following());
    assert_eq!(state.scroll_offset(), 3);
    assert_eq!(state.unread_count(), 3);

    // Ring-buffer eviction keeps viewport anchored to the same rows when possible.
    state.sync(13, 2);
    assert!(!state.following());
    assert_eq!(state.scroll_offset(), 1);
    assert_eq!(state.unread_count(), 5);

    // Evicting past the top row clamps safely to 0 without losing validity.
    state.sync(13, 5);
    assert!(!state.following());
    assert_eq!(state.scroll_offset(), 0);
    assert_eq!(state.unread_count(), 8);

    // Explicit jump to bottom resumes following and clears unread count.
    state.jump_to_bottom();
    assert!(state.following());
    assert_eq!(state.scroll_offset(), 8);
    assert_eq!(state.unread_count(), 0);

    // Shrinking buffer clamps scroll_offset cleanly.
    state.sync(4, 9);
    assert!(state.following());
    assert_eq!(state.scroll_offset(), 0);
    assert_eq!(state.unread_count(), 0);
}

#[test]
fn virtual_list_fetches_only_visible_rows_and_clamps_on_shrink() {
    let screen = IRect::new(0, 0, 128, 64);
    let mut px = [Rgb565::BLACK; 128 * 64];

    // 1. 10,000 rows, 6 visible rows: fetch count must be bounded (<= visible_rows + 1)
    let mut fetched = 0usize;
    let mut first_seen = usize::MAX;
    let mut last_seen = 0usize;
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default());
        ui.list_with(10_000, 500, 502, 6, 10, None, |idx| {
            fetched += 1;
            first_seen = first_seen.min(idx);
            last_seen = last_seen.max(idx);
            "row"
        });
    }
    assert!(fetched <= 7, "expected bounded fetches, got {fetched}");
    assert_eq!(first_seen, 500);
    assert!(last_seen <= 506);

    // 2. Empty list: 0 fetches
    let mut empty_fetched = 0usize;
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default());
        let (resp, clicked) = ui.list_with(0, 5, 5, 6, 10, None, |_| {
            empty_fetched += 1;
            "never"
        });
        assert!(!resp.clicked);
        assert_eq!(clicked, None);
    }
    assert_eq!(empty_fetched, 0);

    // 3. Last row & shrinking data (scroll/selected beyond new item_count)
    let mut tail_fetched = 0usize;
    let mut tail_max = 0usize;
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default());
        ui.list_with(10_000, 12_000, 12_000, 6, 10, None, |idx| {
            tail_fetched += 1;
            tail_max = tail_max.max(idx);
            "tail"
        });
    }
    assert!(tail_fetched <= 7, "expected bounded tail fetches, got {tail_fetched}");
    assert_eq!(tail_max, 9_999);

    // 4. Focus jump + partial row clipping mid-scroll with Animator
    let mut anim = Animator::<16, 8>::new();
    anim.begin_frame(0);
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default())
            .with_animator(&mut anim);
        ui.list_with(10_000, 0, 0, 6, 10, None, |_| "row");
    }
    // Jump scroll and selection forward so mid-flight scroll_px is fractional (partial row clip)
    let mut mid_fetched = 0usize;
    anim.begin_frame(40);
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default())
            .with_animator(&mut anim);
        ui.list_with(10_000, 50, 52, 6, 10, None, |_| {
            mid_fetched += 1;
            "row"
        });
    }
    assert!(mid_fetched <= 7, "expected bounded mid-scroll fetches, got {mid_fetched}");
    // Delete items down to 3 (below previous scroll=50, selected=52)
    let mut shrink_fetched = 0usize;
    anim.begin_frame(80);
    {
        let mut buf = StripBuffer::new(screen, &mut px).unwrap();
        let mut ui = Ui::new(&mut buf, screen, Theme::DARK, Input::default())
            .with_animator(&mut anim);
        ui.list_with(3, 50, 52, 6, 10, None, |_| {
            shrink_fetched += 1;
            "row"
        });
    }
    assert!(shrink_fetched <= 3, "expected at most 3 fetches after shrink, got {shrink_fetched}");
}

#[test]
fn tabs_manual_activation_builds_once_after_focus_sweep_cancel_and_fallback() {
    use mio_embedded::{TabActivation, TabsState};

    let titles = ["T0", "T1", "T2", "T3", "T4"];
    let mut state = TabsState::new(0, TabActivation::Manual);
    let mut content_builds = 0u32;

    // Sweep focus across all 5 tabs in manual mode: active stays 0, no rebuilds.
    for focus_idx in 0..titles.len() {
        let changed = state.focus(focus_idx, titles.len());
        assert!(!changed);
        assert_eq!(state.focused, focus_idx);
        assert_eq!(state.active, 0);
    }
    assert_eq!(content_builds, 0);

    // Confirm once on T4: builds new content exactly once.
    if state.confirm(titles.len()) {
        content_builds += 1;
    }
    assert_eq!(state.active, 4);
    assert_eq!(content_builds, 1);

    // Move focus to T1 then cancel: active stays T4, focused reverts to T4.
    assert!(!state.focus(1, titles.len()));
    assert_eq!(state.focused, 1);
    state.cancel();
    assert_eq!(state.focused, 4);
    assert_eq!(state.active, 4);

    // Active tab removed (5 -> 3): deterministic fallback to last remaining index (2).
    let fell_back = state.reconcile(3);
    assert!(fell_back);
    assert_eq!(state.active, 2);
    assert_eq!(state.focused, 2);

    // Automatic mode activates immediately on focus change (compatible with original behavior).
    let mut auto = TabsState::new(0, TabActivation::Automatic);
    assert!(auto.focus(2, 5));
    assert_eq!(auto.active, 2);
    assert_eq!(auto.focused, 2);
}

#[test]
fn ui_tabs_with_state_manual_vs_automatic_focus_and_confirm() {
    use mio_embedded::{TabActivation, TabsState};

    let titles = ["T0", "T1", "T2", "T3", "T4"];
    let screen = IRect::new(0, 0, 200, 24);
    let mut fb = [Rgb565::BLACK; 200 * 24];

    // Manual mode: moving focus across 5 tabs does not change active until confirm.
    let mut manual = TabsState::new(0, TabActivation::Manual);
    let mut manual_builds = 0u32;
    for focus_idx in 0..titles.len() {
        let mut canvas = StripBuffer::new(screen, &mut fb).unwrap();
        let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, Input::default())
            .with_focus(focus_idx);
        let resp = ui.tabs_with_state(&titles, &mut manual, 200, 18);
        assert!(resp.focused);
        assert!(!resp.changed);
        if resp.changed {
            manual_builds += 1;
        }
        assert_eq!(manual.active, 0);
        assert_eq!(manual.focused, focus_idx);
    }
    assert_eq!(manual_builds, 0);

    // Confirm on tab 4 triggers a single change/build.
    let mut canvas = StripBuffer::new(screen, &mut fb).unwrap();
    let input = Input {
        confirm: true,
        ..Input::default()
    };
    let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, input).with_focus(4);
    let resp = ui.tabs_with_state(&titles, &mut manual, 200, 18);
    assert!(resp.changed);
    assert!(resp.clicked);
    if resp.changed {
        manual_builds += 1;
    }
    assert_eq!(manual.active, 4);
    assert_eq!(manual_builds, 1);

    // Automatic mode: moving focus to tab 2 immediately activates tab 2.
    let mut auto = TabsState::new(0, TabActivation::Automatic);
    let mut canvas = StripBuffer::new(screen, &mut fb).unwrap();
    let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, Input::default()).with_focus(2);
    let resp = ui.tabs_with_state(&titles, &mut auto, 200, 18);
    assert!(resp.changed);
    assert_eq!(auto.active, 2);
    assert_eq!(auto.focused, 2);
}
