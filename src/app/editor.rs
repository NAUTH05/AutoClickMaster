use super::*;
impl App {
    pub(super) fn mode(&mut self, u: &Ui, source: usize) -> AppResult<()> {
        if self.take.is_some() && source != 2 {
            u.set_modal(3);
            return Err("Keep or discard your take first.".into());
        }
        if source > 3 {
            return Err("Unknown sequence".into());
        }
        if source == 3 && self.p().single.is_none() {
            if size(&self.p().points) + size(&self.p().actions) + size(&self.p().recording)
                >= 100000
            {
                return Err("This profile is full. Create a new profile for Single point.".into());
            }
            self.pm().single = Some(default_click(Coordinates::Cursor));
        }
        if self.source() != source {
            self.pm().source = source;
            self.touch();
        }
        if matches!(source, 1 | 2) {
            self.recent_source = source;
            u.set_page(1)
        } else {
            self.quick = source;
            u.set_page(0)
        }
        u.set_run_options(false);
        if u.get_narrow() {
            u.set_inspector(false);
        }
        u.set_source(source as i32);
        self.rows(u);
        Ok(())
    }
    fn data(&mut self) -> (&mut Track, &mut Vec<Step>, usize) {
        let i = self.source();
        let p = &mut self.catalog.profiles[self.active];
        let t = &mut self.tracks[i];
        if i == 2
            && let Some(take) = self.take.as_mut()
        {
            return (t, take, 100000);
        }
        let other = match i {
            0 => size(&p.actions) + size(&p.recording),
            1 => size(&p.points) + size(&p.recording),
            _ => size(&p.points) + size(&p.actions),
        } + p.single.is_some() as usize;
        let v = match i {
            0 => &mut p.points,
            1 => &mut p.actions,
            _ => &mut p.recording,
        };
        (t, v, 100000usize.saturating_sub(other))
    }
    pub(super) fn show_draft(&self, u: &Ui) {
        let focus = &self.tracks[self.source()].focus;
        u.set_draft(locate(self.list(), focus).map(draft).unwrap_or_default());
    }
    pub(super) fn rows(&mut self, u: &Ui) {
        let i = self.source();
        let t = &self.tracks[i];
        if locate(self.list(), &t.focus).is_none() {
            let id = self
                .list()
                .first()
                .map(|s| s.id.clone())
                .unwrap_or_default();
            self.tracks[i].select(&id);
        }
        let t = &self.tracks[i];
        u.set_can_undo(t.can_undo());
        u.set_can_redo(t.can_redo());
        u.set_reviewing(self.take.is_some());
        u.set_has_recording(
            self.take
                .as_ref()
                .map_or(!self.p().recording.is_empty(), |v| !v.is_empty()),
        );
        u.set_source_title(
            if self.take.is_some() {
                "New take"
            } else {
                source_name(i)
            }
            .into(),
        );
        self.show_draft(u);
        update_rows(&self.rows, self.list(), t);
        self.update_estimate(u);
    }
    pub(super) fn update_estimate(&self, u: &Ui) {
        let list = self.list();
        if list.is_empty() {
            u.set_estimated_cycle("".into());
        } else {
            let ms = estimate_sequence_ms(list, &self.p().playback);
            u.set_estimated_cycle(format!("Est. cycle: ~{}", duration_text(ms)).into());
        }
    }
    pub(super) fn commit(&mut self, u: &Ui) -> AppResult<()> {
        if self.edit.is_none() {
            return Ok(());
        }
        let d = u.get_draft();
        let i = self.source();
        if u.get_profile_id() != self.p().id
            || i as i32 != u.get_source()
            || d.uid != self.tracks[i].focus
        {
            return Err("Select the action again before applying changes".into());
        }
        let changed = if !d.uid.is_empty() {
            let orig = locate(self.list(), &d.uid).ok_or("Action disappeared")?;
            if draft(orig) == d {
                None
            } else {
                Some(commit_draft(&d, orig, self.target.as_ref())?)
            }
        } else {
            None
        };
        let name = u.get_profile_name().trim().to_string();
        let desc = u.get_description().to_string();
        if name.is_empty() || name.len() > 256 || desc.len() > 16384 {
            return Err("Enter a profile name up to 256 bytes and a shorter description.".into());
        }
        let focus = FocusConfig {
            auto_focus_on_start: u.get_auto_focus_start(),
            policy: match u.get_focus_policy() {
                1 => FocusPolicy::PauseUntilFocused,
                2 => FocusPolicy::AutoRefocus,
                _ => FocusPolicy::StopOnFocusLoss,
            },
            stabilize_ms: parse_duration(&u.get_focus_stabilize())?,
            timeout_ms: parse_duration(&u.get_focus_timeout())?,
            max_attempts: u
                .get_focus_attempts()
                .trim()
                .parse()
                .map_err(|_| "Enter focus recovery attempts from 1 to 20")?,
            cooldown_ms: parse_duration(&u.get_focus_cooldown())?,
            resume_on_recover: u.get_focus_resume(),
            restore_minimized: u.get_focus_restore_min(),
            pause_on_user_switch: u.get_focus_pause_switch(),
        };
        let click = ClickConfig {
            position_tolerance_px: u
                .get_click_tolerance()
                .trim()
                .parse()
                .map_err(|_| "Enter cursor tolerance in pixels (0–16)")?,
            settle_delay_ms: parse_duration(&u.get_click_settle())?,
            min_hold_ms: parse_duration(&u.get_click_min_hold())?,
            position_timeout_ms: parse_duration(&u.get_click_timeout())?,
            max_reposition_attempts: u
                .get_click_retries()
                .trim()
                .parse()
                .map_err(|_| "Enter reposition retries from 1 to 10")?,
            debug_logging: u.get_click_debug(),
        };
        let settings = Playback {
            speed: u
                .get_speed()
                .trim()
                .parse()
                .map_err(|_| "Enter a playback speed from 0.05 to 20")?,
            repeats: if u.get_continuous() {
                0
            } else {
                u.get_repeats()
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Enter a positive cycle count or choose continuous")?
            },
            loop_delay_ms: parse_duration(&u.get_delay())?,
            countdown_ms: parse_duration(&u.get_countdown())?,
            min_interval_ms: parse_duration(&u.get_minimum())?,
            max_actions_per_second: u
                .get_max_rate()
                .parse()
                .map_err(|_| "Enter an event rate from 1 to 1000")?,
            restore_cursor: u.get_restore(),
            pause_on_input: u.get_pause_input(),
            focus,
            click,
        };
        if settings.focus.stabilize_ms > 5_000
            || !(500..=300_000).contains(&settings.focus.timeout_ms)
            || !(1..=20).contains(&settings.focus.max_attempts)
            || !(50..=10_000).contains(&settings.focus.cooldown_ms)
        {
            return Err(
                "Focus recovery: stabilization <= 5 s, timeout 500 ms–5 min, attempts 1–20, cooldown 50 ms–10 s.".into(),
            );
        }
        if !(0..=16).contains(&settings.click.position_tolerance_px)
            || settings.click.settle_delay_ms > 500
            || settings.click.min_hold_ms > 500
            || !(10..=5_000).contains(&settings.click.position_timeout_ms)
            || !(1..=10).contains(&settings.click.max_reposition_attempts)
        {
            return Err(
                "Click reliability: tolerance 0–16 px, settle/hold <= 500 ms, timeout 10 ms–5 s, retries 1–10.".into(),
            );
        }
        if settings.countdown_ms > 3600000 {
            return Err("Countdown cannot exceed one hour".into());
        }
        if !(0.05..=20.).contains(&settings.speed) {
            return Err("Playback speed must be 0.05–20×".into());
        }
        if !(1..=60000).contains(&settings.min_interval_ms)
            || !(1..=1000).contains(&settings.max_actions_per_second)
        {
            return Err("Use 1–60,000 ms minimum and 1–1,000 events per second".into());
        }
        if settings.repeats > 1000000 {
            return Err("Limit cycles to 1,000,000".into());
        }
        if u.get_log_level().parse::<tracing::Level>().is_err() {
            return Err("Choose error, warn, info, debug or trace".into());
        }
        if let Some(step) = changed {
            self.replace(step)?;
        }
        let p = self.pm();
        p.name = name;
        p.description = desc;
        p.playback = settings;
        p.mouse_backend = backend(u.get_mouse_mode());
        p.keyboard_backend = backend(u.get_key_mode());
        self.host.profile(&self.p().name);
        let cfg = &mut self.catalog.settings;
        cfg.light = u.get_light();
        cfg.start_hidden = u.get_start_hidden();
        cfg.close_to_tray = u.get_close_tray();
        cfg.log_level = u.get_log_level().to_string();
        self.edit = None;
        self.touch();
        u.set_can_undo(self.tracks[i].can_undo());
        u.set_can_redo(self.tracks[i].can_redo());
        update_rows(&self.rows, self.list(), &self.tracks[i]);
        self.update_estimate(u);
        self.compatibility_label(u);
        Ok(())
    }
    fn replace(&mut self, step: Step) -> AppResult<()> {
        if self.source() == 3 {
            self.pm().single = Some(step);
            return Ok(());
        }
        let (t, v, b) = self.data();
        t.transact(v, b, |list, focus, _| {
            let (v, i) = siblings(list, focus).ok_or("Select the action again")?;
            v[i] = step;
            Ok(focus.into())
        })
    }
    pub(super) fn edit_action(&mut self, u: &Ui, c: Cmd, s: &str, n: i32) -> AppResult<()> {
        use Cmd::*;
        let i = self.source();
        if i == 3 {
            return Err("Open Multi point to edit a sequence".into());
        }
        u.set_modal(0);
        if c == LoadRaw || c == Raw {
            let mut step = locate(self.list(), &self.tracks[i].focus)
                .ok_or("Select an action")?
                .clone();
            if c == LoadRaw {
                u.set_raw(
                    serde_json::to_string_pretty(&step.action)
                        .map_err(|e| e.to_string())?
                        .into(),
                );
                u.set_modal(7);
                return Ok(());
            }
            u.set_modal(7);
            step.action = serde_json::from_str(&u.get_raw()).map_err(|e| e.to_string())?;
            if let Action::Repeat { actions, .. } = &mut step.action {
                rekey(actions)
            }
            self.replace(step)?;
            u.set_modal(0);
            self.rows(u);
            self.touch();
            return Ok(());
        }
        let mut clip = if c == Paste {
            self.clipboard.clone()
        } else {
            vec![]
        };
        let (t, v, budget) = self.data();
        if matches!(c, Choose | Mark | Drag | Fold) && locate(v, s).is_none() {
            return Err("Select an existing action".into());
        }
        match c {
            Choose => {
                if t.focus != s {
                    t.select(s);
                }
                u.set_inspector(true);
                u.set_run_options(false);
            }
            Mark => {
                if s == t.focus {
                    if let Some(next) = t.marked.iter().next().cloned() {
                        t.focus = next.clone();
                        t.marked.remove(&next);
                    }
                } else if !t.marked.remove(s) {
                    t.marked.insert(s.into());
                }
            }
            Fold => {
                if !t.folded.remove(s) {
                    t.folded.insert(s.into());
                    t.select(s);
                }
            }
            Copy => {
                self.clipboard = t.copy(v)?;
                u.set_can_paste(true);
                self.toast(u, "Copied selection");
                return Ok(());
            }
            Paste => {
                rekey(&mut clip);
                t.insert(v, budget, clip, false, false)?;
            }
            Undo | Redo => {
                t.restore(v, c == Undo);
                if size(v) > budget {
                    t.restore(v, c != Undo);
                    return Err("This revision would exceed the profile limit.".into());
                }
            }
            Add => {
                t.insert(
                    v,
                    budget,
                    vec![new_step(n)],
                    u.get_insertion() == 1,
                    u.get_insertion() == 2,
                )?;
                u.set_inspector(true);
                u.set_run_options(false);
                u.set_filter("".into());
                u.set_insertion(0);
            }
            _ => {
                let op = match c {
                    Drag => {
                        t.select(s);
                        Op::Move(n as isize)
                    }
                    Up => Op::Up,
                    Down => Op::Down,
                    Duplicate => Op::Duplicate,
                    Remove => Op::Delete,
                    Toggle => Op::Toggle,
                    Group => Op::Group,
                    Ungroup => Op::Ungroup,
                    Trim => Op::Trim,
                    NoMoves => Op::NoMoves,
                    NoIdle => Op::NoIdle,
                    _ => return Err("Unavailable command".into()),
                };
                t.edit(v, budget, op)?;
            }
        }
        if !matches!(c, Choose | Mark | Fold) {
            self.touch()
        }
        self.rows(u);
        Ok(())
    }
    pub(super) fn apply_preset(&mut self, u: &Ui, n: i32) -> AppResult<()> {
        let preset = match n {
            0 => TimingPreset::Fast,
            2 => TimingPreset::Reliable,
            _ => TimingPreset::Balanced,
        };
        let p = self.pm();
        p.playback.click = preset.click_config();
        p.playback.loop_delay_ms = preset.default_loop_delay_ms();
        let hold = preset.default_hold_ms();
        let interval = preset.default_interval_ms();
        if let Some(s) = p.single.as_mut()
            && let Action::Click {
                hold_ms,
                interval_ms,
                ..
            } = &mut s.action
        {
            *hold_ms = hold;
            *interval_ms = interval;
        }
        self.load_fields(u);
        self.show_draft(u);
        self.update_estimate(u);
        self.touch();
        self.toast(u, &format!("Applied {preset:?} timing preset"));
        Ok(())
    }

