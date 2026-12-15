use auto_click::{
    core::{
        action::*,
        engine::{Engine, FocusStatus, Input, InputKind, State},
        fake::*,
    },
    platform::{normalize_virtual_desktop, within_tolerance},
};
use std::{
    thread,
    time::{Duration, Instant},
};

fn fast_playback() -> Playback {
    Playback {
        countdown_ms: 0,
        min_interval_ms: 1,
        max_actions_per_second: 1000,
        loop_delay_ms: 1,
        focus: FocusConfig {
            auto_focus_on_start: false,
            stabilize_ms: 0,
            ..FocusConfig::default()
        },
        click: ClickConfig {
            position_tolerance_px: 1,
            settle_delay_ms: 0,
            min_hold_ms: 0,
            position_timeout_ms: 100,
            max_reposition_attempts: 3,
            debug_logging: false,
        },
        ..Playback::default()
    }
}

fn click_step(name: &str, x: f64, y: f64, count: u32, hold_ms: u64, interval_ms: u64) -> Step {
    Step::new(
        name,
        Action::Click {
            position: Position {
                x,
                y,
                mode: Coordinates::Client,
            },
            button: Button::Left,
            count,
            hold_ms,
            interval_ms,
        },
    )
}

fn wait_until(cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Timed out waiting for condition"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn logical_clicks_counted_separately_from_moves_and_raw_inputs() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    let steps = vec![
        Step::new(
            "Move only",
            Action::Move {
                position: Position {
                    x: 10.0,
                    y: 20.0,
                    mode: Coordinates::Client,
                },
            },
        ),
        click_step("Double click", 50.0, 60.0, 2, 2, 2),
    ];
    engine
        .start(steps, fast_playback(), Box::new(backend))
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(
        snap.logical_clicks, 2,
        "Move must not count as a logical click"
    );
    assert_eq!(
        snap.actions, 5,
        "1 move + 2 down + 2 up = 5 low-level inputs"
    );
    let inputs = &obs.lock().unwrap().inputs;
    assert!(matches!(inputs[0].1, Input::Move(_)));
    assert!(matches!(inputs[1].1, Input::Button(Button::Left, true, _)));
    assert!(matches!(inputs[2].1, Input::Button(Button::Left, false, _)));
    assert!(matches!(inputs[3].1, Input::Button(Button::Left, true, _)));
    assert!(matches!(inputs[4].1, Input::Button(Button::Left, false, _)));
}

#[test]
fn foreground_min_hold_duration_is_enforced() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    obs.lock().unwrap().mouse_foreground = true;
    let mut pb = fast_playback();
    pb.click.min_hold_ms = 35;
    engine
        .start(
            vec![click_step("Short click", 50.0, 50.0, 1, 5, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    assert_eq!(engine.snapshot().state, State::Completed);
    let inputs = &obs.lock().unwrap().inputs;
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs[1].0.duration_since(inputs[0].0) >= Duration::from_millis(30),
        "Foreground click must honor min_hold_ms"
    );
}

#[test]
fn stop_on_focus_loss_preserves_safe_default() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
    }
    let pb = fast_playback();
    assert_eq!(pb.focus.policy, FocusPolicy::StopOnFocusLoss);
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 1, 5, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Error);
    assert!(obs.lock().unwrap().inputs.is_empty());
    assert!(obs.lock().unwrap().cleanups > 0);
}

#[test]
fn pause_until_focused_waits_and_resumes_without_losing_clicks() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::PauseUntilFocused;
    pb.focus.resume_on_recover = true;
    engine
        .start(
            vec![click_step("Click", 20.0, 30.0, 3, 2, 2)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| engine.snapshot().state == State::WaitingForFocus);
    assert!(obs.lock().unwrap().inputs.is_empty());
    // Target regains focus
    obs.lock().unwrap().focus = FocusStatus::Focused;
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.logical_clicks, 3);
    assert_eq!(snap.focus_recoveries, 1);
}

#[test]
fn auto_refocus_succeeds_after_retry_and_completes_all_clicks() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = Some(2);
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::AutoRefocus;
    pb.focus.max_attempts = 4;
    pb.focus.cooldown_ms = 50;
    pb.focus.timeout_ms = 5_000;
    engine
        .start(
            vec![click_step("Click", 40.0, 40.0, 2, 2, 2)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.logical_clicks, 2);
    assert_eq!(snap.focus_recoveries, 1);
    assert_eq!(obs.lock().unwrap().refocus_attempts, 2);
}

