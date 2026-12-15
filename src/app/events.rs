use super::*;
pub(super) enum Event {
    Windows(Vec<Target>),
    Saved(AppResult<()>),
    Import(Box<Option<AppResult<Profile>>>),
    Export(Option<AppResult<()>>),
    Take(Vec<Step>),
}
impl App {
    pub(super) fn task(&self, f: impl FnOnce() -> Event + Send + 'static) {
        let tx = self.tx.clone();
        let w = self.window.clone();
        thread::spawn(move || {
            let _ = tx.send(f());
            wake(&w);
        });
    }
    pub(super) fn refresh(&mut self) {
        if !self.refreshing {
            self.refreshing = true;
            self.task(|| Event::Windows(targets()));
        }
    }
    pub(super) fn target_list(&self, u: &Ui) {
        let q = u.get_target_search().to_lowercase();
        let recent = &self.catalog.settings.recent;
        let mut list: Vec<_> = self
            .windows
            .iter()
            .filter(|t| {
                t.process.to_lowercase().contains(&q) || t.title.to_lowercase().contains(&q)
            })
            .collect();
        list.sort_by_key(|t| {
            recent
                .iter()
                .position(|id| id == &t.identity())
                .unwrap_or(999)
        });
        u.set_targets(ModelRc::new(VecModel::from(
            list.into_iter()
                .map(|t| Card {
                    icon: t
                        .icon
                        .as_ref()
                        .map(|pixels| {
                            slint::Image::from_rgba8_premultiplied(
                                slint::SharedPixelBuffer::clone_from_slice(pixels.as_ref(), 32, 32),
                            )
                        })
                        .unwrap_or_default(),
                    uid: t.handle.to_string().into(),
                    title: t.title.clone().into(),
                    detail: t.process.clone().into(),
                    badge: if t.minimized {
                        "Minimized"
                    } else if recent.contains(&t.identity()) {
                        "Recent"
                    } else {
                        "Open"
                    }
                    .into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
    }
    pub(super) fn match_target(&mut self, u: &Ui) {
        let saved = &self.catalog.profiles[self.active].target;
        let matches: Vec<_> = self
            .windows
            .iter()
            .filter(|w| w.identity() == *saved)
            .collect();
        if self.target.is_none() && matches.len() == 1 && !saved.process.is_empty() {
            self.target = Some(matches[0].clone());
        }
        if let Some(t) = &self.target {
            let valid = t.validate(false);
            u.set_connected(valid.is_ok());
            u.set_target(t.title.clone().into());
            u.set_target_state(
                match valid {
                    Ok(()) => format!("{} • Connected", t.process),
                    Err(_) if t.validate_identity().is_err() => {
                        "Window closed • Select again".into()
                    }
                    _ => "Minimized • Restore the window".into(),
                }
                .into(),
            )
        } else {
            u.set_connected(false);
            u.set_target(
                if saved.process.is_empty() {
                    "Select a target window"
                } else {
                    &saved.title
                }
                .into(),
            );
            u.set_target_state(
                if matches.len() > 1 {
                    "Multiple matches • Select a window"
                } else if !saved.process.is_empty() {
                    "Unavailable • Select again"
                } else {
                    "Choose an application"
                }
                .into(),
            )
        }
        self.compatibility_label(u);
    }
    pub(super) fn select_target(&mut self, u: &Ui, id: &str) -> AppResult<()> {
        if id.is_empty() {
            self.target = None;
            self.pm().target = TargetIdentity::default();
        } else {
            let t = self
                .windows
                .iter()
                .find(|t| t.handle.to_string() == id)
                .ok_or("Window unavailable. Refresh and try again.")?
                .clone();
            t.validate_identity()?;
            if t.process.is_empty() {
                return Err(
                    "Windows could not identify this application. Select another window.".into(),
                );
            }
            self.pm().target = t.identity();
            let recent = &mut self.catalog.settings.recent;
            recent.retain(|r| *r != t.identity());
            recent.insert(0, t.identity());
            recent.truncate(8);
            self.target = Some(t);
        }
        self.verdict = None;
        u.set_modal(0);
        self.touch();
        self.match_target(u);
        Ok(())
    }
    fn received(&mut self, u: &Ui, event: Event) -> AppResult<()> {
        match event {
            Event::Windows(list) => {
                self.refreshing = false;
                self.windows = list;
                self.target_list(u);
                self.match_target(u);
            }
            Event::Take(take) => {
                self.converting = false;
                if take.is_empty() {
                    u.set_source_title(source_name(self.source()).into());
                    self.toast(
                        u,
                        "No events captured. Check recording scope and target focus.",
                    );
                    self.rows(u)
                } else {
                    self.take = Some(take);
                    self.tracks[2] = Track::default();
                    self.mode(u, 2)?;
                    self.toast(u, "Review this take, then choose Keep take or discard it.");
                }
            }
            Event::Saved(result) => {
                result?;
                if u.get_toast() == "Saving changes…" {
                    self.toast(u, "Saved locally");
                }
            }
            Event::Import(result) => {
                if let Some(p) = *result {
                    let p = p?;
                    self.idle()?;
                    self.commit(u)?;
                    if self.take.is_some() {
                        return Err("Keep your take before importing".into());
                    }
                    self.add_profile(u, p, false)?;
                    self.toast(u, "Imported a new profile");
                }
            }
            Event::Export(result) => {
                if let Some(result) = result {
                    result?;
                    self.toast(u, "Profile exported");
                }
            }
        }
        Ok(())
    }
    fn host_event(&mut self, u: &Ui, event: HostEvent) -> AppResult<()> {
        match event {
            HostEvent::Command(id) => {
                let cmd = match id {
                    0 if self.host.record_info().is_none() => Cmd::Record,
                    1 => Cmd::Start,
                    2 => Cmd::Pause,
                    3 => Cmd::Stop,
                    5 => Cmd::Emergency,
                    6 if self.host.record_info().is_some() || self.countdown.is_some() => Cmd::Stop,
                    _ => return Ok(()),
                };
                self.command(u, cmd, "", 0)?;
            }
            HostEvent::Captured(x, y) => self.captured(u, x, y)?,
            HostEvent::SingleCaptured { intent, x, y } => self.single_captured(u, intent, x, y)?,
            HostEvent::PointsCommitted { intent, points } => {
                self.points_committed(u, intent, points)?
            }
            HostEvent::Warning(e) => {
                if let Some(i) = self
                    .p()
                    .hotkeys
                    .iter()
                    .position(|k| e.starts_with(&format!("Hotkey {k} unavailable")))
                {
                    self.conflicts[i] = "Unavailable".into();
                    u.set_conflicts(strings(&self.conflicts));
                    if i == 5 && self.p().hotkeys[i].eq_ignore_ascii_case("CTRL+SHIFT+ESC") {
                        self.conflicts[i] = "Always active".into();
                        u.set_conflicts(strings(&self.conflicts));
                        return Ok(());
                    }
                }
                return Err(e);
            }
            HostEvent::Restore => {
                if let Some(w) = self.window.upgrade() {
                    w.show().map_err(|e| e.to_string())?;
                    w.window().set_minimized(false);
                }
            }
            HostEvent::Exit => {
                self.engine.stop();
                if let Some(w) = self.window.upgrade() {
                    self.placement(&w)
                }
                if let Err(e) = self.commit(u) {
                    if let Some(w) = self.window.upgrade() {
                        let _ = w.show();
                        w.window().set_minimized(false);
                    }
                    return Err(format!("{e} Apply or reset the edit before closing."));
                }
                let _ = slint::quit_event_loop();
            }
            HostEvent::WindowPicked(h) => {
                self.select_target(u, &h.to_string())?;
            }
            HostEvent::PickEnded => {
                self.picking = None;
                self.pick_target_id = None;
                if let Some(w) = self.window.upgrade() {
                    w.show().map_err(|e| e.to_string())?;
                }
            }
            HostEvent::KeyCaptured(key, chord) => {
                let i = u.get_capturing();
                self.cancel_key(u);
                u.set_toast("".into());
                if i < 0 || key.vk == 27 {
                    return Ok(());
                }
                if i == 7 {
                    let mut d = u.get_draft();
                    d.key = if d.kind == 4 { chord } else { key_name(key) }.into();
                    u.set_draft(d);
                    self.edit = Some(Instant::now());
                    self.commit(u)?;
                } else {
                    self.shortcut(u, i as usize, chord)?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn status(&mut self, u: &Ui) {
        let snap = self.engine.snapshot();
        let state = snap.state;
        if self.probe.is_some() && !state.active() {
            self.finish_probe(u, state);
        }
        if self.last != state
            && matches!(
                state,
                State::Error | State::TargetUnavailable | State::RecoveryFailed
            )
        {
            u.set_error(snap.error.clone().into())
        }
        if (self.last.active() || self.last == State::Recording)
            && !state.active()
            && state != State::Recording
        {
            u.set_source_title(source_name(self.source()).into());
            self.host.pause_on_input(false);
        }
        self.last = state;
        u.set_busy(state.active());
        u.set_recording(state == State::Recording || self.countdown.is_some());
        u.set_working(self.converting || self.picking.is_some());
        if state != State::Recording {
            u.set_paused(matches!(state, State::Paused | State::PausedInput));
        }
        let status = if self.converting {
            "Processing"
        } else if self.countdown.is_some() {
            "Starting"
        } else if state == State::Recording && u.get_paused() {
            "Paused"
        } else {
            state.label()
        };
        u.set_status(status.into());
        u.set_current_id(if state.active() {
            snap.current.into()
        } else {
            Default::default()
        });
        u.set_current(if state.active() {
            if !snap.status_detail.is_empty()
                && (state.paused_like()
                    || matches!(state, State::ActivatingTarget | State::Countdown))
            {
                snap.status_detail.into()
            } else {
                snap.current_name.into()
            }
        } else {
            Default::default()
        });
        u.set_metrics(
            if let Some(end) = self.countdown {
                format!(
                    "Recording in {} s",
                    end.saturating_duration_since(Instant::now()).as_secs() + 1
                )
            } else if let Some((n, elapsed, _)) = self.host.record_info() {
                format!("{elapsed}s  •  {n} events")
            } else {
                let rec = if snap.focus_recoveries > 0 {
                    format!("  •  {} refocus", snap.focus_recoveries)
                } else {
                    String::new()
                };
                format!(
                    "{}s  •  {} {}  •  {} {} ({} inputs){}",
                    snap.elapsed.as_secs(),
                    snap.cycles,
                    if snap.cycles == 1 { "cycle" } else { "cycles" },
                    snap.logical_clicks,
                    if snap.logical_clicks == 1 {
                        "click"
                    } else {
                        "clicks"
                    },
                    snap.actions,
                    rec
                )
            }
            .into(),
        );
    }
    pub(super) fn tick(&mut self, u: &Ui, timed: bool) -> AppResult<()> {
        while let Ok(event) = self.host.events.try_recv() {
            if let Err(e) = self.host_event(u, event) {
                u.set_error(e.into());
            }
        }
        while let Ok(event) = self.rx.try_recv() {
            if let Err(e) = self.received(u, event) {
                u.set_error(e.into());
            }
        }
        if self.countdown.is_some_and(|end| Instant::now() >= end) {
            self.countdown = None;
            if let Err(e) = self.record_now(u) {
                u.set_error(e.into());
            }
        }
        if self.host.record_info().is_some_and(|info| info.2) {
            self.finish(u)?;
            u.set_error("Recording reached 100,000 events. Review the captured take.".into());
        }
        if timed
            && self.host.record_info().is_some()
            && u.get_record_scope() == 0
            && self
                .target
                .as_ref()
                .is_none_or(|t| t.validate(false).is_err())
        {
            self.finish(u)?;
            u.set_error("The target closed or was minimized. Recording stopped.".into());
        }
        if timed
            && u.get_capturing() >= 0
            && (self.notice.elapsed() > Duration::from_secs(15) || !own_foreground())
        {
            self.cancel_key(u);
            self.toast(u, "Key capture cancelled");
        }
        if timed
            && !self.invalid
            && self
                .edit
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(450))
            && self.idle().is_ok()
        {
            if let Err(e) = self.commit(u) {
                self.invalid = true;
                if u.get_error().is_empty() {
                    u.set_error(e.into());
                }
            } else if u.get_page() == 2 {
                self.library(u)
            }
        }
        if self
            .dirty
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(550))
        {
            self.queue_save()?;
        }
        if self.notice.elapsed() > Duration::from_secs(5) && !u.get_toast().is_empty() {
            u.set_toast("".into());
        }
        if self.stats.elapsed() > Duration::from_secs(1) {
            self.stats = Instant::now();
            if self.target.is_some() {
                self.match_target(u)
            }
            if u.get_page() == 3 {
                let (cpu, mem) = self.meter.sample();
                let snap = self.engine.snapshot();
                u.set_diagnostic(format!("CPU {cpu:.3}%   •   Working set {mem:.1} MiB   •   Max lateness {:.2} ms\n{}\n{}",snap.max_late.as_secs_f64()*1000.,self.target.as_ref().map(Target::label).unwrap_or_default(),snap.error).into())
            }
        }
        self.status(u);
        Ok(())
    }
}
