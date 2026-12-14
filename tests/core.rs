use auto_click::{
    core::{
        action::*,
        engine::{Engine, Input, State},
        fake::*,
        recorder::*,
    },
    profiles::*,
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
fn settings() -> Playback {
    Playback {
        countdown_ms: 0,
        min_interval_ms: 1,
        max_actions_per_second: 1000,
        ..Playback::default()
    }
}
fn wait_for(f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(4), "Timed out");
        thread::sleep(Duration::from_millis(2));
    }
}
fn done(e: &Engine) {
    wait_for(|| !e.snapshot().state.active());
    assert_ne!(e.snapshot().state, State::Error, "{}", e.snapshot().error);
}
fn start(steps: Vec<Step>, p: Playback) -> (Engine, Arc<Mutex<Observation>>) {
    let e = Engine::new();
    let (b, o) = FakeInput::new();
    e.start(steps, p, Box::new(b)).unwrap();
    (e, o)
}
fn tap(ms: u64) -> Step {
    Step::new(
        "E",
        Action::Tap {
            key: Key::vk(0x45),
            hold_ms: ms,
        },
    )
}
#[test]
fn delayed_press_does_not_shorten_requested_hold() {
    struct DelayedPress(FakeInput);
    impl auto_click::core::engine::InputBackend for DelayedPress {
        fn validate(&mut self) -> AppResult<()> {
            self.0.validate()
        }
        fn emit(&mut self, input: Input) -> AppResult<()> {
            if matches!(input, Input::Key(_, true)) {
                thread::sleep(Duration::from_millis(120));
            }
            self.0.emit(input)
        }
        fn release_all(&mut self) {
            self.0.release_all();
        }
    }
    let engine = Engine::new();
    let (backend, observed) = FakeInput::new();
    engine
        .start(vec![tap(80)], settings(), Box::new(DelayedPress(backend)))
        .unwrap();
    done(&engine);
    let events = observed.lock().unwrap();
    assert_eq!(events.inputs.len(), 2);
    assert!(events.inputs[1].0.duration_since(events.inputs[0].0) >= Duration::from_millis(75));
}
#[test]
fn serialization_preserves_nested_sequence() {
    let p = Profile {
        actions: vec![Step::new(
            "group",
            Action::Repeat {
                count: 3,
                interval_ms: 7,
                actions: vec![tap(12)],
            },
        )],
        ..Profile::default()
    };
    let encoded = serde_json::to_vec(&p).unwrap();
    let decoded: Profile = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.actions, p.actions);
    decoded.validate(&[]).unwrap();
}
#[test]
fn schema_and_unknown_action_rejected() {
    let p = Profile {
        version: 99,
        ..Profile::default()
    };
    assert!(p.validate(&[]).is_err());
    assert!(
        serde_json::from_str::<Action>(r#"{"type":"execute_shell","command":"anything"}"#).is_err()
    );
}
#[test]
fn control_hotkeys_cannot_be_replayed() {
    let p = Profile {
        actions: vec![Step::new("F8", Action::KeyDown { key: Key::vk(0x77) })],
        ..Profile::default()
    };
    assert!(p.validate(&[0x77]).is_err());
}
#[test]
fn unreasonable_repeats_and_nan_rejected() {
    let mut p = Profile::default();
    p.playback.speed = f64::NAN;
    assert!(p.validate(&[]).is_err());
    p.playback = settings();
    p.actions.push(Step::new(
        "bad",
        Action::Repeat {
            count: 0,
            interval_ms: 0,
            actions: vec![tap(1)],
        },
    ));
    assert!(p.validate(&[]).is_err());
}
#[test]
fn nesting_limited() {
    let mut s = tap(1);
    for _ in 0..10 {
        s = Step::new(
            "nested",
            Action::Repeat {
                count: 1,
                interval_ms: 0,
                actions: vec![s],
            },
        );
    }
    let p = Profile {
        actions: vec![s],
        ..Profile::default()
    };
    assert!(p.validate(&[]).is_err());
}
#[test]
fn negative_monitor_coordinates() {
    let p = Position {
        x: -1800.0,
        y: 200.0,
        mode: Coordinates::Screen,
    };
    assert_eq!(p.client((-1920, 0), (1920, 1080)).unwrap(), (120, 200));
}
#[test]
fn normalized_maps_resize_endpoints() {
    let p = Position {
        x: 1.0,
        y: 0.5,
        mode: Coordinates::Normalized,
    };
    assert_eq!(p.client((0, 0), (200, 101)).unwrap(), (199, 50));
    assert_eq!(p.client((0, 0), (400, 201)).unwrap(), (399, 100));
}
#[test]
fn client_pixels_do_not_double_scale_dpi() {
    let p = Position {
        x: 200.0,
        y: 100.0,
        mode: Coordinates::Client,
    };
    for physical_size in [(1920, 1080), (2560, 1440), (3840, 2160)] {
        assert_eq!(p.client((-500, 100), physical_size).unwrap(), (200, 100));
    }
}
#[test]
fn out_of_target_rejected() {
    assert!(
        Position {
            x: -1.0,
            y: 2.0,
            mode: Coordinates::Client
        }
        .client((0, 0), (100, 100))
        .is_err()
    );
}
#[test]
fn sequential_holds_and_cleanup() {
    let (e, o) = start(vec![tap(40)], settings());
    done(&e);
    let o = o.lock().unwrap();
    assert_eq!(o.inputs.len(), 2);
    assert_eq!(o.inputs[0].1, Input::Key(Key::vk(0x45), true));
    assert_eq!(o.inputs[1].1, Input::Key(Key::vk(0x45), false));
    assert!(o.inputs[1].0.duration_since(o.inputs[0].0) >= Duration::from_millis(30));
    assert!(o.cleanups > 0);
}
#[test]
fn nested_repeat_and_disabled_actions() {
    let mut disabled = tap(1);
    disabled.enabled = false;
    let (e, o) = start(
        vec![Step::new(
            "group",
            Action::Repeat {
                count: 3,
                interval_ms: 1,
                actions: vec![tap(1), disabled],
            },
        )],
        settings(),
    );
    done(&e);
    assert_eq!(o.lock().unwrap().inputs.len(), 6);
    assert_eq!(e.snapshot().cycles, 1);
}
#[test]
fn playback_speed_scales_holds() {
    let p = Playback {
        speed: 2.0,
        ..settings()
    };
    let (e, o) = start(vec![tap(120)], p);
    done(&e);
    let o = o.lock().unwrap();
    let elapsed = o.inputs[1].0.duration_since(o.inputs[0].0);
    assert!(elapsed >= Duration::from_millis(45) && elapsed < Duration::from_millis(250));
}
#[test]
fn combination_releases_in_reverse_order() {
    let keys = vec![Key::vk(0x11), Key::vk(0x45)];
    let (e, o) = start(
        vec![Step::new(
            "Ctrl+E",
            Action::Combo {
                keys: keys.clone(),
                hold_ms: 10,
            },
        )],
        settings(),
    );
    done(&e);
    let o = o.lock().unwrap();
    assert_eq!(
        o.inputs.iter().map(|(_, i)| i.clone()).collect::<Vec<_>>(),
        vec![
            Input::Key(keys[0], true),
            Input::Key(keys[1], true),
            Input::Key(keys[1], false),
            Input::Key(keys[0], false)
        ]
    );
}
#[test]
fn emergency_stop_interrupts_held_key() {
    let (e, o) = start(vec![tap(60_000)], settings());
    wait_for(|| !o.lock().unwrap().inputs.is_empty());
    let stop = Instant::now();
    e.stop();
    done(&e);
    assert!(stop.elapsed() < Duration::from_millis(250));
    assert!(o.lock().unwrap().cleanups > 0);
}
#[test]
fn cancellation_interrupts_countdown() {
    let (e, o) = start(
        vec![tap(1)],
        Playback {
            countdown_ms: 60_000,
            ..settings()
        },
    );
    e.stop();
    done(&e);
    assert!(o.lock().unwrap().inputs.is_empty());
}
#[test]
fn pause_blocks_and_resume_continues() {
    let (e, o) = start(vec![tap(300)], settings());
    wait_for(|| !o.lock().unwrap().inputs.is_empty());
    e.pause();
    wait_for(|| o.lock().unwrap().cleanups > 0);
    thread::sleep(Duration::from_millis(60));
    assert_eq!(o.lock().unwrap().inputs.len(), 1);
    assert_eq!(e.snapshot().state, State::Paused);
    e.pause_resume();
    done(&e);
    assert_eq!(o.lock().unwrap().inputs.len(), 2);
}
#[test]
fn stop_while_paused() {
    let (e, o) = start(vec![tap(60_000)], settings());
    wait_for(|| !o.lock().unwrap().inputs.is_empty());
    e.pause();
    wait_for(|| e.snapshot().state == State::Paused);
    e.stop();
    done(&e);
}
#[test]
fn no_overlapping_jobs_or_recording() {
    let (e, _) = start(vec![tap(60_000)], settings());
    let (b, _) = FakeInput::new();
    assert!(e.start(vec![tap(1)], settings(), Box::new(b)).is_err());
    assert!(e.recording(true).is_err());
    e.stop();
    done(&e);
}
#[test]
fn validation_failure_cleans_up() {
    let (e, o) = start(vec![tap(60_000)], settings());
    wait_for(|| !o.lock().unwrap().inputs.is_empty());
    o.lock().unwrap().failure = Some("target closed".into());
    wait_for(|| e.snapshot().state == State::Error);
    assert_eq!(e.snapshot().error, "target closed");
    assert!(o.lock().unwrap().cleanups > 0);
}
#[test]
fn stop_action_prevents_later_input() {
    let (e, o) = start(vec![Step::new("stop", Action::Stop), tap(1)], settings());
    done(&e);
    assert!(o.lock().unwrap().inputs.is_empty());
}
#[test]
fn rate_limit_is_enforced() {
    let (e, o) = start(
        vec![tap(0)],
        Playback {
            max_actions_per_second: 20,
            ..settings()
        },
    );
    done(&e);
    let o = o.lock().unwrap();
    assert!(o.inputs[1].0.duration_since(o.inputs[0].0) >= Duration::from_millis(45));
}
#[test]
fn finite_cycles() {
    let (e, o) = start(
        vec![tap(1)],
        Playback {
            repeats: 3,
            loop_delay_ms: 5,
            ..settings()
        },
    );
    done(&e);
    assert_eq!(e.snapshot().cycles, 3);
    assert_eq!(o.lock().unwrap().inputs.len(), 6);
}
#[test]
fn recorder_preserves_timing_and_filters_mode() {
    let mut r = Recorder::new(RecordOptions {
        keyboard: false,
        movement: false,
        ..RecordOptions::default()
    });
    let t = Instant::now();
    r.push(Input::Key(Key::vk(65), true), t);
    r.push(Input::Move(Position::default()), t);
    r.push(
        Input::Button(Button::Left, true, Position::default()),
        t + Duration::from_millis(40),
    );
    r.push(
        Input::Button(Button::Left, false, Position::default()),
        t + Duration::from_millis(90),
    );
    assert_eq!(r.steps.len(), 2);
    assert_eq!(r.steps[1].before_ms, 50);
}
#[test]
fn recorder_bounds_memory() {
    let mut r = Recorder::new(RecordOptions::default());
    for _ in 0..100_005 {
        r.push(Input::Key(Key::vk(65), true), Instant::now());
    }
    assert_eq!(r.steps.len(), 100_000);
    assert!(r.overflow);
}
struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("auto-click-test-{}", id())))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn profile_export_import_roundtrip() {
    let dir = Temp::new();
    let store = Store::at(dir.0.clone()).unwrap();
    let p = Profile {
        actions: vec![tap(12)],
        ..Profile::default()
    };
    let path = store.root.join("profile.json");
    Store::export(&path, &p).unwrap();
    let imported = Store::import(&path).unwrap();
    assert_eq!(imported.actions, p.actions);
    assert_ne!(imported.id, p.id);
}
#[test]
fn corrupt_config_recovers_backup_and_preserves_original() {
    let dir = Temp::new();
    let s = Store::at(dir.0.clone()).unwrap();
    let mut c = Catalog::default();
    s.save(&c).unwrap();
    c.profiles[0].name = "new name".into();
    s.save(&c).unwrap();
    std::fs::write(s.root.join("catalog.json"), b"{ broken").unwrap();
    let (recovered, w) = s.load().unwrap();
    assert!(w.is_some());
    assert_eq!(recovered.profiles[0].name, "Untitled profile");
    assert!(std::fs::read_dir(&s.root).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("catalog.corrupt-")
    }));
}
#[test]
fn malformed_import_does_not_replace_catalog() {
    let dir = Temp::new();
    let s = Store::at(dir.0.clone()).unwrap();
    s.save(&Catalog::default()).unwrap();
    let path = s.root.join("bad.json");
    std::fs::write(&path, b"{\"version\":999}").unwrap();
    assert!(Store::import(&path).is_err());
    assert!(s.load().unwrap().1.is_none());
}
#[test]
fn hotkey_parser_and_key_parser() {
    let (mods, key) = auto_click::platform::parse_hotkey("CTRL+SHIFT+ESC").unwrap();
    assert_eq!(key, 27);
    assert_ne!(mods.0, 0);
    assert!(parse_key("F25").is_err());
    assert_eq!(parse_key("0x41").unwrap().vk, 65);
    assert!(auto_click::platform::parse_hotkey("E+W").is_err());
}
