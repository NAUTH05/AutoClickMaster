use crate::AppWindow;
use auto_click::{
    core::{
        action::*,
        engine::{Engine, State},
        recorder::*,
    },
    platform::*,
    profiles::*,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
struct PendingProbe {
    target: Target,
    keyboard: bool,
    before: Option<(u64, u64)>,
}
struct App {
    store: Store,
    catalog: Catalog,
    active: usize,
    windows: Vec<Target>,
    target: Option<Target>,
    engine: Arc<Engine>,
    host: HookHost,
    meter: ResourceMeter,
    last_stats: Instant,
    last_save: Instant,
    saved_json: Vec<u8>,
    diagnostic: String,
    compatibility: HashMap<(isize, u32, bool), Compatibility>,
    probe: Option<(Target, bool)>,
    pending_probe: Option<PendingProbe>,
    profile_view: Vec<usize>,
}
fn strings(rows: Vec<String>) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        rows.into_iter().map(Into::into).collect::<Vec<_>>(),
    ))
}
fn backend(n: i32) -> Backend {
    if n == 1 {
        Backend::Foreground
    } else {
        Backend::Background
    }
}
fn backend_index(b: Backend) -> i32 {
    if b == Backend::Foreground { 1 } else { 0 }
}
fn coordinates(n: i32) -> Coordinates {
    match n {
        1 => Coordinates::Client,
        2 => Coordinates::Normalized,
        _ => Coordinates::Screen,
    }
}
fn notice(ui: &AppWindow, text: impl AsRef<str>) {
    ui.set_notice(text.as_ref().into());
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::user()?;
    let (catalog, warning) = store.load()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.root.join("application.log"))?;
    let level = match catalog.settings.log_level.as_str() {
        "debug" => tracing::Level::DEBUG,
        "warn" => tracing::Level::WARN,
        "error" => tracing::Level::ERROR,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(level)
        .with_writer(std::sync::Mutex::new(log))
        .init();
    tracing::info!("AUTO_CLICK starting; input contents are never logged");
    let engine = Arc::new(Engine::new());
    let host = HookHost::start(engine.clone(), catalog.settings.hotkeys.clone())?;
    let active = catalog
        .profiles
        .iter()
        .position(|p| p.id == catalog.active)
        .unwrap_or(0);
    let app = Rc::new(RefCell::new(App {
        store,
        catalog,
        active,
        windows: vec![],
        target: None,
        engine,
        host,
        meter: ResourceMeter::default(),
        last_stats: Instant::now(),
        last_save: Instant::now(),
        saved_json: Vec::new(),
        diagnostic: String::new(),
        compatibility: HashMap::new(),
        probe: None,
        pending_probe: None,
        profile_view: vec![],
    }));
    let ui = AppWindow::new()?;
    {
        let mut a = app.borrow_mut();
        a.load_profile(&ui);
        a.load_settings(&ui);
        a.refresh(&ui);
        if let Some(w) = warning {
            notice(&ui, w);
        }
    }
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_command(move |cmd| {
        if let Some(ui) = weak.upgrade() {
            let mut a = a.borrow_mut();
            if let Err(e) = a.command(&ui, cmd.as_str()) {
                tracing::warn!(error=%e,"Command failed");
                notice(&ui, e);
            }
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_navigate(move |_| {
        if let Some(ui) = weak.upgrade() {
            a.borrow().rows(&ui);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_select_row(move |i| {
        if let Some(ui) = weak.upgrade() {
            a.borrow().select_row(&ui, i);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_select_target(move |i| {
        if let Some(ui) = weak.upgrade() {
            let mut a = a.borrow_mut();
            if a.idle().is_err() {
                notice(&ui, "Stop the active job before changing targets");
                return;
            }
            a.target = i
                .checked_sub(1)
                .and_then(|n| a.windows.get(n as usize))
                .cloned();
            if let Some(t) = a.target.clone() {
                let active = a.active;
                a.catalog.profiles[active].target = t.identity();
                notice(
                    &ui,
                    "Target selected. Background compatibility is untested until probed.",
                );
            }
            a.compatibility_label(&ui);
        }
    });
    let weak = ui.as_weak();
    let a = app.clone();
    ui.on_select_profile(move |i| {
        if let Some(ui) = weak.upgrade() {
            let mut a = a.borrow_mut();
            if a.engine.snapshot().state.active() || a.host.record_info().is_some() {
                notice(&ui, "Stop the current job before switching profiles");
                return;
            }
            if let Err(e) = a.collect(&ui) {
                notice(&ui, e);
                return;
            }
            if let Some(&index) = a.profile_view.get(i as usize) {
                a.active = index;
                a.catalog.active = a.catalog.profiles[index].id.clone();
                a.load_profile(&ui);
                a.match_target(&ui);
            }
        }
    });
    let a = app.clone();
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        let a = a.borrow();
        if a.catalog.settings.close_to_tray {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            a.engine.stop();
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        }
    });
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    let a = app.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            if let Some(ui) = weak.upgrade() {
                a.borrow_mut().tick(&ui);
            }
        },
    );
    if !app.borrow().catalog.settings.start_hidden {
        ui.show()?;
    }
    slint::run_event_loop_until_quit()?;
    let mut a = app.borrow_mut();
    if let Some(r) = a.host.stop_record() {
        let active = a.active;
        a.catalog.profiles[active].recording = r.steps;
    }
    a.engine.shutdown();
    let _ = a.collect(&ui);
    a.store.save(&a.catalog)?;
    Ok(())
}
impl App {
    fn profile(&self) -> &Profile {
        &self.catalog.profiles[self.active]
    }
    fn collection(&self, page: i32) -> &Vec<Step> {
        match page {
            1 => &self.profile().recording,
            3 => &self.profile().actions,
            _ => &self.profile().points,
        }
    }
    fn collection_mut(&mut self, page: i32) -> &mut Vec<Step> {
        let p = &mut self.catalog.profiles[self.active];
        match page {
            1 => &mut p.recording,
            3 => &mut p.actions,
            _ => &mut p.points,
        }
    }
    fn idle(&self) -> AppResult<()> {
        let state = self.engine.snapshot().state;
        if state.active() || state == State::Recording {
            Err("Stop playback or recording before changing this sequence".into())
        } else {
            Ok(())
        }
    }
    fn load_settings(&self, ui: &AppWindow) {
        let s = &self.catalog.settings;
        ui.set_light(s.light);
        ui.set_close_tray(s.close_to_tray);
        ui.set_start_hidden(s.start_hidden);
        ui.set_log_level(s.log_level.clone().into());
        ui.set_hotkey_text(s.hotkeys.join(";").into());
    }
    fn library(&mut self, ui: &AppWindow) {
        let q = ui.get_search().to_lowercase();
        self.profile_view = (0..self.catalog.profiles.len())
            .filter(|&i| self.catalog.profiles[i].name.to_lowercase().contains(&q))
            .collect();
        if ui.get_sort() == 1 {
            self.profile_view
                .sort_by_key(|&i| std::cmp::Reverse(self.catalog.profiles[i].modified));
        } else {
            self.profile_view
                .sort_by_key(|&i| self.catalog.profiles[i].name.to_lowercase());
        }
        ui.set_profiles(strings(
            self.profile_view
                .iter()
                .map(|&i| self.catalog.profiles[i].name.clone())
                .collect(),
        ));
        ui.set_profile_index(
            self.profile_view
                .iter()
                .position(|&i| i == self.active)
                .map_or(-1, |n| n as i32),
        );
    }
    fn load_profile(&mut self, ui: &AppWindow) {
        let hotkeys = self.profile().hotkeys.clone();
        if let Err(e) = self.host.update_hotkeys(hotkeys.clone()) {
            notice(ui, e);
        }
        self.catalog.settings.hotkeys = hotkeys.clone();
        ui.set_hotkey_text(hotkeys.join(";").into());
        let p = self.profile();
        ui.set_profile_name(p.name.clone().into());
        ui.set_description(p.description.clone().into());
        ui.set_source(p.source as i32);
        ui.set_mouse_backend(backend_index(p.mouse_backend));
        ui.set_key_backend(backend_index(p.keyboard_backend));
        ui.set_speed(p.playback.speed.to_string().into());
        ui.set_loops(p.playback.repeats as i32);
        ui.set_loop_delay(p.playback.loop_delay_ms as i32);
        ui.set_countdown(p.playback.countdown_ms as i32);
        ui.set_minimum(p.playback.min_interval_ms as i32);
        ui.set_max_rate(p.playback.max_actions_per_second as i32);
        ui.set_restore(p.playback.restore_cursor);
        ui.set_pause_input(p.playback.pause_on_input);
        ui.set_selected(-1);
        self.library(ui);
        self.rows(ui);
    }
    fn collect(&mut self, ui: &AppWindow) -> AppResult<()> {
        let mut p = self.profile().clone();
        p.name = ui.get_profile_name().to_string();
        p.description = ui.get_description().to_string();
        p.source = ui.get_source() as usize;
        p.mouse_backend = backend(ui.get_mouse_backend());
        p.keyboard_backend = backend(ui.get_key_backend());
        p.playback = Playback {
            speed: ui
                .get_speed()
                .parse()
                .map_err(|_| "Playback speed must be a number")?,
            repeats: ui.get_loops() as u32,
            loop_delay_ms: ui.get_loop_delay() as u64,
            countdown_ms: ui.get_countdown() as u64,
            min_interval_ms: ui.get_minimum() as u64,
            max_actions_per_second: ui.get_max_rate() as u32,
            restore_cursor: ui.get_restore(),
            pause_on_input: ui.get_pause_input(),
        };
        p.validate(&[])?;
        let old = serde_json::to_vec(self.profile()).map_err(|e| e.to_string())?;
        if old != serde_json::to_vec(&p).map_err(|e| e.to_string())? {
            p.modified = now();
            self.catalog.profiles[self.active] = p;
        }
        Ok(())
    }
    fn rows(&self, ui: &AppWindow) {
        let list = self.collection(ui.get_page());
        ui.set_rows(strings(
            list.iter()
                .enumerate()
                .map(|(i, s)| format!("{:03}  {}", i + 1, s.summary()))
                .collect(),
        ));
    }
    fn refresh(&mut self, ui: &AppWindow) {
        self.windows = targets();
        ui.set_targets(strings(
            std::iter::once("Select a target…".to_string())
                .chain(self.windows.iter().map(Target::label))
                .collect(),
        ));
        if let Some(t) = &self.target
            && let Some(i) = self
                .windows
                .iter()
                .position(|w| w.handle == t.handle && w.pid == t.pid)
        {
            self.target = Some(self.windows[i].clone());
            ui.set_target_index(i as i32 + 1);
            return;
        }
        self.match_target(ui);
    }
    fn match_target(&mut self, ui: &AppWindow) {
        let p = self.profile();
        let matching = self
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| w.process == p.target.process && w.title == p.target.title)
            .collect::<Vec<_>>();
        if matching.len() == 1 {
            ui.set_target_index(matching[0].0 as i32 + 1);
            self.target = Some(matching[0].1.clone());
        } else {
            self.target = None;
            ui.set_target_index(0);
        }
        self.compatibility_label(ui);
    }
    fn position(&self, ui: &AppWindow) -> AppResult<Position> {
        Ok(Position {
            x: ui.get_point_x().parse().map_err(|_| "X must be a number")?,
            y: ui.get_point_y().parse().map_err(|_| "Y must be a number")?,
            mode: coordinates(ui.get_coord()),
        })
    }
    fn editor(&self, ui: &AppWindow) -> AppResult<Step> {
        let p = self.position(ui)?;
        let b = match ui.get_button() {
            1 => Button::Right,
            2 => Button::Middle,
            _ => Button::Left,
        };
        let hold = ui.get_hold() as u64;
        let action = match ui.get_action_kind() {
            0 => Action::Click {
                position: p,
                button: b,
                count: ui.get_count() as u32,
                hold_ms: hold,
                interval_ms: ui.get_interval() as u64,
            },
            1 => Action::KeyDown {
                key: parse_key(&ui.get_key())?,
            },
            2 => Action::KeyUp {
                key: parse_key(&ui.get_key())?,
            },
            3 => Action::Tap {
                key: parse_key(&ui.get_key())?,
                hold_ms: hold,
            },
            4 => Action::Combo {
                keys: ui
                    .get_key()
                    .split('+')
                    .map(parse_key)
                    .collect::<AppResult<Vec<_>>>()?,
                hold_ms: hold,
            },
            5 => Action::Wait { ms: hold },
            6 => Action::Move { position: p },
            7 => Action::Button {
                position: p,
                button: b,
                down: true,
            },
            8 => Action::Button {
                position: p,
                button: b,
                down: false,
            },
            9 => Action::Scroll {
                position: p,
                vertical: 120,
                horizontal: 0,
            },
            _ => Action::Stop,
        };
        let s = Step {
            id: id(),
            name: ui.get_action_name().to_string(),
            enabled: ui.get_action_enabled(),
            before_ms: ui.get_before() as u64,
            after_ms: ui.get_after() as u64,
            target: if ui.get_bind_target() {
                Some(
                    self.target
                        .as_ref()
                        .ok_or("Select a target to bind this action")?
                        .identity(),
                )
            } else {
                None
            },
            action,
        };
        let test = Profile {
            actions: vec![s.clone()],
            ..Profile::default()
        };
        test.validate(&self.host.forbidden())?;
        Ok(s)
    }
    fn select_row(&self, ui: &AppWindow, index: i32) {
        let Some(s) = self.collection(ui.get_page()).get(index as usize) else {
            return;
        };
        ui.set_action_name(s.name.clone().into());
        ui.set_action_enabled(s.enabled);
        ui.set_bind_target(s.target.is_some());
        ui.set_before(s.before_ms as i32);
        ui.set_after(s.after_ms as i32);
        ui.set_json(
            serde_json::to_string_pretty(&s.action)
                .unwrap_or_default()
                .into(),
        );
        let mut pos = None;
        let mut button = None;
        let mut key = None;
        let mut hold = None;
        let kind = match &s.action {
            Action::Click {
                position,
                button: b,
                count,
                hold_ms,
                interval_ms,
            } => {
                pos = Some(position);
                button = Some(*b);
                hold = Some(*hold_ms);
                ui.set_count(*count as i32);
                ui.set_interval(*interval_ms as i32);
                0
            }
            Action::KeyDown { key: k } => {
                key = Some(*k);
                1
            }
            Action::KeyUp { key: k } => {
                key = Some(*k);
                2
            }
            Action::Tap { key: k, hold_ms } => {
                key = Some(*k);
                hold = Some(*hold_ms);
                3
            }
            Action::Combo { keys, hold_ms } => {
                ui.set_key(
                    keys.iter()
                        .map(|k| format!("0x{:X}", k.vk))
                        .collect::<Vec<_>>()
                        .join("+")
                        .into(),
                );
                hold = Some(*hold_ms);
                4
            }
            Action::Wait { ms } => {
                hold = Some(*ms);
                5
            }
            Action::Move { position } => {
                pos = Some(position);
                6
            }
            Action::Button {
                position,
                button: b,
                down,
            } => {
                pos = Some(position);
                button = Some(*b);
                if *down { 7 } else { 8 }
            }
            Action::Scroll { position, .. } => {
                pos = Some(position);
                9
            }
            Action::Stop => 10,
            Action::Repeat { .. } => {
                notice(
                    ui,
                    "Repeat group selected. Edit its action JSON to add nested steps or change count.",
                );
                -1
            }
        };
        ui.set_action_kind(kind);
        if let Some(p) = pos {
            ui.set_point_x(p.x.to_string().into());
            ui.set_point_y(p.y.to_string().into());
            ui.set_coord(match p.mode {
                Coordinates::Screen => 0,
                Coordinates::Client => 1,
                Coordinates::Normalized => 2,
            });
        }
        if let Some(b) = button {
            ui.set_button(match b {
                Button::Left => 0,
                Button::Right => 1,
                Button::Middle => 2,
            });
        }
        if let Some(k) = key {
            ui.set_key(format!("0x{:X}", k.vk).into());
        }
        if let Some(h) = hold {
            ui.set_hold(h as i32);
        }
    }
    fn capture(&self, ui: &AppWindow, x: i32, y: i32) -> AppResult<()> {
        let mode = coordinates(ui.get_coord());
        let p = if mode == Coordinates::Screen {
            Position {
                x: f64::from(x),
                y: f64::from(y),
                mode,
            }
        } else {
            self.target
                .as_ref()
                .ok_or("Select a target for relative coordinates")?
                .from_screen(x, y, mode)?
        };
        ui.set_point_x(p.x.to_string().into());
        ui.set_point_y(p.y.to_string().into());
        notice(
            ui,
            "Coordinates captured. Add a new point or apply to the selected point.",
        );
        Ok(())
    }
    fn start(&mut self, ui: &AppWindow, single: Option<Step>) -> AppResult<()> {
        self.collect(ui)?;
        let p = self.profile().clone();
        p.validate(&self.host.forbidden())?;
        let testing = single.is_some();
        let steps = single.map_or_else(|| p.steps().to_vec(), |s| vec![s]);
        let t = self.target.clone().ok_or("Select a target window first")?;
        t.validate(false)?;
        let (mouse, key) = used_inputs(&steps);
        for (identity, is_key) in action_targets(&steps) {
            let candidates = if let Some(identity) = identity {
                self.windows
                    .iter()
                    .filter(|w| w.identity() == identity)
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                vec![t.clone()]
            };
            if candidates.len() != 1 {
                return Err("An action target is missing or ambiguous; select it again".into());
            }
            let candidate = &candidates[0];
            candidate.validate(false)?;
            let b = if is_key {
                p.keyboard_backend
            } else {
                p.mouse_backend
            };
            if b == Backend::Background
                && self
                    .compatibility
                    .get(&(candidate.handle, candidate.pid, is_key))
                    != Some(&Compatibility::Verified)
            {
                return Err("Verify background compatibility for each bound action target in Diagnostics, or select Foreground explicitly.".into());
            }
        }
        for (is_key, b, used) in [
            (false, p.mouse_backend, mouse),
            (true, p.keyboard_backend, key),
        ] {
            if used
                && b == Backend::Background
                && self.compatibility.get(&(t.handle, t.pid, is_key))
                    != Some(&Compatibility::Verified)
            {
                return Err("Verify this background input type in Diagnostics first, or explicitly select Foreground on Dashboard.".into());
            }
        }
        let input = WinInput::new(
            t,
            if mouse {
                p.mouse_backend
            } else {
                Backend::Background
            },
            if key {
                p.keyboard_backend
            } else {
                Backend::Background
            },
            p.playback.restore_cursor,
        )?;
        self.host.pause_on_input(p.playback.pause_on_input);
        let mut settings = p.playback;
        if testing {
            settings.repeats = 1;
        }
        self.engine.start(steps, settings, Box::new(input))?;
        notice(
            ui,
            "Preparing. Focus the target before the countdown ends. F8 stops immediately.",
        );
        Ok(())
    }
    fn record(&mut self, ui: &AppWindow) -> AppResult<()> {
        if let Some(r) = self.host.stop_record() {
            let p = &mut self.catalog.profiles[self.active];
            p.recording = r.steps;
            p.modified = now();
            self.rows(ui);
            self.store.save(&self.catalog)?;
            notice(
                ui,
                if r.overflow {
                    "Recorder reached 100,000 events; capture stopped at the limit"
                } else {
                    "Recording saved to the active profile"
                },
            );
        } else {
            let options = RecordOptions {
                scope: if ui.get_record_scope() == 1 {
                    RecordScope::Global
                } else {
                    RecordScope::Target
                },
                mouse: ui.get_record_mode() != 2,
                keyboard: ui.get_record_mode() != 1,
                movement: ui.get_record_move(),
            };
            self.host.record(options, self.target.clone())?;
            notice(
                ui,
                "Recording is active. F5 stops and saves; F8 / emergency stop also ends recording.",
            );
        }
        Ok(())
    }
    fn compatibility_label(&self, ui: &AppWindow) {
        let value = if let Some(t) = &self.target {
            format!(
                "Mouse: {:?} · Keyboard: {:?}",
                self.compatibility
                    .get(&(t.handle, t.pid, false))
                    .unwrap_or(&Compatibility::Untested),
                self.compatibility
                    .get(&(t.handle, t.pid, true))
                    .unwrap_or(&Compatibility::Untested)
            )
        } else {
            "Select a target".into()
        };
        ui.set_compatibility(value.into());
    }
    fn probe(&mut self, ui: &AppWindow, key: bool) -> AppResult<()> {
        self.idle()?;
        let t = self.target.clone().ok_or("Select a target first")?;
        t.validate(false)?;
        let counts = test_window::counters(&t);
        let step = if key {
            Step::new(
                "Compatibility probe",
                Action::Tap {
                    key: parse_key(&ui.get_key())?,
                    hold_ms: 50,
                },
            )
        } else {
            Step::new(
                "Compatibility probe",
                Action::Click {
                    position: self.position(ui)?,
                    button: Button::Left,
                    count: 1,
                    hold_ms: 50,
                    interval_ms: 100,
                },
            )
        };
        let input = WinInput::new(t.clone(), Backend::Background, Backend::Background, false)?;
        let settings = Playback {
            countdown_ms: 0,
            ..Playback::default()
        };
        self.engine.start(vec![step], settings, Box::new(input))?;
        self.probe = Some((t.clone(), key));
        self.pending_probe = Some(PendingProbe {
            target: t.clone(),
            keyboard: key,
            before: counts,
        });
        self.compatibility
            .insert((t.handle, t.pid, key), Compatibility::Untested);
        notice(
            ui,
            "Background probe running. Inspect the target response, then report observed or unsupported.",
        );
        Ok(())
    }
    fn command(&mut self, ui: &AppWindow, cmd: &str) -> AppResult<()> {
        match cmd {
            "refresh" => self.refresh(ui),
            "hide" => {
                ui.hide().map_err(|e| e.to_string())?;
            }
            "start" => self.start(ui, None)?,
            "pause" => self.engine.pause_resume(),
            "stop" => {
                self.engine.stop();
                if self.host.record_info().is_some() {
                    self.record(ui)?;
                }
            }
            "record" => self.record(ui)?,
            "capture" => {
                let (x, y) = cursor()?;
                self.capture(ui, x, y)?;
            }
            "pick" => {
                self.idle()?;
                self.host.pick();
            }
            "capture-key" => {
                self.host.capture_key();
                notice(ui, "Press one key to capture its virtual key.");
            }
            "save" => {
                self.collect(ui)?;
                self.store.save(&self.catalog)?;
                self.library(ui);
                notice(ui, "Profile saved");
            }
            "search" => self.library(ui),
            "settings" => {
                self.idle()?;
                let hotkeys = ui
                    .get_hotkey_text()
                    .split(';')
                    .map(|s| s.trim().to_uppercase())
                    .collect::<Vec<_>>();
                if hotkeys.len() != 6 {
                    return Err("Enter exactly six hotkeys separated by semicolons".into());
                }
                let mut parsed = vec![];
                for h in &hotkeys {
                    let p = parse_hotkey(h)?;
                    if parsed.contains(&(p.0.0, p.1)) {
                        return Err("Control hotkeys must be distinct".into());
                    }
                    parsed.push((p.0.0, p.1));
                }
                let level = ui.get_log_level().to_lowercase();
                if !["info", "debug", "warn", "error"].contains(&level.as_str()) {
                    return Err("Log level: debug, info, warn, or error".into());
                }
                self.host.update_hotkeys(hotkeys.clone())?;
                self.catalog.profiles[self.active].hotkeys = hotkeys.clone();
                self.catalog.settings = Settings {
                    light: ui.get_light(),
                    close_to_tray: ui.get_close_tray(),
                    start_hidden: ui.get_start_hidden(),
                    log_level: level,
                    hotkeys,
                };
                self.collect(ui)?;
                self.store.save(&self.catalog)?;
                notice(
                    ui,
                    "Settings saved. Registration conflicts will appear here.",
                );
            }
            "new-profile" | "duplicate-profile" | "delete-profile" | "import" => {
                self.idle()?;
                self.collect(ui)?;
                match cmd {
                    "new-profile" => {
                        self.catalog.profiles.push(Profile::default());
                        self.active = self.catalog.profiles.len() - 1;
                    }
                    "duplicate-profile" => {
                        let mut p = self.profile().clone();
                        p.id = id();
                        p.name.push_str(" copy");
                        p.created = now();
                        p.modified = now();
                        self.catalog.profiles.push(p);
                        self.active = self.catalog.profiles.len() - 1;
                    }
                    "delete-profile" => {
                        self.catalog.profiles.remove(self.active);
                        if self.catalog.profiles.is_empty() {
                            self.catalog.profiles.push(Profile::default());
                        }
                        self.active = 0;
                    }
                    "import" => {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("AUTO_CLICK profile", &["json"])
                            .pick_file()
                        {
                            self.catalog.profiles.push(Store::import(&path)?);
                            self.active = self.catalog.profiles.len() - 1;
                        }
                    }
                    _ => {}
                }
                self.catalog.active = self.profile().id.clone();
                self.store.save(&self.catalog)?;
                self.load_profile(ui);
                self.match_target(ui);
            }
            "export" => {
                self.collect(ui)?;
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .set_file_name("profile.json")
                    .save_file()
                {
                    Store::export(&path, self.profile())?;
                    notice(ui, "Profile exported");
                }
            }
            "clear-recording" => {
                self.idle()?;
                self.catalog.profiles[self.active].recording.clear();
                self.rows(ui);
            }
            "copy-recording" => {
                self.idle()?;
                self.catalog.profiles[self.active].actions = self.profile().recording.clone();
                ui.set_page(3);
                self.rows(ui);
            }
            "add-action" | "edit-action" | "duplicate-action" | "delete-action"
            | "toggle-action" | "up" | "down" | "group" | "apply-json" => {
                self.idle()?;
                let page = ui.get_page();
                let index = ui.get_selected() as usize;
                let s = if cmd == "add-action" || cmd == "edit-action" {
                    Some(self.editor(ui)?)
                } else {
                    None
                };
                let json = if cmd == "apply-json" {
                    let action: Action =
                        serde_json::from_str(&ui.get_json()).map_err(|e| e.to_string())?;
                    let p = Profile {
                        actions: vec![Step::new("Validate", action.clone())],
                        ..Profile::default()
                    };
                    p.validate(&self.host.forbidden())?;
                    Some(action)
                } else {
                    None
                };
                let list = self.collection_mut(page);
                if cmd != "add-action" && index >= list.len() {
                    return Err("Select an action first".into());
                }
                match cmd {
                    "add-action" => {
                        list.push(s.unwrap());
                        ui.set_selected((list.len() - 1) as i32);
                    }
                    "edit-action" => {
                        let mut s = s.unwrap();
                        s.id = list[index].id.clone();
                        list[index] = s;
                    }
                    "duplicate-action" => {
                        let mut s = list[index].clone();
                        s.id = id();
                        s.name.push_str(" copy");
                        list.insert(index + 1, s);
                    }
                    "delete-action" => {
                        list.remove(index);
                        ui.set_selected(-1);
                    }
                    "toggle-action" => list[index].enabled = !list[index].enabled,
                    "up" if index > 0 => {
                        list.swap(index, index - 1);
                        ui.set_selected((index - 1) as i32);
                    }
                    "down" if index + 1 < list.len() => {
                        list.swap(index, index + 1);
                        ui.set_selected((index + 1) as i32);
                    }
                    "group" => {
                        let s = list[index].clone();
                        list[index] = Step::new(
                            "Repeat group",
                            Action::Repeat {
                                count: ui.get_count() as u32,
                                interval_ms: ui.get_interval() as u64,
                                actions: vec![s],
                            },
                        );
                    }
                    "apply-json" => list[index].action = json.unwrap(),
                    _ => {}
                }
                self.catalog.profiles[self.active].modified = now();
                self.rows(ui);
                self.select_row(ui, ui.get_selected());
                self.store.save(&self.catalog)?;
            }
            "test-action" => {
                let s = self
                    .collection(ui.get_page())
                    .get(ui.get_selected() as usize)
                    .cloned()
                    .ok_or("Select an action first")?;
                self.start(ui, Some(s))?;
            }
            "receiver" => {
                let exe = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name("input_test_window.exe");
                std::process::Command::new(exe)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                notice(ui, "Input receiver opened. Refresh targets and select it.");
            }
            "probe-mouse" => self.probe(ui, false)?,
            "probe-key" => self.probe(ui, true)?,
            "observed" | "unsupported" => {
                self.idle()?;
                let t = self.target.as_ref().ok_or("Select a target")?;
                let (tested, key) = self
                    .probe
                    .as_ref()
                    .ok_or("Run a compatibility probe first")?;
                if tested.handle != t.handle || tested.pid != t.pid {
                    return Err("Run a probe on the current target first".into());
                }
                let key = *key;
                self.compatibility.insert(
                    (t.handle, t.pid, key),
                    if cmd == "observed" {
                        Compatibility::Verified
                    } else {
                        Compatibility::Unsupported
                    },
                );
                self.compatibility_label(ui);
                notice(
                    ui,
                    if cmd == "observed" {
                        "Response marked verified by user observation for this window and input type"
                    } else {
                        "Background unsupported for this window/input type. Foreground remains an explicit choice."
                    },
                );
            }
            "foreground" => {
                self.idle()?;
                if self.probe.as_ref().is_some_and(|(_, key)| *key) {
                    ui.set_key_backend(1);
                } else {
                    ui.set_mouse_backend(1);
                }
                self.collect(ui)?;
                notice(
                    ui,
                    "Foreground backend explicitly selected. Focus the target during countdown.",
                );
            }
            _ => return Err(format!("Unknown command {cmd}")),
        }
        Ok(())
    }
    fn tick(&mut self, ui: &AppWindow) {
        while let Ok(event) = self.host.events.try_recv() {
            let result = match event {
                HostEvent::Command(i) => match i {
                    0 => self.record(ui),
                    1 => self.start(ui, None),
                    3 | 5 => {
                        if self.host.record_info().is_some() {
                            self.record(ui)
                        } else {
                            Ok(())
                        }
                    }
                    _ => Ok(()),
                },
                HostEvent::Captured(x, y) => self.capture(ui, x, y),
                HostEvent::KeyCaptured(key) => {
                    ui.set_key(format!("0x{:X}", key.vk).into());
                    Ok(())
                }
                HostEvent::Warning(w) => {
                    notice(ui, w);
                    Ok(())
                }
                HostEvent::Restore => ui.show().map_err(|e| e.to_string()),
                HostEvent::Exit => {
                    self.engine.stop();
                    let _ = slint::quit_event_loop();
                    Ok(())
                }
            };
            if let Err(e) = result {
                notice(ui, e);
            }
        }
        let snap = self.engine.snapshot();
        ui.set_status(format!("{:?}", snap.state).into());
        ui.set_busy(snap.state.active());
        ui.set_recording(snap.state == State::Recording);
        if let Some((count, seconds, overflow)) = self.host.record_info() {
            ui.set_record_info(
                format!(
                    "{count} events · {seconds}s{}",
                    if overflow { " · LIMIT REACHED" } else { "" }
                )
                .into(),
            );
            if overflow {
                let _ = self.record(ui);
            }
        }
        if self.last_stats.elapsed() >= Duration::from_secs(1) {
            self.last_stats = Instant::now();
            let (cpu, memory) = self.meter.sample();
            ui.set_metrics(
                format!(
                    "{}s · {} cycles · {} inputs",
                    snap.elapsed.as_secs(),
                    snap.cycles,
                    snap.actions
                )
                .into(),
            );
            let target = if let Some(t) = &self.target {
                match t.validate(false) {
                    Ok(()) => format!("{} · {:?}", t.label(), t.geometry().ok()),
                    Err(e) => e,
                }
            } else {
                "No target selected".into()
            };
            self.diagnostic = format!(
                "Process CPU: {cpu:.3}% (normalized across logical processors)\nWorking set: {memory:.2} MiB\nTarget: {target}\nMouse: {:?} · Keyboard: {:?}\nExecuted inputs: {} · Completed cycles: {}\nMaximum scheduling lateness: {:.2} ms\nState: {:?}\nLast engine error: {}\nProfile storage: {}\nRoblox: pending manual validation",
                backend(ui.get_mouse_backend()),
                backend(ui.get_key_backend()),
                snap.actions,
                snap.cycles,
                snap.max_late.as_secs_f64() * 1000.0,
                snap.state,
                snap.error,
                self.store.root.display()
            );
            ui.set_diagnostic(self.diagnostic.clone().into());
            if !snap.state.active() {
                if let Some(PendingProbe {
                    target: t,
                    keyboard: key,
                    before,
                }) = self.pending_probe.take()
                {
                    let mut status = match snap.state {
                        State::Completed => Compatibility::DeliveredUnverified,
                        State::Error => Compatibility::Failed,
                        _ => Compatibility::Untested,
                    };
                    if status == Compatibility::DeliveredUnverified
                        && let Some(before) = before
                        && let Some(after) = test_window::counters(&t)
                        && if key {
                            after.1 > before.1
                        } else {
                            after.0 > before.0
                        }
                    {
                        status = Compatibility::Verified;
                    }
                    self.compatibility.insert((t.handle, t.pid, key), status);
                }
                self.compatibility_label(ui);
            }
            if snap.state == State::Error {
                notice(ui, &snap.error);
            }
        }
        if self.last_save.elapsed() >= Duration::from_secs(3) {
            self.last_save = Instant::now();
            if let Err(e) = self.collect(ui).and_then(|()| {
                let bytes = serde_json::to_vec(&self.catalog).map_err(|e| e.to_string())?;
                if bytes != self.saved_json {
                    self.store.save(&self.catalog)?;
                    self.saved_json = bytes;
                }
                Ok(())
            }) {
                notice(ui, format!("Autosave: {e}"));
            }
        }
    }
}
fn used_inputs(steps: &[Step]) -> (bool, bool) {
    let mut result = (false, false);
    for s in steps.iter().filter(|s| s.enabled) {
        match &s.action {
            Action::KeyDown { .. }
            | Action::KeyUp { .. }
            | Action::Tap { .. }
            | Action::Combo { .. } => result.1 = true,
            Action::Move { .. }
            | Action::Button { .. }
            | Action::Click { .. }
            | Action::Scroll { .. } => result.0 = true,
            Action::Repeat { actions, .. } => {
                let (m, k) = used_inputs(actions);
                result.0 |= m;
                result.1 |= k;
            }
            _ => {}
        }
    }
    result
}
fn action_targets(steps: &[Step]) -> Vec<(Option<TargetIdentity>, bool)> {
    let mut targets = vec![];
    for s in steps.iter().filter(|s| s.enabled) {
        match &s.action {
            Action::Repeat { actions, .. } => targets.extend(action_targets(actions)),
            Action::Wait { .. } | Action::Stop => {}
            Action::KeyDown { .. }
            | Action::KeyUp { .. }
            | Action::Tap { .. }
            | Action::Combo { .. } => targets.push((s.target.clone(), true)),
            _ => targets.push((s.target.clone(), false)),
        }
    }
    targets
}
