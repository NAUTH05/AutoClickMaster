//! Measures the engine against the cooperative background receiver, with actual Win32 delivery.
use auto_click::{
    core::{action::*, engine::Engine},
    platform::*,
};
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};
fn main() -> Result<(), String> {
    let receiver = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("input_test_window.exe");
    let mut child = Command::new(receiver).spawn().map_err(|e| e.to_string())?;
    let result = (|| {
        let start = Instant::now();
        let target = loop {
            if let Some(t) = targets().into_iter().find(|w| w.pid == child.id()) {
                break t;
            }
            if start.elapsed() > Duration::from_secs(5) {
                return Err("Receiver did not start".into());
            }
            thread::sleep(Duration::from_millis(20));
        };
        let mut meter = ResourceMeter::default();
        thread::sleep(Duration::from_secs(5));
        let idle = meter.sample();
        let engine = Engine::new();
        let input = WinInput::new(
            target.clone(),
            Backend::Background,
            Backend::Background,
            false,
        )?;
        let p = Playback {
            countdown_ms: 0,
            repeats: 0,
            loop_delay_ms: 95,
            ..Playback::default()
        };
        engine.start(
            vec![Step::new(
                "Measured click",
                Action::Click {
                    position: Position {
                        x: 100.0,
                        y: 150.0,
                        mode: Coordinates::Client,
                    },
                    button: Button::Left,
                    count: 1,
                    hold_ms: 5,
                    interval_ms: 100,
                },
            )],
            p,
            Box::new(input),
        )?;
        thread::sleep(Duration::from_secs(10));
        let active = meter.sample();
        let stop = Instant::now();
        engine.shutdown();
        let latency = stop.elapsed();
        let snap = engine.snapshot();
        let result = serde_json::json!({"kind":"Win32 background engine + benchmark harness (no Slint UI)","idle_seconds":5,"idle_cpu_percent":idle.0,"idle_working_set_mib":idle.1,"active_seconds":10,"active_cpu_percent":active.0,"active_working_set_mib":active.1,"inputs":snap.actions,"cycles":snap.cycles,"stop_join_ms":latency.as_secs_f64()*1000.0,"max_schedule_late_ms":snap.max_late.as_secs_f64()*1000.0,"receiver_counters":test_window::counters(&target),"engine_error":snap.error});
        println!(
            "{}",
            serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
        );
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}
