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
    let initial = cursor().unwrap();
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
    assert_eq!(
        cursor().unwrap(),
        initial,
        "Background delivery must not move cursor"
    );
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