    pub(super) fn apply_to_marked(&mut self, u: &Ui) -> AppResult<()> {
        if self.source() != 0 {
            return Err("Switch to Multi point to apply settings across points.".into());
        }
        let (t, v, budget) = self.data();
        if t.marked.is_empty() {
            return Err("Mark additional points with the checkmark first.".into());
        }
        t.transact(v, budget, |list, focus, marked| {
            let src = locate(list, focus)
                .ok_or("Select a source point first")?
                .clone();
            let Action::Click {
                button: sb,
                count: sc,
                hold_ms: sh,
                interval_ms: si,
                ..
            } = src.action
            else {
                return Err("Select a click point to copy settings from".into());
            };
            for step in list.iter_mut() {
                if marked.contains(&step.id) {
                    step.before_ms = src.before_ms;
                    step.after_ms = src.after_ms;
                    if let Action::Click {
                        button,
                        count,
                        hold_ms,
                        interval_ms,
                        ..
                    } = &mut step.action
                    {
                        *button = sb;
                        *count = sc;
                        *hold_ms = sh;
                        *interval_ms = si;
                    }
                }
            }
            Ok(focus.into())
        })?;
        self.touch();
        self.rows(u);
        self.toast(u, "Applied button & timing to marked points");
        Ok(())
    }

