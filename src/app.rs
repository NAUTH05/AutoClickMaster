use crate::{AppWindow, Card, Cmd, Desk, Draft, Row};
use auto_click::{
    core::{
        action::*,
        engine::{Engine, State},
        recorder::*,
        timeline::*,
    },
    platform::*,
    profiles::*,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
mod editor;
mod events;
mod library;
mod playback;
mod view;
use editor::*;
use events::*;
use view::*;
type Ui<'a> = Desk<'a>;
struct Probe {
    target: Target,
    keyboard: bool,
    before: Option<(u64, u64)>,
}
struct App {
    window: slint::Weak<AppWindow>,
    catalog: Catalog,
    active: usize,
    host: HookHost,
    engine: Arc<Engine>,
    windows: Vec<Target>,
    target: Option<Target>,
    compatibility: HashMap<(isize, u32, bool), Compatibility>,
    probe: Option<Probe>,
    verdict: Option<(isize, u32, bool)>,
    tracks: [Track; 4],
    rows: Rc<TimelineModel>,
    clipboard: Vec<Step>,
    take: Option<Vec<Step>>,
    countdown: Option<Instant>,
    converting: bool,
    picking: Option<CaptureIntent>,
    pick_target_id: Option<String>,
    dirty: Option<Instant>,
    edit: Option<Instant>,
    invalid: bool,
    notice: Instant,
    stats: Instant,
    meter: ResourceMeter,
    save: mpsc::Sender<Catalog>,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    refreshing: bool,
    confirm: Option<Cmd>,
    last: State,
    conflicts: Vec<String>,
    recent_source: usize,
    quick: usize,
    full_size: Option<slint::PhysicalSize>,
}
impl App {
    fn p(&self) -> &Profile {
        &self.catalog.profiles[self.active]
    }
    fn pm(&mut self) -> &mut Profile {
        &mut self.catalog.profiles[self.active]
    }
    fn source(&self) -> usize {
        self.p().source
    }
    fn list(&self) -> &[Step] {
        if self.source() == 2
            && let Some(t) = &self.take
        {
            t
        } else {
            self.p().steps()
        }
    }
    fn touch(&mut self) {
        self.pm().modified = now();
        self.dirty = Some(Instant::now());
    }
    fn toast(&mut self, u: &Ui, msg: &str) {
        u.set_toast(msg.into());
        self.notice = Instant::now();
    }
    fn queue_save(&mut self) -> AppResult<()> {
        self.save
            .send(self.catalog.clone())
            .map_err(|_| "Save worker stopped")?;
        self.dirty = None;
        Ok(())
    }
    fn idle(&self) -> AppResult<()> {
        if self.engine.snapshot().state.active()
            || self.host.record_info().is_some()
            || self.countdown.is_some()
            || self.converting
            || self.picking.is_some()
            || self.probe.is_some()
        {
            Err("Finish the active task before changing the workspace.".into())
        } else {
            Ok(())
        }
    }
    fn request(&mut self, u: &Ui, cmd: Cmd, message: &str) {
        self.confirm = Some(cmd);
        u.set_confirm_text(message.into());
        u.set_modal(4);
    }
    fn compact(&mut self, u: &Ui) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let size = if let Some(size) = self.full_size.take() {
            u.set_mini(false);
            size
        } else {
            self.full_size = Some(w.window().size());
            u.set_mini(true);
            slint::LogicalSize::new(630., 148.).to_physical(w.window().scale_factor())
        };
        let weak = self.window.clone();
        slint::Timer::single_shot(Duration::from_millis(35), move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_size(size);
            }
        });
    }
    fn command(&mut self, u: &Ui, c: Cmd, s: &str, n: i32) -> AppResult<()> {
        use Cmd::*;
        match c {
            Tick | Events => return self.tick(u, c == Tick),
            Emergency | Stop => {
                self.engine.stop();
                self.countdown = None;
                self.cancel_key(u);
                if self.host.record_info().is_some() {
                    self.finish(u)?
                }
                return Ok(());
            }
            Pause => {
                if self.host.record_info().is_some() {
                    u.set_paused(self.host.pause_recording())
                } else {
                    let snap = self.engine.snapshot();
                    let resuming = matches!(snap.state, State::Paused | State::PausedInput);
                    if resuming
                        && self.p().playback.focus.auto_focus_on_start
                        && (self.p().mouse_backend == Backend::Foreground
                            || self.p().keyboard_backend == Backend::Foreground)
                        && let Some(t) = &self.target
                    {
                        let _ = FocusManager::request_activation_hint(
                            t,
                            self.p().playback.focus.restore_minimized,
                        );
                    }
                    self.engine.pause_resume()
                }
                return Ok(());
            }
            Compact => {
                if !u.get_mini() {
                    self.commit(u)?;
                    self.cancel_key(u);
                }
                self.compact(u);
                return Ok(());
            }
            Hide => {
                if !self.host.tray_available() {
                    return Err("The tray is unavailable. Use minimize instead.".into());
                }
                if let Some(w) = self.window.upgrade() {
                    w.hide().map_err(|e| e.to_string())?
                }
                return Ok(());
            }
            Record if self.host.record_info().is_some() => return self.finish(u),
            Record if self.countdown.is_some() => {
                self.countdown = None;
                return Ok(());
            }
            Dismiss => {
                self.confirm = None;
                u.set_modal(0);
                u.set_filter("".into());
                return Ok(());
            }
            CancelKey => {
                self.cancel_key(u);
                return Ok(());
            }
            Search => {
                self.library(u);
                return Ok(());
            }
            TargetSearch => {
                self.target_list(u);
                return Ok(());
            }
            Refresh => {
                self.refresh();
                return Ok(());
            }
            Receiver => {
                let path = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name("input_test_window.exe");
                std::process::Command::new(path)
                    .spawn()
                    .map_err(|e| format!("Keep the receiver beside the app. {e}"))?;
                let weak = self.window.clone();
                slint::Timer::single_shot(Duration::from_millis(600), move || {
                    if let Some(w) = weak.upgrade() {
                        w.global::<Desk>()
                            .invoke_dispatch(Cmd::Refresh, "".into(), 0)
                    }
                });
                self.refresh();
                return Ok(());
            }
            Revert => {
                self.edit = None;
                self.load_fields(u);
                self.show_draft(u);
                return Ok(());
            }
            Change => {
                self.invalid = false;
                self.edit = Some(Instant::now());
                self.compatibility_label(u);
                return Ok(());
            }
            _ => {}
        }
        self.idle()?;
        if u.get_capturing() >= 0 {
            self.cancel_key(u);
        }
        if u.get_modal() != 0 && matches!(c, Start | Record) {
            return Err("Close the dialog before starting.".into());
        }
        if c != Raw {
            self.commit(u)?;
        }
        match c {
            Navigate => {
                if n < 2 {
                    let src = if n == 0 {
                        self.quick
                    } else {
                        self.recent_source
                    };
                    self.mode(u, src)?;
                } else {
                    u.set_page(n);
                    self.library(u);
                }
            }
            Mode => self.mode(u, n as usize)?,
            Start => self.start(u, false)?,
            Test => {
                u.set_modal(0);
                self.start(u, true)?;
            }
            TestRow => {
                if !s.is_empty() {
                    let i = self.source();
                    self.tracks[i].select(s);
                    self.rows(u);
                }
                u.set_modal(0);
                self.start(u, true)?;
            }
            Preset => self.apply_preset(u, n)?,
            ApplyMarked => self.apply_to_marked(u)?,
            Save if self.take.is_some() => u.set_modal(3),
            Apply | Save => {
                self.queue_save()?;
                self.library(u);
                self.toast(u, "Saving changes…");
            }
            Record => self.begin(u)?,
            Discard => self.request(
                u,
                Discard,
                "Discard this take and restore the previous recording?",
            ),
            Merge if n == 3 => self.request(
                u,
                Merge,
                "Replace all actions in this sequence with the recording?",
            ),
            Merge => self.merge(u, n)?,
            Confirm => {
                u.set_modal(0);
                match self.confirm.take() {
                    Some(Discard) => {
                        self.take = None;
                        self.tracks[2] = Track::default();
                        self.mode(u, 1)?;
                    }
                    Some(Merge) => self.merge(u, 3)?,
                    Some(DeleteProfile) => self.delete(u)?,
                    _ => {}
                }
            }
            SelectTarget => self.select_target(u, s)?,
            Probe => self.probe(u, n == 1)?,
            Verdict => self.verdict(u, n == 1)?,
            Pick | EditPoints | ReplacePos | PickWindow | Preview => {
                if !s.is_empty() && c == ReplacePos {
                    let i = self.source();
                    self.tracks[i].select(s);
                    self.rows(u);
                }
                let intent = match c {
                    PickWindow => CaptureIntent::PickTargetWindow,
                    Preview => CaptureIntent::PreviewPoints,
                    EditPoints => CaptureIntent::EditPoints,
                    ReplacePos => CaptureIntent::ReplaceSelectedPoint,
                    _ if n == 1 => CaptureIntent::AddMultiplePoints,
                    _ => CaptureIntent::ReplaceSelectedPoint,
                };
                self.start_capture(u, intent)?;
            }
            Key | Shortcut => {
                u.set_capturing(if c == Key { 7 } else { n });
                self.host.capture_key();
                self.toast(u, "Press a key or combination. Esc cancels.");
            }
            ResetKey => self.shortcut(u, n as usize, default_hotkeys()[n as usize].clone())?,
            Create | CloneProfile | DeleteProfile | SelectProfile | OpenProfile | RunProfile
            | Favorite | ImportFile | ExportFile => self.profile_action(u, c, s)?,
            _ => self.edit_action(u, c, s, n)?,
        }
        Ok(())
    }
}
fn wake(w: &slint::Weak<AppWindow>) {
    let _ = w.upgrade_in_event_loop(|w| {
        w.global::<Desk>()
            .invoke_dispatch(Cmd::Events, "".into(), 0)
    });
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::user()?;
    let (catalog, warning) = store.load()?;
    let active = catalog
        .profiles
        .iter()
        .position(|p| p.id == catalog.active)
        .unwrap_or(0);
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.root.join("application.log"))?;
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(
            catalog
                .settings
                .log_level
                .parse::<tracing::Level>()
                .unwrap_or(tracing::Level::INFO),
        )
        .with_writer(std::sync::Mutex::new(log))
        .init();
    let window = AppWindow::new()?;
    let u = window.global::<Desk>();
    let engine = Arc::new(Engine::new());
    let weak = window.as_weak();
    let host = HookHost::start(
        engine.clone(),
        catalog.profiles[active].hotkeys.clone(),
        move || wake(&weak),
    )?;
    let (tx, rx) = mpsc::channel();
    let (save, requests) = mpsc::channel::<Catalog>();
    let done = tx.clone();
    let weak = window.as_weak();
    let writer = thread::spawn(move || {
        while let Ok(mut catalog) = requests.recv() {
            while let Ok(newer) = requests.try_recv() {
                catalog = newer;
            }
            let _ = done.send(Event::Saved(store.save(&catalog)));
            wake(&weak);
        }
        store
    });
    let app = Rc::new(RefCell::new(App {
        window: window.as_weak(),
        catalog,
        active,
        engine,
        host,
        windows: vec![],
        target: None,
        tracks: Default::default(),
        rows: Rc::default(),
        clipboard: vec![],
        compatibility: HashMap::new(),
        probe: None,
        verdict: None,
        take: None,
        converting: false,
        countdown: None,
        picking: None,
        pick_target_id: None,
        dirty: None,
        edit: None,
        invalid: false,
        notice: Instant::now(),
        stats: Instant::now(),
        meter: ResourceMeter::default(),
        save,
        tx,
        rx,
        refreshing: false,
        confirm: None,
        last: State::Idle,
        conflicts: vec![String::new(); 7],
        recent_source: 1,
        quick: 3,
        full_size: None,
    }));
    u.on_matches(|a, b| a.to_lowercase().contains(&b.to_lowercase()));
    {
        let mut a = app.borrow_mut();
        u.set_rows(ModelRc::from(a.rows.clone()));
        a.load(&u, true);
        a.refresh();
        if let Some(msg) = warning {
            u.set_error(msg.into())
        }
    }
    let weak = window.as_weak();
    let a = app.clone();
    u.on_dispatch(move |c, s, n| {
        if let Some(window) = weak.upgrade() {
            let u = window.global::<Desk>();
            let Ok(mut a) = a.try_borrow_mut() else {
                return;
            };
            if !matches!(c, Cmd::Tick | Cmd::Events) {
                u.set_error("".into());
            }
            if let Err(e) = a.command(&u, c, &s, n) {
                u.set_error(e.into());
            }
            if u.get_mini() && (u.get_modal() != 0 || u.get_reviewing()) {
                a.compact(&u);
            }
            if !matches!(c, Cmd::Tick | Cmd::Events) {
                a.status(&u);
            }
        }
    });
    let a = app.clone();
    let weak = window.as_weak();
    window.window().on_close_requested(move || {
        let mut a = a.borrow_mut();
        if let Some(w) = weak.upgrade() {
            let u = w.global::<Desk>();
            if a.catalog.settings.close_to_tray && a.host.tray_available() {
                let _ = w.hide();
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if let Err(e) = a.commit(&u) {
                u.set_error(format!("{e} Apply or reset the edit before closing.").into());
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            a.placement(&w);
        }
        a.engine.stop();
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    {
        let a = app.borrow();
        if !a.catalog.settings.start_hidden || !a.host.tray_available() {
            window.show()?;
        }
        if let Some((x, y, w, h)) = a.catalog.settings.placement
            && (700..=16000).contains(&w)
            && (500..=16000).contains(&h)
            && on_monitor(x.saturating_add(40), y.saturating_add(40))
        {
            window
                .window()
                .set_position(slint::PhysicalPosition::new(x, y));
            window.window().set_size(slint::PhysicalSize::new(w, h));
        }
    }
    slint::run_event_loop_until_quit()?;
    let mut a = app.borrow_mut();
    a.engine.shutdown();
    if let Some(rec) = a.host.stop_record() {
        a.take = Some(readable(rec.steps));
    }
    if a.converting {
        while let Ok(event) = a.rx.recv() {
            if let Event::Take(t) = event {
                a.take = Some(t);
                break;
            }
        }
    }
    if let Some(take) = a.take.take()
        && !take.is_empty()
    {
        let p = a.new_take(take);
        a.catalog.profiles.push(p);
    }
    let (dummy, _) = mpsc::channel();
    drop(std::mem::replace(&mut a.save, dummy));
    let store = writer.join().map_err(|_| "Save worker failed")?;
    store.save(&a.catalog)?;
    Ok(())
}