#[test]
fn auto_refocus_stops_cleanly_when_windows_refuses_activation() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = None; // Windows refuses SetForegroundWindow
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::AutoRefocus;
    pb.focus.max_attempts = 2;
    pb.focus.cooldown_ms = 50;
    pb.focus.timeout_ms = 2_000;
    engine
        .start(
            vec![click_step("Click", 40.0, 40.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::RecoveryFailed);
    assert_eq!(obs.lock().unwrap().refocus_attempts, 2);
    assert!(obs.lock().unwrap().inputs.is_empty());
}

#[test]
fn auto_refocus_respects_restore_minimized_setting() {
    // 1. restore_minimized = false must NOT restore minimized window
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Minimized;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::AutoRefocus;
    pb.focus.restore_minimized = false;
    pb.focus.cooldown_ms = 50;
    engine
        .start(
            vec![click_step("Click", 40.0, 40.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    assert_eq!(engine.snapshot().state, State::RecoveryFailed);
    assert!(!obs.lock().unwrap().restore_minimized_seen);

    // 2. restore_minimized = true restores and completes
    let engine2 = Engine::new();
    let (backend2, obs2) = FakeInput::new();
    {
        let mut o = obs2.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Minimized;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb2 = fast_playback();
    pb2.focus.policy = FocusPolicy::AutoRefocus;
    pb2.focus.restore_minimized = true;
    pb2.focus.cooldown_ms = 50;
    engine2
        .start(
            vec![click_step("Click", 40.0, 40.0, 1, 2, 0)],
            pb2,
            Box::new(backend2),
        )
        .unwrap();
    wait_until(|| !engine2.snapshot().state.active());
    assert_eq!(engine2.snapshot().state, State::Completed);
    assert!(obs2.lock().unwrap().restore_minimized_seen);
    assert_eq!(engine2.snapshot().logical_clicks, 1);
}

#[test]
fn target_closing_during_recovery_transitions_to_target_unavailable() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::PauseUntilFocused;
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| engine.snapshot().state == State::WaitingForFocus);
    obs.lock().unwrap().focus = FocusStatus::Unavailable;
    wait_until(|| !engine.snapshot().state.active());
    assert_eq!(engine.snapshot().state, State::TargetUnavailable);
}

#[test]
fn manual_pause_and_emergency_stop_override_focus_recovery() {
    // Manual pause during WaitingForFocus must NOT auto-resume when focus returns
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::PauseUntilFocused;
    pb.focus.resume_on_recover = true;
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| engine.snapshot().state == State::WaitingForFocus);
    engine.pause();
    assert_eq!(engine.snapshot().state, State::Paused);
    obs.lock().unwrap().focus = FocusStatus::Focused;
    thread::sleep(Duration::from_millis(120));
    assert_eq!(
        engine.snapshot().state,
        State::Paused,
        "Automatic focus return must never override manual pause"
    );
    assert!(obs.lock().unwrap().inputs.is_empty());
    // Emergency stop cleanly exits
    engine.shutdown();
    assert_eq!(engine.snapshot().state, State::Idle);
}

#[test]
fn focus_loss_during_hold_releases_cleanly_and_never_duplicates_click() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Focused;
        // Drop focus right after the 1st emitted input (ButtonDown of click #1)
        o.lose_focus_after_emit = Some(1);
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.focus.policy = FocusPolicy::AutoRefocus;
    pb.focus.cooldown_ms = 50;
    engine
        .start(
            vec![click_step("Two clicks", 50.0, 50.0, 2, 20, 5)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    let o = obs.lock().unwrap();
    let downs = o
        .inputs
        .iter()
        .filter(|(_, i)| matches!(i, Input::Button(Button::Left, true, _)))
        .count();
    assert_eq!(
        downs, 2,
        "Click #1 was interrupted during hold and must NOT be duplicated; total downs must be 2"
    );
    assert_eq!(
        snap.logical_clicks, 1,
        "Only click #2 completed uninterrupted; click #1 was interrupted mid-hold"
    );
    assert!(o.cleanups >= 2, "Pause cleanup + final cleanup must run");
}

#[test]
fn mixed_backend_validation_does_not_require_focus_for_background_mouse() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = false; // Background mouse
        o.keyboard_foreground = true; // Foreground keyboard (unused by click step)
        o.focus = FocusStatus::Unfocused;
    }
    let pb = fast_playback(); // StopOnFocusLoss
    engine
        .start(
            vec![click_step("BG Click", 50.0, 50.0, 2, 2, 2)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(
        snap.state,
        State::Completed,
        "Background mouse step must not fail when unfocused just because keyboard is foreground"
    );
    assert_eq!(snap.logical_clicks, 2);
    assert!(
        obs.lock()
            .unwrap()
            .validate_kinds
            .contains(&InputKind::Mouse)
    );
}

#[test]
fn virtual_desktop_normalization_handles_negative_multi_monitor_coordinates() {
    // Dual monitor: left monitor [-1920..0), primary [0..1920), height 1080 -> total width 3840
    let (nx0, ny0) = normalize_virtual_desktop(-1920, 0, -1920, 0, 3840, 1080);
    assert_eq!((nx0, ny0), (0, 0));
    let (nx_end, ny_end) = normalize_virtual_desktop(1919, 1079, -1920, 0, 3840, 1080);
    assert_eq!((nx_end, ny_end), (65535, 65535));
    // Boundary at x=0 (start of primary monitor) should be near midpoint
    let (nx_mid, _) = normalize_virtual_desktop(0, 540, -1920, 0, 3840, 1080);
    assert!((nx_mid - 32776).abs() <= 1);
    assert!(within_tolerance((100, 200), (101, 199), 1));
    assert!(!within_tolerance((100, 200), (102, 200), 1));
}

#[test]
fn legacy_profile_json_without_focus_or_click_config_deserializes_with_defaults() {
    let legacy = serde_json::json!({
        "version": 1,
        "id": "legacy-1",
        "name": "Old Profile",
        "description": "",
        "created": 1000,
        "modified": 1000,
        "target": { "process": "", "title": "" },
        "mouse_backend": "Foreground",
        "keyboard_backend": "Foreground",
        "playback": {
            "speed": 1.0,
            "repeats": 1,
            "loop_delay_ms": 100,
            "countdown_ms": 0,
            "min_interval_ms": 5,
            "max_actions_per_second": 200,
            "restore_cursor": false,
            "pause_on_input": false
        },
        "points": [],
        "actions": [],
        "recording": [],
        "source": 0,
        "hotkeys": ["F5", "F6", "F7", "F8", "F9", "CTRL+SHIFT+ESC", "SHIFT+F5"]
    });
    let p: Profile = serde_json::from_value(legacy).unwrap();
    p.validate(&[]).unwrap();
    assert_eq!(p.playback.focus.policy, FocusPolicy::StopOnFocusLoss);
    assert!(p.playback.focus.auto_focus_on_start);
    assert_eq!(p.playback.focus.stabilize_ms, 120);
    assert_eq!(p.playback.click, ClickConfig::default());
}

#[test]
fn deterministic_1000_click_reliability_and_large_point_collection() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    // 200 distinct points x 5 repeats = 1,000 expected logical clicks
    let points: Vec<Step> = (0..200)
        .map(|i| {
            click_step(
                &format!("Point {}", i + 1),
                (i % 50) as f64 * 10.0,
                (i / 50) as f64 * 20.0,
                1,
                0,
                0,
            )
        })
        .collect();
    let mut pb = fast_playback();
    pb.repeats = 5;
    pb.min_interval_ms = 1;
    pb.max_actions_per_second = 1000;
    // Use 1ms interval? 2000 inputs at 1ms = 2 seconds, fast and deterministic!
    engine.start(points, pb, Box::new(backend)).unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.cycles, 5);
    assert_eq!(snap.logical_clicks, 1000);
    assert_eq!(snap.actions, 2000);
    let o = obs.lock().unwrap();
    let downs = o
        .inputs
        .iter()
        .filter(|(_, i)| matches!(i, Input::Button(Button::Left, true, _)))
        .count();
    let ups = o
        .inputs
        .iter()
        .filter(|(_, i)| matches!(i, Input::Button(Button::Left, false, _)))
        .count();
    assert_eq!(downs, 1000);
    assert_eq!(ups, 1000);
}

#[test]
fn auto_focus_on_start_activates_target_with_zero_countdown_and_no_missed_first_click() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.countdown_ms = 0;
    pb.focus.auto_focus_on_start = true;
    pb.focus.stabilize_ms = 20;
    pb.focus.policy = FocusPolicy::StopOnFocusLoss; // Startup auto-focus is independent of runtime policy!
    engine
        .start(
            vec![click_step("First click", 100.0, 100.0, 2, 2, 2)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed, "error: {}", snap.error);
    assert_eq!(
        snap.logical_clicks, 2,
        "First click must not be missed after activation"
    );
    let o = obs.lock().unwrap();
    assert_eq!(o.activate_calls, 1);
    assert_eq!(o.inputs.len(), 4);
}

#[test]
fn auto_focus_on_start_with_nonzero_countdown_activates_then_counts_down() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.countdown_ms = 70;
    pb.focus.auto_focus_on_start = true;
    pb.focus.stabilize_ms = 10;
    let started = Instant::now();
    engine
        .start(
            vec![click_step("Click", 50.0, 50.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    assert!(started.elapsed() >= Duration::from_millis(65));
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.logical_clicks, 1);
    assert_eq!(obs.lock().unwrap().activate_calls, 1);
}

#[test]
fn auto_focus_on_start_restores_minimized_target_when_enabled() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Minimized;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.focus.auto_focus_on_start = true;
    pb.focus.restore_minimized = true;
    engine
        .start(
            vec![click_step("Click", 25.0, 25.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    assert_eq!(engine.snapshot().state, State::Completed);
    assert_eq!(engine.snapshot().logical_clicks, 1);
    assert!(obs.lock().unwrap().restore_minimized_seen);
}

#[test]
fn explicit_resume_auto_activates_unfocused_target() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Focused;
        o.refocus_succeeds_on = Some(1);
    }
    let mut pb = fast_playback();
    pb.focus.auto_focus_on_start = true;
    pb.focus.stabilize_ms = 10;
    engine
        .start(
            vec![
                Step::new("Wait", Action::Wait { ms: 120 }),
                click_step("After resume", 30.0, 30.0, 1, 2, 0),
            ],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| engine.snapshot().state == State::Running);
    engine.pause();
    wait_until(|| engine.snapshot().state == State::Paused);
    // Simulate user switching away while paused
    obs.lock().unwrap().focus = FocusStatus::Unfocused;
    engine.pause_resume();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed, "error: {}", snap.error);
    assert_eq!(snap.logical_clicks, 1);
    assert_eq!(obs.lock().unwrap().activate_calls, 1);
}

#[test]
fn stop_during_startup_activation_cancels_cleanly_without_clicking() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = None; // Keep attempting until stopped
    }
    let mut pb = fast_playback();
    pb.focus.auto_focus_on_start = true;
    pb.focus.max_attempts = 10;
    pb.focus.cooldown_ms = 200;
    pb.focus.timeout_ms = 10_000;
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| engine.snapshot().state == State::ActivatingTarget);
    engine.shutdown();
    assert_eq!(engine.snapshot().state, State::Idle);
    assert!(obs.lock().unwrap().inputs.is_empty());
}