    pub(super) fn start_capture(&mut self, u: &Ui, intent: CaptureIntent) -> AppResult<()> {
        let mut points = vec![];
        let mut target_rect = None;
        let mut selected = None;
        let label = if intent == CaptureIntent::PickTargetWindow {
            "Select window".into()
        } else {
            let t = self
                .target
                .as_ref()
                .ok_or("Select a target window before picking or editing points.")?;
            t.validate(false)?;
            let ((ox, oy), (w, h)) = t.geometry()?;
            target_rect = Some((ox, oy, ox + w, oy + h));

            if matches!(
                intent,
                CaptureIntent::EditPoints | CaptureIntent::AddMultiplePoints
            ) && self.source() != 0
            {
                return Err("Switch to Multi point to use the Visual Point Editor.".into());
            }

            let focus_id = self.tracks[self.source()].focus.clone();
            if matches!(
                intent,
                CaptureIntent::PreviewPoints
                    | CaptureIntent::EditPoints
                    | CaptureIntent::AddMultiplePoints
                    | CaptureIntent::ReplaceSelectedPoint
            ) {
                let list = if intent == CaptureIntent::PreviewPoints
                    && u.get_inspector()
                    && self.source() != 0
                {
                    locate(self.list(), &focus_id)
                        .map(std::slice::from_ref)
                        .unwrap_or_default()
                } else {
                    self.list()
                };
                for s in list {
                    if let Some(p) = position(&s.action)
                        && let Ok((_, screen)) = t.point(p)
                    {
                        if s.id == focus_id {
                            selected = Some(points.len());
                        }
                        points.push(EditorPoint {
                            id: Some(s.id.clone()),
                            name: s.name.clone(),
                            screen,
                        });
                    }
                }
            }
            if intent == CaptureIntent::PreviewPoints && points.is_empty() {
                return Err("Add or select a valid mouse position to preview.".into());
            }
            if intent == CaptureIntent::ReplaceSelectedPoint {
                let d = u.get_draft();
                if d.uid.is_empty() || !matches!(d.kind, 0 | 6..=9) {
                    return Err("Select a mouse point before replacing its position.".into());
                }
                self.pick_target_id = Some(d.uid.to_string());
            } else {
                self.pick_target_id = None;
            }
            t.title.clone()
        };
        self.picking = Some(intent);
        u.set_modal(0);
        if let Some(w) = self.window.upgrade() {
            let _ = w.hide();
        }
        self.host.start_capture(CaptureConfig {
            intent,
            label,
            target_rect,
            selected,
            points,
        });
        Ok(())
    }

