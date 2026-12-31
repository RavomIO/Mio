use mio_embedded::SpinnerClock;

#[test]
fn eight_steps_per_sec_at_60hz_coalesces_redraws() {
    let mut clock = SpinnerClock::from_steps_per_sec(SpinnerClock::DEFAULT_PHASES, 8);
    assert_eq!(clock.phases(), 8);
    assert_eq!(clock.period_ms(), 1000);

    let mut redraws = 0u32;
    let mut last_phase = None;
    let mut ticks = 0u32;

    // 10 seconds at ~60 Hz (16/17 ms alternating, exact 1000 ms per 60 ticks).
    let mut now_ms = 0u64;
    for frame in 0..600u64 {
        ticks += 1;
        let (phase, changed, next_wake) = clock.poll(now_ms);
        assert!(next_wake.is_some());
        assert!(next_wake.unwrap() > now_ms);
        if changed {
            assert_ne!(last_phase, Some(phase), "never redraw identical phase");
            last_phase = Some(phase);
            redraws += 1;
        }
        now_ms += if frame % 3 == 0 { 16 } else { 17 };
    }

    assert_eq!(ticks, 600);
    // 10 s * 8 steps/s = 80 transitions (+ initial frame = 81).
    assert!((80..=82).contains(&redraws), "unexpected redraws: {redraws}");
}

#[test]
fn eight_steps_per_sec_with_jitter_clock_never_redraws_same_phase() {
    let mut clock = SpinnerClock::from_steps_per_sec(SpinnerClock::DEFAULT_PHASES, 8);
    let mut now_ms = 0u64;
    let mut redraws = 0u32;
    let mut last_phase = None;

    // Deterministic jittery deltas between 5 ms and 45 ms across 10 seconds.
    const JITTER: [u64; 8] = [5, 29, 11, 45, 7, 19, 37, 13];
    let mut idx = 0usize;
    while now_ms < 10_000 {
        let (phase, changed, next_wake) = clock.poll(now_ms);
        assert!(next_wake.unwrap() > now_ms);
        if changed {
            assert_ne!(last_phase, Some(phase));
            last_phase = Some(phase);
            redraws += 1;
        }
        now_ms += JITTER[idx % JITTER.len()];
        idx += 1;
    }

    assert!((78..=82).contains(&redraws), "unexpected redraws: {redraws}");
}

#[test]
fn hidden_does_not_schedule_and_resume_does_not_catch_up() {
    let mut clock = SpinnerClock::from_steps_per_sec(8, 8);
    let (p0, changed0, wake0) = clock.poll(0);
    assert_eq!(p0, 0);
    assert!(changed0);
    assert_eq!(wake0, Some(125));

    // Hide during occlusion: no wakeups scheduled.
    clock.set_visible(false, 100);
    assert_eq!(clock.next_wake_ms(100), None);
    let (_, changed_hidden, wake_hidden) = clock.poll(500);
    assert!(!changed_hidden);
    assert_eq!(wake_hidden, None);

    // Resume after 5 seconds: re-anchors epoch to 5000 ms, starts cleanly at phase 0.
    clock.set_visible(true, 5_000);
    let (p_resume, changed_resume, wake_resume) = clock.poll(5_000);
    assert_eq!(p_resume, 0);
    assert!(changed_resume);
    assert_eq!(wake_resume, Some(5_125));
}

#[test]
fn complete_stops_wakeups_immediately() {
    let mut clock = SpinnerClock::from_steps_per_sec(8, 8);
    let (_, changed, wake) = clock.poll(0);
    assert!(changed);
    assert_eq!(wake, Some(125));

    // External completion arrives at 10 ms: no need to wait for 125 ms.
    clock.complete();
    assert!(!clock.is_active());
    assert_eq!(clock.next_wake_ms(10), None);
    let (_, changed_after, wake_after) = clock.poll(10);
    assert!(!changed_after);
    assert_eq!(wake_after, None);
}

#[test]
fn zero_inputs_are_clamped_safely() {
    let mut clock = SpinnerClock::new(0, 0);
    assert_eq!(clock.phases(), 1);
    assert_eq!(clock.period_ms(), 1);
    let (phase, changed, wake) = clock.poll(0);
    assert_eq!(phase, 0);
    assert!(changed);
    assert_eq!(wake, Some(1));
}
