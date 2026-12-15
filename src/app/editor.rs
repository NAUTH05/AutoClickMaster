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
        };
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
    pub(super) fn pick(&mut self, u: &Ui, kind: i32) -> AppResult<()> {
        let mut points = vec![];
        let label = if kind == 2 {
            "Select window".into()
        } else {
            let t = self
                .target
                .as_ref()
                .ok_or("Select a target window before picking a point.")?;
            t.validate(false)?;
            if kind == 3 {
                let list = if u.get_inspector() && self.source() != 0 {
                    locate(self.list(), &self.tracks[self.source()].focus)
                        .map(std::slice::from_ref)
                        .unwrap_or_default()
                } else {
                    self.list()
                };
                for s in list {
                    if let Some(p) = position(&s.action) {
                        points.push(t.point(p)?.1)
                    }
                }
            }
            if kind == 3 && points.is_empty() {
                return Err("Choose a mouse position to preview".into());
            }
            t.process.clone()
        };
        if kind == 1 && self.source() != 0 {
            return Err("Switch to Multi point first".into());
        }
        self.picking = Some(kind);
        u.set_modal(0);
        if let Some(w) = self.window.upgrade() {
            let _ = w.hide();
        }
        self.host.pick(label, kind as usize, points);
        Ok(())
    }
    pub(super) fn captured(&mut self, u: &Ui, x: i32, y: i32) -> AppResult<()> {
        if self.picking.is_none() {
            self.idle()?;
            self.commit(u)?;
        }
        let t = self
            .target
            .as_ref()
            .ok_or("Select a target before capturing a position.")?;
        t.validate(false)?;
        let i = self.source();
        let mut d = u.get_draft();
        let add = i == 0 && self.picking != Some(0);
        let mode = if d.uid.is_empty() || d.coord == 3 {
            Coordinates::Client
        } else {
            coords(d.coord)
        };
        let p = t.from_screen(x, y, mode)?;
        if add {
            let mut step = new_step(0);
            if let Action::Click { position, .. } = &mut step.action {
                *position = p;
            }
            let (track, list, b) = self.data();
            step.name = format!("Point {}", list.len() + 1);
            track.select("");
            track.insert(list, b, vec![step], false, false)?;
            self.touch();
        } else {
            if d.uid.is_empty() || !matches!(d.kind, 0 | 6..=9) {
                return Err("Select a mouse action before capturing".into());
            }
            d.x = p.x.to_string().into();
            d.y = p.y.to_string().into();
            d.coord = mode as i32;
            u.set_draft(d);
            self.edit = Some(Instant::now());
            self.commit(u)?;
        }
        self.rows(u);
        self.toast(u, &format!("Captured ({x}, {y}) • {mode:?}"));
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