    pub(super) fn single_captured(
        &mut self,
        u: &Ui,
        intent: CaptureIntent,
        x: i32,
        y: i32,
    ) -> AppResult<()> {
        let t = self
            .target
            .as_ref()
            .ok_or("Select a target before capturing a position.")?;
        t.validate(false)?;
        let d = u.get_draft();
        let mode = if d.uid.is_empty() || d.coord == 3 {
            Coordinates::Client
        } else {
            coords(d.coord)
        };
        let p = t.from_screen(x, y, mode)?;
        if intent == CaptureIntent::ReplaceSelectedPoint {
            let target_id = self
                .pick_target_id
                .take()
                .unwrap_or_else(|| self.tracks[self.source()].focus.clone());
            self.replace_point_position(u, &target_id, p, mode, x, y)?;
        } else {
            let mut step = new_step(0);
            if let Action::Click { position, .. } = &mut step.action {
                *position = p;
            }
            let (track, list, b) = self.data();
            step.name = format!("Point {}", list.len() + 1);
            track.select("");
            track.insert(list, b, vec![step], false, false)?;
            self.touch();
            self.rows(u);
            self.toast(u, &format!("Added point at ({x}, {y}) • {mode:?}"));
        }
        Ok(())
    }

    fn replace_point_position(
        &mut self,
        u: &Ui,
        target_id: &str,
        p: Position,
        mode: Coordinates,
        x: i32,
        y: i32,
    ) -> AppResult<()> {
        let orig = locate(self.list(), target_id)
            .ok_or("Selected point is no longer available.")?
            .clone();
        let mut updated = orig;
        match &mut updated.action {
            Action::Click { position, .. }
            | Action::Move { position }
            | Action::Button { position, .. }
            | Action::Scroll { position, .. } => {
                *position = p;
            }
            _ => return Err("Select a mouse action before replacing its position.".into()),
        }
        if self.source() != 3 {
            self.tracks[self.source()].select(target_id);
        }
        self.replace(updated)?;
        self.touch();
        self.rows(u);
        self.toast(u, &format!("Updated position ({x}, {y}) • {mode:?}"));
        Ok(())
    }