#[test]
fn windows_denial_on_start_fails_safely_without_clicking_unrelated_window() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Unfocused;
        o.refocus_succeeds_on = None;
    }
    let mut pb = fast_playback();
    pb.focus.auto_focus_on_start = true;
    pb.focus.max_attempts = 2;
    pb.focus.cooldown_ms = 50;
    pb.focus.timeout_ms = 1_000;
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 1, 2, 0)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::RecoveryFailed);
    assert!(snap.error.contains("denied"));
    assert!(obs.lock().unwrap().inputs.is_empty());
}

#[test]
fn background_only_playback_never_attempts_target_activation() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = false;
        o.keyboard_foreground = false;
        o.focus = FocusStatus::Unfocused;
    }
    let mut pb = fast_playback();
    pb.focus.auto_focus_on_start = true; // Even when enabled, background-only never activates!
    engine
        .start(
            vec![click_step("BG Click", 20.0, 20.0, 2, 2, 2)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.logical_clicks, 2);
    let o = obs.lock().unwrap();
    assert_eq!(o.activate_calls, 0);
    assert_eq!(o.refocus_attempts, 0);
}

#[test]
fn physical_input_during_start_grace_window_does_not_falsely_pause() {
    let engine = Engine::new();
    let (backend, obs) = FakeInput::new();
    {
        let mut o = obs.lock().unwrap();
        o.mouse_foreground = true;
        o.focus = FocusStatus::Focused;
    }
    let mut pb = fast_playback();
    pb.pause_on_input = true;
    pb.focus.auto_focus_on_start = true;
    engine
        .start(
            vec![click_step("Click", 10.0, 10.0, 2, 5, 5)],
            pb,
            Box::new(backend),
        )
        .unwrap();
    // Simulate Start button release right as engine starts
    engine.pause_for_input();
    wait_until(|| !engine.snapshot().state.active());
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed);
    assert_eq!(snap.logical_clicks, 2);
}
