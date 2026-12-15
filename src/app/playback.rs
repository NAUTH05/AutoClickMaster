use super::*;
use std::collections::HashSet;
#[derive(Default)]
struct Usage {
    mouse: bool,
    key: bool,
    bindings: HashSet<(String, String, bool)>,
}
impl Usage {
    fn inspect(&mut self, steps: &[Step]) {
        for s in steps.iter().filter(|s| s.enabled) {
            let keyboard = match &s.action {
                Action::Repeat { actions, .. } => {
                    self.inspect(actions);
                    continue;
                }
                Action::Wait { .. } | Action::Stop => continue,
                Action::KeyDown { .. }
                | Action::KeyUp { .. }
                | Action::Tap { .. }
                | Action::Combo { .. } => true,
                _ => false,
            };
            self.key |= keyboard;
            self.mouse |= !keyboard;
            let t = s.target.clone().unwrap_or_default();
            self.bindings.insert((t.process, t.title, keyboard));
        }
    }
}
fn received_pair(before: Option<(u64, u64)>, after: Option<(u64, u64)>, keyboard: bool) -> bool {
    match (before, after) {
        (Some(a), Some(b)) if keyboard => b.1.saturating_sub(a.1) >= 2,
        (Some(a), Some(b)) => b.0.saturating_sub(a.0) >= 2,
        _ => false,
    }
}
fn snapshot(
    list: &[Step],
    settings: &Playback,
    selected: Option<&str>,
) -> AppResult<(Vec<Step>, Playback)> {
    let mut playback = settings.clone();
    let steps = if let Some(id) = selected {
        playback.repeats = 1;
        let mut s = locate(list, id).ok_or("Select an action to test")?.clone();
        s.before_ms = 0;
        s.after_ms = 0;
        vec![s]
    } else {
        list.to_vec()
    };
    Ok((steps, playback))
}
impl App {
    pub(super) fn start(&mut self, u: &Ui, test: bool) -> AppResult<()> {
        self.idle()?;
        let target = self
            .target
            .clone()
            .ok_or("Select a target window before starting.")?;
        let p = self.p();
        let can_restore_min = p.playback.focus.restore_minimized
            && (p.playback.focus.auto_focus_on_start
                || p.playback.focus.policy == FocusPolicy::AutoRefocus);
        if can_restore_min {
            target.validate_identity()?;
        } else {
            target.validate(false)?;
        }
        let (steps, settings) = snapshot(
            self.list(),
            &p.playback,
            test.then_some(self.tracks[self.source()].focus.as_str()),
        )?;
        validate_steps(&steps, 0, &mut 0, &self.host.forbidden())?;
        let mut usage = Usage::default();
        usage.inspect(&steps);
        let mut bound = vec![];
        for (process, title, key) in usage.bindings {
            let t = if process.is_empty() && title.is_empty() {
                &target
            } else {
                let mut hits = self
                    .windows
                    .iter()
                    .filter(|t| t.process == process && t.title == title);
                let t = hits
                    .next()
                    .ok_or("A bound window is unavailable. Refresh and rebind the action.")?;
                if hits.next().is_some() {
                    return Err("Multiple windows match an action. Select a unique window and bind it again.".into());
                }
                t.validate(false)?;
                bound.push(t.clone());
                t
            };
            let b = if key {
                p.keyboard_backend
            } else {
                p.mouse_backend
            };
            if b == Backend::Background
                && self.compatibility.get(&(t.handle, t.pid, key)) != Some(&Compatibility::Verified)
            {
                u.set_modal(6);
                return Err(format!(
                    "Background {} for {} needs a response test. Test compatibility or choose Foreground.",
                    if key { "keyboard" } else { "clicking" },
                    t.process
                ));
            }
        }
        let needs_fg = (usage.mouse && p.mouse_backend == Backend::Foreground)
            || (usage.key && p.keyboard_backend == Backend::Foreground);
        let mut input = WinInput::new(
            target.clone(),
            p.mouse_backend,
            p.keyboard_backend,
            settings.restore_cursor,
        )?
        .with_click_config(settings.click.clone());
        input.bind(bound);
        // Issue non-blocking activation hint while this app still holds foreground privileges
        // from the user's Start click / hotkey. Never activate during background-only playback.
        if needs_fg && settings.focus.auto_focus_on_start {
            let _ =
                FocusManager::request_activation_hint(&target, settings.focus.restore_minimized);
        }
        self.host.pause_on_input(settings.pause_on_input);
        self.engine
            .start(steps, settings.clone(), Box::new(input))?;
        u.set_modal(0);
        u.set_source_title(
            if test {
                "Test once"
            } else {
                source_name(self.source())
            }
            .into(),
        );
        if needs_fg && !settings.focus.auto_focus_on_start {
            match settings.focus.policy {
                FocusPolicy::PauseUntilFocused => {
                    self.toast(
                        u,
                        "Focus the target; automation pauses whenever focus is lost.",
                    );
                }
                FocusPolicy::StopOnFocusLoss => {
                    self.toast(u, "Focus the target during the countdown.");
                }
                FocusPolicy::AutoRefocus => {}
            }
        }
        Ok(())
    }
    pub(super) fn begin(&mut self, u: &Ui) -> AppResult<()> {
        if self.take.is_some() {
            u.set_modal(3);
            return Err("Keep or discard the current take first".into());
        }
        let target = u.get_record_scope() == 0;
        if target {
            self.target
                .as_ref()
                .ok_or("Select a window, or choose Global input in Recording options.")?
                .validate(false)?;
        }
        if !matches!(self.source(), 1 | 2) {
            self.mode(u, 1)?;
        }
        u.set_page(1);
        u.set_modal(0);
        if u.get_record_delay() {
            self.countdown = Some(Instant::now() + Duration::from_secs(3));
            return Ok(());
        }
        self.record_now(u)
    }
    pub(super) fn record_now(&mut self, u: &Ui) -> AppResult<()> {
        if u.get_record_scope() == 0 {
            self.target
                .as_ref()
                .ok_or("Select a target")?
                .validate(false)?;
        }
        self.host.record(
            RecordOptions {
                scope: if u.get_record_scope() == 0 {
                    RecordScope::Target
                } else {
                    RecordScope::Global
                },
                mouse: u.get_record_mode() != 2,
                keyboard: u.get_record_mode() != 1,
                movement: u.get_record_move(),
            },
            self.target.clone(),
        )?;
        u.set_paused(false);
        u.set_source_title("Recording".into());
        Ok(())
    }
    pub(super) fn finish(&mut self, u: &Ui) -> AppResult<()> {
        let Some(rec) = self.host.stop_record() else {
            return Ok(());
        };
        u.set_paused(false);
        self.converting = true;
        self.task(move || Event::Take(readable(rec.steps)));
        Ok(())
    }
    pub(super) fn new_take(&self, take: Vec<Step>) -> Profile {
        Profile {
            name: format!("Recording {}", self.catalog.profiles.len() + 1),
            actions: take,
            source: 1,
            target: self.p().target.clone(),
            mouse_backend: self.p().mouse_backend,
            keyboard_backend: self.p().keyboard_backend,
            hotkeys: self.p().hotkeys.clone(),
            playback: self.p().playback.clone(),
            ..Profile::default()
        }
    }
    pub(super) fn merge(&mut self, u: &Ui, choice: i32) -> AppResult<()> {
        let mut items = self.take.as_ref().unwrap_or(&self.p().recording).clone();
        if items.is_empty() {
            return Err("The recording is empty".into());
        }
        rekey(&mut items);
        if choice == 0 {
            let p = self.new_take(items);
            if self.catalog.profiles.len() >= 1000 {
                return Err("Library is full".into());
            }
            self.take = None;
            self.add_profile(u, p, true)?;
        } else {
            let p = &mut self.catalog.profiles[self.active];
            let budget = 100000usize.saturating_sub(
                size(&p.points) + size(&p.recording) + usize::from(p.single.is_some()),
            );
            self.tracks[1].transact(&mut p.actions, budget, |list, focus, _| {
                let id = items[0].id.clone();
                match choice {
                    1 => list.extend(items),
                    2 => {
                        let (v, i) = siblings(list, focus).ok_or(
                            "Select a destination in Sequence before recording, or append instead.",
                        )?;
                        v.splice(i..i, items);
                    }
                    3 => *list = items,
                    _ => return Err("Choose a destination".into()),
                }
                Ok(id)
            })?;
            self.take = None;
            self.tracks[2] = Track::default();
            self.mode(u, 1)?;
            self.touch();
        }
        u.set_modal(0);
        self.toast(u, "Recording added to Macro Studio");
        Ok(())
    }
    pub(super) fn compatibility_label(&self, u: &Ui) {
        let text = |key: bool| {
            let mode = if key {
                u.get_key_mode()
            } else {
                u.get_mouse_mode()
            };
            if mode == 0 {
                return "Foreground";
            }
            match self
                .target
                .as_ref()
                .and_then(|t| self.compatibility.get(&(t.handle, t.pid, key)))
            {
                Some(Compatibility::Verified) => "Verified",
                Some(Compatibility::Unsupported) => "Unsupported • choose Foreground",
                Some(Compatibility::Failed) => "Failed • choose Foreground",
                Some(Compatibility::DeliveredUnverified) => "Confirm response",
                _ => "Verification required",
            }
        };
        u.set_compatibility(
            format!("Mouse • {}     Keyboard • {}", text(false), text(true)).into(),
        );
        u.set_pending(self.verdict.is_some());
    }
    pub(super) fn probe(&mut self, u: &Ui, key: bool) -> AppResult<()> {
        let t = self.target.clone().ok_or("Select a window first")?;
        t.validate(false)?;
        if self.verdict.is_some() {
            return Err("Report the response to the last test first.".into());
        }
        if matches!(
            self.compatibility.get(&(t.handle, t.pid, key)),
            Some(Compatibility::Unsupported | Compatibility::Failed)
        ) {
            return Err(
                "This window did not respond to background input. Choose Foreground.".into(),
            );
        }
        let a = if key {
            Action::Tap {
                key: parse_key(&u.get_probe_key())?,
                hold_ms: 50,
            }
        } else {
            let p = Position {
                x: u.get_probe_x().parse().map_err(|_| "Enter window X")?,
                y: u.get_probe_y().parse().map_err(|_| "Enter window Y")?,
                mode: Coordinates::Client,
            };
            t.point(&p)?;
            Action::Click {
                button: Button::Left,
                position: p,
                count: 1,
                hold_ms: 45,
                interval_ms: 0,
            }
        };
        let steps = vec![Step::new("Compatibility test", a)];
        validate_steps(&steps, 0, &mut 0, &self.host.forbidden())?;
        let input = WinInput::new(t.clone(), Backend::Background, Backend::Background, false)?;
        let before = test_window::counters(&t);
        self.host.pause_on_input(false);
        self.engine.start(
            steps,
            Playback {
                countdown_ms: 0,
                ..Default::default()
            },
            Box::new(input),
        )?;
        self.probe = Some(Probe {
            target: t,
            keyboard: key,
            before,
        });
        u.set_source_title("Compatibility test".into());
        Ok(())
    }
    pub(super) fn finish_probe(&mut self, u: &Ui, state: State) {
        let Some(Probe {
            target: t,
            keyboard: key,
            before,
        }) = self.probe.take()
        else {
            return;
        };
        let id = (t.handle, t.pid, key);
        let status = if state == State::Completed && t.validate(false).is_ok() {
            if received_pair(before, test_window::counters(&t), key) {
                Compatibility::Verified
            } else {
                self.verdict = Some(id);
                Compatibility::DeliveredUnverified
            }
        } else if state == State::Error {
            Compatibility::Failed
        } else {
            Compatibility::Untested
        };
        self.compatibility.insert(id, status);
        self.compatibility_label(u);
    }
    pub(super) fn verdict(&mut self, u: &Ui, observed: bool) -> AppResult<()> {
        let id = self.verdict.take().ok_or("Test background input first")?;
        if !self
            .target
            .as_ref()
            .is_some_and(|t| t.handle == id.0 && t.pid == id.1 && t.validate(false).is_ok())
        {
            return Err("The tested window changed. Select it again.".into());
        }
        self.compatibility.insert(
            id,
            if observed {
                Compatibility::Verified
            } else {
                Compatibility::Unsupported
            },
        );
        self.compatibility_label(u);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_evidence_is_device_specific() {
        let before = Some((4, 2));
        assert!(!received_pair(before, None, false));
        assert!(!received_pair(before, Some((5, 2)), false));
        assert!(!received_pair(before, Some((6, 2)), true));
        assert!(received_pair(before, Some((6, 2)), false));
        assert!(received_pair(before, Some((4, 4)), true));
    }
    #[test]
    fn single_test_never_inherits_continuous_repeat() {
        let list = [new_step(0), new_step(3)];
        let p = Playback {
            repeats: 0,
            ..Default::default()
        };
        let (steps, p) = snapshot(&list, &p, Some(&list[1].id)).unwrap();
        assert_eq!(steps, list[1..]);
        assert_eq!(p.repeats, 1);
    }
}