    pub(super) fn points_committed(
        &mut self,
        u: &Ui,
        _intent: CaptureIntent,
        editor_points: Vec<EditorPoint>,
    ) -> AppResult<()> {
        if self.source() != 0 {
            return Err("Multi point sequence is no longer active.".into());
        }
        let t = self
            .target
            .clone()
            .ok_or("Select a target window before saving points.")?;
        t.validate(false)?;
        let default_hold = self.p().playback.click.min_hold_ms.max(30);
        let (track, list, budget) = self.data();
        track.transact(list, budget, |steps, focus, _| {
            let mut next = Vec::with_capacity(editor_points.len());
            for (idx, ep) in editor_points.iter().enumerate() {
                if let Some(existing_id) = &ep.id
                    && let Some(orig) = steps.iter().find(|s| &s.id == existing_id)
                {
                    let mut updated = orig.clone();
                    let mode = position(&updated.action)
                        .map(|p| {
                            if p.mode == Coordinates::Cursor {
                                Coordinates::Client
                            } else {
                                p.mode
                            }
                        })
                        .unwrap_or(Coordinates::Client);
                    let pos = t.from_screen(ep.screen.0, ep.screen.1, mode)?;
                    if let Action::Click { position, .. }
                    | Action::Move { position }
                    | Action::Button { position, .. }
                    | Action::Scroll { position, .. } = &mut updated.action
                    {
                        *position = pos;
                    }
                    next.push(updated);
                } else {
                    let pos = t.from_screen(ep.screen.0, ep.screen.1, Coordinates::Client)?;
                    let mut step = Step::new(
                        if ep.name.is_empty() {
                            format!("Point {}", idx + 1)
                        } else {
                            ep.name.clone()
                        },
                        Action::Click {
                            position: pos,
                            button: Button::Left,
                            count: 1,
                            hold_ms: default_hold,
                            interval_ms: 80,
                        },
                    );
                    if step.name.is_empty() {
                        step.name = format!("Point {}", idx + 1);
                    }
                    next.push(step);
                }
            }
            let next_focus = if next.iter().any(|s| s.id == focus) {
                focus.to_string()
            } else {
                next.last().map(|s| s.id.clone()).unwrap_or_default()
            };
            *steps = next;
            Ok(next_focus)
        })?;
        self.touch();
        self.rows(u);
        self.toast(
            u,
            &format!("Saved {} click point(s)", self.p().points.len()),
        );
        Ok(())
    }

