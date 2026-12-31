use mio_embedded::{
    AnimContext, AnimKey, Animator, DamageList, IRect, Input, Motion, Rgb565, StripBuffer, Theme,
    Tone, Ui,
};

#[test]
fn reduced_motion_settles_inflight_transitions_without_replaying_history() {
    let mut anim = Animator::<8, 8>::new();
    let key_range = AnimKey::from_bytes(b"range");
    let key_len = AnimKey::from_bytes(b"length");
    let key_fade = AnimKey::from_bytes(b"fade");
    let rect = IRect::new(0, 0, 20, 20);

    // Frame 1: seed slots at initial values.
    anim.begin_frame(0);
    assert_eq!(anim.step_range(key_range, 0, 0.0, Motion::SPRING, Some(rect)), 0.0);
    assert_eq!(anim.step_length(key_len, 0, 0.0, Motion::SPRING, Some(rect)), 0.0);
    assert!(anim.fade(key_fade, 0, true, Motion::SPRING, Some(rect)) <= 0.01);

    // Frame 2: start finite transitions toward targets.
    anim.begin_frame(16);
    let mid_range = anim.step_range(key_range, 0, 1.0, Motion::SPRING, Some(rect));
    let mid_len = anim.step_length(key_len, 0, 100.0, Motion::SPRING, Some(rect));
    let mid_fade = anim.fade(key_fade, 0, true, Motion::SPRING, Some(rect));
    assert!(mid_range > 0.0 && mid_range < 1.0);
    assert!(mid_len > 0.0 && mid_len < 100.0);
    assert!(mid_fade > 0.0 && mid_fade < 1.0);
    assert!(anim.is_animating());

    // Disable motion mid-flight: transitions snap to final target once and stop animating.
    anim.set_reduced_motion(true);
    assert!(anim.reduced_motion());
    assert_eq!(anim.motion_scale(), 0.0);
    assert!(!anim.is_animating());

    anim.begin_frame(32);
    assert_eq!(anim.step_range(key_range, 0, 1.0, Motion::SPRING, Some(rect)), 1.0);
    assert_eq!(anim.step_length(key_len, 0, 100.0, Motion::SPRING, Some(rect)), 100.0);
    assert_eq!(anim.fade(key_fade, 0, true, Motion::SPRING, Some(rect)), 1.0);
    assert!(!anim.is_animating());
    let mut dirty = DamageList::<8>::new();
    anim.collect_damage(&mut dirty);
    assert!(!dirty.is_empty());

    // Next frame while still reduced: already settled, no duplicate completion/dirty rect.
    anim.begin_frame(48);
    assert_eq!(anim.step_range(key_range, 0, 1.0, Motion::SPRING, Some(rect)), 1.0);
    assert_eq!(anim.step_length(key_len, 0, 100.0, Motion::SPRING, Some(rect)), 100.0);
    assert_eq!(anim.fade(key_fade, 0, true, Motion::SPRING, Some(rect)), 1.0);
    let mut dirty2 = DamageList::<8>::new();
    anim.collect_damage(&mut dirty2);
    assert!(dirty2.is_empty());
    assert!(!anim.is_animating());

    // Restore motion: stays at final target without replaying historical frames.
    anim.set_reduced_motion(false);
    assert!(!anim.reduced_motion());
    assert_eq!(anim.motion_scale(), 1.0);

    anim.begin_frame(64);
    assert_eq!(anim.step_range(key_range, 0, 1.0, Motion::SPRING, Some(rect)), 1.0);
    assert_eq!(anim.step_length(key_len, 0, 100.0, Motion::SPRING, Some(rect)), 100.0);
    assert_eq!(anim.fade(key_fade, 0, true, Motion::SPRING, Some(rect)), 1.0);
    assert!(!anim.is_animating());
}

#[test]
fn motion_scale_nan_and_negative_clamp_to_reduced_motion() {
    let mut anim = Animator::<4, 4>::new();
    anim.set_motion_scale(-2.0);
    assert_eq!(anim.motion_scale(), 0.0);
    assert!(anim.reduced_motion());

    anim.set_reduced_motion(false);
    assert_eq!(anim.motion_scale(), 1.0);

    anim.set_motion_scale(f32::NAN);
    assert_eq!(anim.motion_scale(), 0.0);
    assert!(anim.reduced_motion());
}

fn render_spinner_buf(reduced: bool, phase: u32) -> [Rgb565; 16 * 16] {
    let screen = IRect::new(0, 0, 16, 16);
    let theme = Theme::default();
    let input = Input::default();
    let mut anim = Animator::<4, 4>::new();
    anim.set_reduced_motion(reduced);
    anim.begin_frame(16);

    let mut pixels = [Rgb565(0); 16 * 16];
    {
        let mut buf = StripBuffer::new(screen, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut buf, screen, theme, input).with_animator(&mut anim);
        ui.spinner(phase);
    }
    pixels
}

#[test]
fn spinner_renders_static_frame_under_reduced_motion() {
    // Normal mode: advancing phase changes rendered pixels.
    let a = render_spinner_buf(false, 0);
    let b = render_spinner_buf(false, 3);
    assert_ne!(a, b);

    // Reduced motion: advancing phase produces identical static output.
    let ra = render_spinner_buf(true, 0);
    let rb = render_spinner_buf(true, 3);
    let rc = render_spinner_buf(true, 7);
    assert_eq!(ra, rb);
    assert_eq!(ra, rc);
}

#[test]
fn toast_snaps_under_reduced_motion_and_stops_animating() {
    let theme = Theme::default();
    let input = Input::default();
    let screen = IRect::new(0, 0, 128, 64);
    let mut anim = Animator::<4, 4>::new();
    anim.set_reduced_motion(true);

    let mut pixels = [Rgb565(0); 128 * 64];
    anim.begin_frame(0);
    let open_rect = {
        let mut buf = StripBuffer::new(screen, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut buf, screen, theme, input).with_animator(&mut anim);
        ui.toast(true, Tone::Info, "Saved", screen)
    };
    assert!(!open_rect.is_empty());
    assert!(!anim.is_animating());

    anim.begin_frame(16);
    let closed_rect = {
        let mut buf = StripBuffer::new(screen, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut buf, screen, theme, input).with_animator(&mut anim);
        ui.toast(false, Tone::Info, "Saved", screen)
    };
    assert!(closed_rect.is_empty());
    assert!(!anim.is_animating());
}
