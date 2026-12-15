use auto_click::{
    core::{
        action::*,
        engine::{Input, InputBackend},
    },
    platform::*,
};
use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
struct Receiver(Child);
impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[test]
fn background_receipt_cursor_integrity_and_target_identity() {
    let receiver = Receiver(
        Command::new(env!("CARGO_BIN_EXE_input_test_window"))
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    let t = loop {
        if let Some(t) = targets().into_iter().find(|t| t.pid == receiver.0.id()) {
            break t;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Receiver did not open"
        );
        thread::sleep(Duration::from_millis(20));
    };
    let before = test_window::counters(&t).unwrap();
    let initial = cursor().ok();
    let mut input =
        WinInput::new(t.clone(), Backend::Background, Backend::Background, false).unwrap();
    input.validate().unwrap();
    let p = Position {
        x: 100.0,
        y: 150.0,
        mode: Coordinates::Client,
    };
    input
        .emit(Input::Button(Button::Left, true, p.clone()))
        .unwrap();
    input
        .emit(Input::Button(Button::Left, false, p.clone()))
        .unwrap();
    input.emit(Input::Scroll(p.clone(), 120, -120)).unwrap();
    input.emit(Input::Key(Key::vk(0x45), true)).unwrap();
    input.emit(Input::Key(Key::vk(0x45), false)).unwrap();
    let start = Instant::now();
    let after = loop {
        let c = test_window::counters(&t).unwrap();
        if c.0 >= before.0 + 4 && c.1 >= before.1 + 2 {
            break c;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "Receiver did not receive input: {c:?}"
        );
        thread::sleep(Duration::from_millis(10));
    };
    if let Some(init) = initial {
        assert_eq!(
            cursor().unwrap(),
            init,
            "Background delivery must not move cursor"
        );
    }
    assert_eq!(after.0 - before.0, 4);
    assert_eq!(after.1 - before.1, 2);
    let mut wrong = t.clone();
    wrong.pid = wrong.pid.wrapping_add(1);
    assert!(wrong.validate(false).is_err());
    input.emit(Input::Key(Key::vk(0x57), true)).unwrap();
    test_window::configure_receiver(&t, true, None).unwrap();
    assert!(t.validate(false).is_err());
    input.release_all();
    thread::sleep(Duration::from_millis(30));
    assert_eq!(test_window::counters(&t).unwrap().1, after.1 + 2);
    test_window::configure_receiver(&t, false, Some((120, 130, 900, 600))).unwrap();
    let (_, size) = t.geometry().unwrap();
    let relative = Position {
        x: 0.5,
        y: 0.5,
        mode: Coordinates::Normalized,
    };
    let (client, screen) = t.point(&relative).unwrap();
    assert_eq!(
        client,
        (
            ((size.0 - 1) as f64 * 0.5).round() as i32,
            ((size.1 - 1) as f64 * 0.5).round() as i32
        )
    );
    assert_eq!(
        t.from_screen(screen.0, screen.1, Coordinates::Client)
            .unwrap()
            .x,
        f64::from(client.0)
    );
    drop(receiver);
    assert!(t.validate(false).is_err());
}

#[test]
fn cooperative_1000_click_zero_missed_zero_duplicate_delivery() {
    use auto_click::core::engine::{Engine, State};
    let receiver = Receiver(
        Command::new(env!("CARGO_BIN_EXE_input_test_window"))
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    let t = loop {
        if let Some(t) = targets().into_iter().find(|t| t.pid == receiver.0.id()) {
            break t;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Receiver did not open"
        );
        thread::sleep(Duration::from_millis(20));
    };
    test_window::reset_diagnostics(&t).unwrap();
    let input = WinInput::new(t.clone(), Backend::Background, Backend::Background, false).unwrap();
    let engine = Engine::new();
    let pb = Playback {
        countdown_ms: 0,
        repeats: 1,
        min_interval_ms: 1,
        max_actions_per_second: 1000,
        loop_delay_ms: 1,
        click: ClickConfig {
            min_hold_ms: 0,
            settle_delay_ms: 0,
            ..ClickConfig::default()
        },
        ..Playback::default()
    };
    let step = Step::new(
        "1000 clicks",
        Action::Click {
            position: Position {
                x: 100.0,
                y: 150.0,
                mode: Coordinates::Client,
            },
            button: Button::Left,
            count: 1000,
            hold_ms: 0,
            interval_ms: 0,
        },
    );
    engine.start(vec![step], pb, Box::new(input)).unwrap();
    let run_start = Instant::now();
    while engine.snapshot().state.active() {
        assert!(
            run_start.elapsed() < Duration::from_secs(20),
            "1000-click run timed out"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let snap = engine.snapshot();
    assert_eq!(snap.state, State::Completed, "error: {}", snap.error);
    assert_eq!(snap.logical_clicks, 1000);
    assert_eq!(snap.actions, 2000);

    // Wait for cooperative receiver message queue to drain.
    let drain_start = Instant::now();
    let diag = loop {
        let d = test_window::diagnostics(&t).unwrap();
        if d.completed_clicks >= 1000 || drain_start.elapsed() > Duration::from_secs(3) {
            break d;
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(diag.downs, 1000, "Expected 1000 button-downs");
    assert_eq!(diag.ups, 1000, "Expected 1000 button-ups");
    assert_eq!(
        diag.completed_clicks, 1000,
        "Expected 1000 completed clicks (0 missed, 0 duplicates)"
    );
    assert_eq!(diag.last_down_xy, (100, 150));
    assert_eq!(diag.last_up_xy, (100, 150));
    drop(receiver);
}

#[test]
fn multiple_receiver_instances_preserve_distinct_target_identity_and_geometry() {
    let r1 = Receiver(
        Command::new(env!("CARGO_BIN_EXE_input_test_window"))
            .spawn()
            .unwrap(),
    );
    let r2 = Receiver(
        Command::new(env!("CARGO_BIN_EXE_input_test_window"))
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    let (t1, t2) = loop {
        let all = targets();
        let a = all.iter().find(|t| t.pid == r1.0.id()).cloned();
        let b = all.iter().find(|t| t.pid == r2.0.id()).cloned();
        if let (Some(a), Some(b)) = (a, b) {
            break (a, b);
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Receivers did not open"
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert_ne!(t1.handle, t2.handle);
    assert_ne!(t1.pid, t2.pid);

    // Move and resize target #1 before clicking
    test_window::configure_receiver(&t1, false, Some((80, 90, 760, 480))).unwrap();
    test_window::reset_diagnostics(&t1).unwrap();
    test_window::reset_diagnostics(&t2).unwrap();

    let mut input =
        WinInput::new(t1.clone(), Backend::Background, Backend::Background, false).unwrap();
    let p = Position {
        x: 120.0,
        y: 140.0,
        mode: Coordinates::Client,
    };
    input
        .emit(Input::Button(Button::Left, true, p.clone()))
        .unwrap();
    input.emit(Input::Button(Button::Left, false, p)).unwrap();

    let drain = Instant::now();
    let d1 = loop {
        let d = test_window::diagnostics(&t1).unwrap();
        if d.completed_clicks >= 1 || drain.elapsed() > Duration::from_secs(2) {
            break d;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let d2 = test_window::diagnostics(&t2).unwrap();
    assert_eq!(d1.completed_clicks, 1);
    assert_eq!(d1.last_down_xy, (120, 140));
    assert_eq!(
        d2.completed_clicks, 0,
        "Second instance must never receive clicks meant for instance #1"
    );
    drop(r1);
    drop(r2);
}

#[test]
fn focus_manager_handles_real_win32_window_safely() {
    let receiver = Receiver(
        Command::new(env!("CARGO_BIN_EXE_input_test_window"))
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    let t = loop {
        if let Some(t) = targets().into_iter().find(|t| t.pid == receiver.0.id()) {
            break t;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Receiver did not open"
        );
        thread::sleep(Duration::from_millis(20));
    };

    // 1. Cancellation is honored immediately
    let cfg = FocusConfig {
        auto_focus_on_start: true,
        max_attempts: 3,
        cooldown_ms: 80,
        timeout_ms: 600,
        stabilize_ms: 20,
        ..FocusConfig::default()
    };
    assert_eq!(
        FocusManager::activate_and_verify(&t, &cfg, &|| true),
        ActivationOutcome::Cancelled
    );

    // 2. Non-blocking hint + bounded activation returns a well-typed outcome (Activated/AlreadyFocused in interactive desktop, or Denied if OS restricts focus)
    let _hint = FocusManager::request_activation_hint(&t, false);
    let outcome = FocusManager::activate_and_verify(&t, &cfg, &|| false);
    println!("Win32 FocusManager observed outcome: {outcome:?}");
    assert!(matches!(
        outcome,
        ActivationOutcome::AlreadyFocused
            | ActivationOutcome::Activated { .. }
            | ActivationOutcome::Denied { .. }
    ));

    // 3. Closed target reports TargetUnavailable
    drop(receiver);
    let closed_outcome = FocusManager::activate_and_verify(&t, &cfg, &|| false);
    assert!(matches!(
        closed_outcome,
        ActivationOutcome::TargetUnavailable(_)
    ));
}
