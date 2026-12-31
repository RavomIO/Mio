use mio_embedded::{
    AnimKey, Animator, IRect, Input, Motion, Rgb565, StripBuffer, Style, Theme, Ui,
};

const SCREEN: IRect = IRect::new(0, 0, 128, 64);

fn run_frame(
    anim: &mut Animator<32, 32>,
    now_ms: u32,
    items: &[(&str, f32)],
    focus_key: Option<AnimKey>,
    pressed_key: Option<AnimKey>,
) -> (Vec<(String, f32, bool, bool)>, usize) {
    let mut pixels = [Rgb565(0); 128 * 64];
    let mut buf = StripBuffer::new(SCREEN, &mut pixels).unwrap();
    anim.begin_frame(now_ms);

    let mut ui = Ui::new(&mut buf, SCREEN, Theme::default(), Input::default()).with_animator(anim);
    if let Some(fk) = focus_key {
        ui = ui.with_focus_key(fk);
    }
    if let Some(pk) = pressed_key {
        ui = ui.with_pressed_key(pk);
    }

    let mut out = Vec::new();
    ui.with_key_scope("list", |ui| {
        for &(id, target) in items {
            ui.with_key(id, |ui| {
                let val = ui.animate_with(
                    AnimKey::from_bytes(b"list").combine(AnimKey::from_bytes(id.as_bytes())),
                    target,
                    Motion::new(0.2).ease_out(),
                );
                let resp = ui.button(id, Style::default());
                let pressed = ui.is_key_pressed(id);
                out.push((id.to_string(), val, resp.focused(), pressed));
            });
        }
    });
    let dup = ui.duplicate_key_count();
    (out, dup)
}

#[test]
fn anim_focus_and_pressed_follow_item_across_swap_and_prepend() {
    let mut anim: Animator<32, 32> = Animator::new();
    let list_scope = AnimKey::ROOT.combine(AnimKey::from_bytes(b"list"));
    let key_a = list_scope.combine(AnimKey::from_bytes(b"item-a"));
    let key_b = list_scope.combine(AnimKey::from_bytes(b"item-b"));

    // Frame 1: initial order [item-a (0.0), item-b (10.0)]
    let (r1, dup1) = run_frame(
        &mut anim,
        0,
        &[("item-a", 0.0), ("item-b", 10.0)],
        Some(key_a),
        Some(key_b),
    );
    assert_eq!(dup1, 0);
    assert!(r1[0].2, "item-a should be focused");
    assert!(!r1[0].3, "item-a should not be pressed");
    assert!(!r1[1].2, "item-b should not be focused");
    assert!(r1[1].3, "item-b should be pressed");

    // Frame 2: start animating item-a toward 100.0
    let (r2, _) = run_frame(
        &mut anim,
        50,
        &[("item-a", 100.0), ("item-b", 10.0)],
        Some(key_a),
        Some(key_b),
    );
    let a_mid = r2[0].1;
    assert!(a_mid > 0.0 && a_mid < 100.0, "item-a should be mid-flight: {a_mid}");

    // Frame 3: prepend item-new and swap item-a / item-b -> [item-new, item-b, item-a]
    let (r3, dup3) = run_frame(
        &mut anim,
        100,
        &[("item-new", 50.0), ("item-b", 10.0), ("item-a", 100.0)],
        Some(key_a),
        Some(key_b),
    );
    assert_eq!(dup3, 0);

    // item-new at index 0 should NOT inherit focus, pressed, or item-a's animation
    assert!(!r3[0].2);
    assert!(!r3[0].3);

    // item-b at index 1 keeps pressed state
    assert!(!r3[1].2);
    assert!(r3[1].3);

    // item-a at index 2 keeps focus AND continues its in-flight animation
    assert!(r3[2].2);
    assert!(!r3[2].3);
    assert!(r3[2].1 >= a_mid && r3[2].1 <= 100.0);
}

#[test]
fn duplicate_key_diagnostic_and_scope_isolation() {
    let mut pixels = [Rgb565(0); 128 * 64];
    let mut buf = StripBuffer::new(SCREEN, &mut pixels).unwrap();
    let mut ui = Ui::new(&mut buf, SCREEN, Theme::default(), Input::default());

    // Same key in different scopes -> zero duplicates
    ui.with_key_scope("scope-a", |ui| {
        ui.with_key("row-1", |ui| {
            let _ = ui.button("A1", Style::default());
        });
    });
    ui.with_key_scope("scope-b", |ui| {
        ui.with_key("row-1", |ui| {
            let _ = ui.button("B1", Style::default());
        });
    });
    assert_eq!(ui.duplicate_key_count(), 0);

    // Duplicate key in the same scope -> increments diagnostic counter
    ui.with_key_scope("scope-a", |ui| {
        ui.with_key("row-dup", |ui| {
            let _ = ui.button("D1", Style::default());
        });
        ui.with_key("row-dup", |ui| {
            let _ = ui.button("D2", Style::default());
        });
    });
    assert_eq!(ui.duplicate_key_count(), 1);
}

#[test]
fn unkeyed_widgets_keep_index_focus_compat() {
    let mut pixels = [Rgb565(0); 128 * 64];
    let mut buf = StripBuffer::new(SCREEN, &mut pixels).unwrap();
    let mut ui = Ui::new(&mut buf, SCREEN, Theme::default(), Input::default()).with_focus(1);

    let r0 = ui.button("First", Style::default());
    let r1 = ui.button("Second", Style::default());
    assert!(!r0.focused());
    assert!(r1.focused());
    assert_eq!(ui.duplicate_key_count(), 0);
}
