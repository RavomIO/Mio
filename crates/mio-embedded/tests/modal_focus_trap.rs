use mio_embedded::{
    DialogAction, FocusScopeStack, IRect, Input, Mono1, StripBuffer, Theme, Ui,
};

const SCREEN: IRect = IRect::new(0, 0, 128, 64);

#[test]
fn continuous_step_traps_focus_inside_dialog_and_restores_on_close() {
    let mut scopes = FocusScopeStack::new();
    let mut bg_focus = 2usize;
    let bg_count = 5usize;

    assert!(!scopes.is_active());
    assert_eq!(scopes.active_focus(bg_focus, bg_count), 2);

    // Open a 2-button modal dialog from background widget 2.
    assert!(scopes.push(1, bg_focus, 0, 2));
    assert!(scopes.is_active());
    assert_eq!(scopes.depth(), 1);

    // Forward cycling (Tab / encoder CW) stays within 0..2.
    for expected in [1, 0, 1, 0, 1, 0] {
        assert_eq!(scopes.step(1, &mut bg_focus, bg_count), expected);
        assert_eq!(bg_focus, 2, "background focus must not change while trapped");
    }

    // Backward cycling (Shift+Tab / encoder CCW) stays within 0..2.
    for expected in [1, 0, 1, 0] {
        assert_eq!(scopes.step(-1, &mut bg_focus, bg_count), expected);
        assert_eq!(bg_focus, 2, "background focus must not change while trapped");
    }

    // Closing restores original background widget.
    bg_focus = scopes.pop(bg_count);
    assert!(!scopes.is_active());
    assert_eq!(bg_focus, 2);
}

#[test]
fn nested_double_layer_dialogs_restore_each_layer() {
    let mut scopes = FocusScopeStack::new();
    let mut bg_focus = 3usize;
    let bg_count = 6usize;

    // Layer 1 opened from background index 3, with 3 controls.
    assert!(scopes.push(10, bg_focus, 0, 3));
    assert_eq!(scopes.step(1, &mut bg_focus, bg_count), 1);

    // Layer 2 opened from layer 1 index 1, with 2 controls.
    let parent_focus = scopes.active_focus(bg_focus, bg_count);
    assert!(scopes.push(20, parent_focus, 0, 2));
    assert_eq!(scopes.depth(), 2);

    assert_eq!(scopes.step(1, &mut bg_focus, bg_count), 1);
    assert_eq!(scopes.step(1, &mut bg_focus, bg_count), 0);

    // Close layer 2 -> restores layer 1 index 1.
    let restored_parent = scopes.pop(bg_count);
    assert_eq!(scopes.depth(), 1);
    assert_eq!(restored_parent, 1);
    assert_eq!(scopes.active_focus(bg_focus, bg_count), 1);

    // Close layer 1 -> restores background index 3.
    bg_focus = scopes.pop(bg_count);
    assert_eq!(scopes.depth(), 0);
    assert_eq!(bg_focus, 3);
}

#[test]
fn empty_dialog_traps_focus_at_zero_and_restores_on_close() {
    let mut scopes = FocusScopeStack::new();
    let mut bg_focus = 2usize;
    let bg_count = 4usize;

    assert!(scopes.push(99, bg_focus, 0, 0));
    assert_eq!(scopes.step(1, &mut bg_focus, bg_count), 0);
    assert_eq!(scopes.step(-1, &mut bg_focus, bg_count), 0);
    assert_eq!(scopes.active_focus(bg_focus, bg_count), 0);
    assert_eq!(bg_focus, 2);

    bg_focus = scopes.pop(bg_count);
    assert_eq!(bg_focus, 2);
}

#[test]
fn closing_after_origin_widget_removed_falls_back_to_zero() {
    let mut scopes = FocusScopeStack::new();
    let mut bg_focus = 4usize;

    assert!(scopes.push(7, bg_focus, 0, 2));
    // Background shrunk from 5 widgets to 3, so index 4 no longer exists.
    bg_focus = scopes.pop(3);
    assert_eq!(bg_focus, 0);

    // If background is completely empty, still returns 0 safely.
    assert!(scopes.push(8, 2, 0, 2));
    assert_eq!(scopes.pop(0), 0);
}

#[test]
fn dialog_scoped_cancel_restores_background_focus() {
    let mut pixels = [Mono1(false); 128 * 64];
    let mut scopes = FocusScopeStack::new();
    let mut bg_focus = 2usize;
    let bg_count = 4usize;
    let mut open = true;

    // Frame 1: open dialog (focus starts at 0 = NO button).
    {
        let mut strip = StripBuffer::new(SCREEN, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut strip, SCREEN, Theme::default(), Input::default())
            .with_focus(bg_focus);
        let action = ui.dialog_scoped(
            &mut open,
            "Confirm",
            "Close?",
            SCREEN,
            &mut scopes,
            42,
            &mut bg_focus,
            bg_count,
        );
        assert_eq!(action, DialogAction::None);
        assert!(open);
        assert_eq!(scopes.depth(), 1);
    }

    // Frame 2: confirm while focused on 0 (NO) -> cancels and restores bg_focus = 2.
    {
        let mut strip = StripBuffer::new(SCREEN, &mut pixels).unwrap();
        let input = Input {
            confirm: true,
            ..Input::default()
        };
        let mut ui = Ui::new(&mut strip, SCREEN, Theme::default(), input).with_focus(bg_focus);
        let action = ui.dialog_scoped(
            &mut open,
            "Confirm",
            "Close?",
            SCREEN,
            &mut scopes,
            42,
            &mut bg_focus,
            bg_count,
        );
        assert_eq!(action, DialogAction::Cancelled);
        assert!(!open);
        assert_eq!(scopes.depth(), 0);
        assert_eq!(bg_focus, 2);
    }
}
