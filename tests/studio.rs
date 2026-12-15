use auto_click::{
    core::{
        action::*,
        engine::{Engine, Input, State},
        fake::FakeInput,
        recorder::*,
        timeline::*,
    },
    profiles::*,
};
use std::time::{Duration, Instant};
fn wait(ms: u64) -> Step {
    Step::new("Wait", Action::Wait { ms })
}
#[test]
fn selection_follows_drag_delete_and_history() {
    let mut list = vec![wait(1), wait(2), wait(3)];
    let mut track = Track::default();
    let first = list[0].id.clone();
    track.select(&first);
    track.edit(&mut list, 10, Op::Move(2)).unwrap();
    assert_eq!(list[2].id, first);
    assert_eq!(track.focus, first);
    track.edit(&mut list, 10, Op::Delete).unwrap();
    assert_eq!(track.focus, list[1].id);
    track.restore(&mut list, true);
    assert_eq!(track.focus, first);
    track.restore(&mut list, true);
    assert_eq!(list[0].id, first);
    track.restore(&mut list, false);
    assert_eq!(list[2].id, first);
    track.edit(&mut list, 10, Op::Toggle).unwrap();
    assert!(!track.can_redo());
    assert!(!list[2].enabled);
}
#[test]
fn group_insert_duplicate_and_ungroup_keep_child_ids_distinct() {
    let mut list = vec![wait(1), wait(2)];
    let mut t = Track::default();
    t.select(&list[0].id);
    t.marked.insert(list[1].id.clone());
    t.edit(&mut list, 20, Op::Group).unwrap();
    let group = t.focus.clone();
    t.insert(&mut list, 20, vec![wait(3)], false, true).unwrap();
    let child = t.focus.clone();
    t.select(&group);
    t.edit(&mut list, 20, Op::Duplicate).unwrap();
    assert_eq!(size(&list), 8);
    assert!(locate(&list[1..], &child).is_none());
    assert!(locate(&list, &child).is_some());
    t.edit(&mut list, 20, Op::Ungroup).unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[3].action, Action::Wait { ms: 3 });
}
#[test]
fn failed_edits_are_atomic() {
    let mut list = vec![wait(1), wait(2), wait(3)];
    let orig = list.clone();
    let mut t = Track::default();
    t.select(&list[0].id);
    t.marked.insert(list[2].id.clone());
    assert!(t.edit(&mut list, 20, Op::Group).is_err());
    assert!(t.edit(&mut list, 3, Op::Duplicate).is_err());
    assert!(!t.can_undo());
    assert_eq!(list, orig);
}
#[test]
fn removed_motion_retains_elapsed_time() {
    let mut m = Step::new(
        "Move",
        Action::Move {
            position: Position::default(),
        },
    );
    m.before_ms = 41;
    m.after_ms = 22;
    let mut v = vec![wait(5), m, wait(9)];
    let mut t = Track::default();
    t.select(&v[0].id);
    t.edit(&mut v, 5, Op::NoMoves).unwrap();
    assert_eq!(v[1].before_ms, 63);
}
#[test]
fn duration_units_and_readable_keys_roundtrip() {
    for (v, n) in [
        ("1.5 s", 1500),
        ("2 min", 120000),
        ("1 h", 3600000),
        ("50", 50),
    ] {
        assert_eq!(parse_duration(v), Ok(n));
        assert_eq!(parse_duration(&duration_text(n)), Ok(n));
    }
    for v in ["-1", "NaN", "", "25 h"] {
        assert!(parse_duration(v).is_err());
    }
    for vk in [17, 16, 32, 69, 112, 0xa0, 0xa3] {
        assert_eq!(parse_key(&key_name(Key::vk(vk))).unwrap().vk, vk);
    }
}
#[test]
fn recording_ignores_paused_time_and_preserves_holds() {
    let mut r = Recorder::new(RecordOptions::default());
    let at = Instant::now();
    let k = Key::vk(69);
    r.push(Input::Key(k, true), at);
    r.toggle_pause(at + Duration::from_millis(10));
    r.push(Input::Key(Key::vk(32), true), at + Duration::from_secs(1));
    r.toggle_pause(at + Duration::from_millis(2010));
    r.push(Input::Key(k, false), at + Duration::from_millis(2090));
    let out = readable(r.steps);
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].action,
        Action::Tap {
            key: k,
            hold_ms: 90
        }
    );
}
#[test]
fn drag_and_overlapping_keys_keep_event_order() {
    let mut r = Recorder::new(RecordOptions {
        movement: true,
        ..Default::default()
    });
    let at = Instant::now();
    let a = Key::vk(65);
    let b = Key::vk(66);
    let p = Position::default();
    for (i, input) in [
        Input::Button(Button::Left, true, p.clone()),
        Input::Move(p.clone()),
        Input::Button(Button::Left, false, p),
        Input::Key(a, true),
        Input::Key(b, true),
        Input::Key(a, false),
        Input::Key(b, false),
    ]
    .into_iter()
    .enumerate()
    {
        r.push(input, at + Duration::from_millis(20 * i as u64));
    }
    assert_eq!(readable(r.steps.clone()), r.steps);
}
#[test]
fn six_shortcuts_migrate_without_overwriting_custom_bindings() {
    let mut p = Profile::default();
    p.hotkeys.truncate(6);
    p.hotkeys[0] = "SHIFT+F5".into();
    let old = p.hotkeys.clone();
    p.prepare();
    assert_eq!(&p.hotkeys[..6], &old);
    assert_eq!(p.hotkeys.len(), 7);
    validate_hotkeys(&p.hotkeys).unwrap();
    p.hotkeys[6] = "shift+f5".into();
    assert!(validate_hotkeys(&p.hotkeys).is_err());
}
#[test]
fn save_switch_and_import_preserve_sources_and_repair_duplicates() {
    let path = std::env::temp_dir().join(format!("studio-test-{}", id()));
    let store = Store::at(path.clone()).unwrap();
    let mut c = Catalog::default();
    let original = c.active.clone();
    let mut p = Profile::fresh();
    p.name = "Second".into();
    p.target = TargetIdentity {
        title: "Receiver".into(),
        process: "fixture.exe".into(),
    };
    p.actions.push(wait(42));
    p.recording = p.actions.clone();
    p.source = 1;
    c.active = p.id.clone();
    c.profiles.push(p);
    store.save(&c).unwrap();
    let (restored, notice) = store.load().unwrap();
    assert!(notice.is_none());
    assert_eq!(restored.active, c.active);
    assert_eq!(restored.profiles[0].id, original);
    let p = &restored.profiles[1];
    assert_ne!(p.actions[0].id, p.recording[0].id);
    assert_eq!(p.steps(), p.actions);
    assert_eq!(p.target, c.profiles[1].target);
    let export = path.join("profile.json");
    Store::export(&export, p).unwrap();
    let copy = Store::import(&export).unwrap();
    assert_ne!(p.id, copy.id);
    assert_eq!(p.recording, copy.recording);
    assert_eq!(p.single, copy.single);
    c.profiles[1].name.clear();
    assert!(store.save(&c).is_err());
    assert_eq!(store.load().unwrap().0.profiles[1].name, "Second");
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn repeated_start_cannot_interrupt_paused_countdown_or_recording() {
    let engine = Engine::new();
    let config = Playback {
        countdown_ms: 30000,
        ..Default::default()
    };
    for _ in 0..10 {
        let (b, obs) = FakeInput::new();
        engine
            .start(vec![wait(5)], config.clone(), Box::new(b))
            .unwrap();
        engine.pause();
        assert_eq!(engine.snapshot().state, State::Paused);
        assert!(engine.recording(true).is_err());
        engine.pause_resume();
        assert_eq!(engine.snapshot().state, State::Preparing);
        engine.shutdown();
        assert_eq!(engine.snapshot().state, State::Idle);
        assert!(obs.lock().unwrap().inputs.is_empty());
        assert!(obs.lock().unwrap().cleanups > 0);
    }
    engine.recording(true).unwrap();
    assert!(engine.recording(true).is_err());
    engine.recording(false).unwrap();
}