    /// Global F9 coordinate capture handler.
    pub(super) fn captured(&mut self, u: &Ui, x: i32, y: i32) -> AppResult<()> {
        if self.picking.is_some() {
            return Ok(());
        }
        self.idle()?;
        self.commit(u)?;
        let t = self
            .target
            .as_ref()
            .ok_or("Select a target before capturing a position.")?;
        t.validate(false)?;
        let i = self.source();
        let d = u.get_draft();
        let mode = if d.uid.is_empty() || d.coord == 3 {
            Coordinates::Client
        } else {
            coords(d.coord)
        };
        let p = t.from_screen(x, y, mode)?;
        let should_replace = if i == 0 {
            u.get_f9_replace() && !d.uid.is_empty() && matches!(d.kind, 0 | 6..=9)
        } else {
            true
        };
        if !should_replace {
            let mut step = new_step(0);
            if let Action::Click { position, .. } = &mut step.action {
                *position = p;
            }
            let (track, list, b) = self.data();
            step.name = format!("Point {}", list.len() + 1);
            track.select("");
            track.insert(list, b, vec![step], false, false)?;
            self.touch();
            self.rows(u);
            self.toast(u, &format!("Added point ({x}, {y}) • {mode:?}"));
        } else {
            if d.uid.is_empty() || !matches!(d.kind, 0 | 6..=9) {
                return Err("Select a mouse action before replacing its position.".into());
            }
            let id = d.uid.to_string();
            self.replace_point_position(u, &id, p, mode, x, y)?;
        }
        Ok(())
    }
}
pub(super) fn source_name(i: usize) -> &'static str {
    ["Multi point", "Macro Studio", "Recording", "Single point"][i]
}
pub(super) fn backend(i: i32) -> Backend {
    if i == 1 {
        Backend::Background
    } else {
        Backend::Foreground
    }
}
