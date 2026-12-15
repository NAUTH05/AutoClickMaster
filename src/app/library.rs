use super::*;
impl App {
    pub(super) fn load_fields(&self, u: &Ui) {
        let p = self.p();
        let cfg = &self.catalog.settings;
        u.set_profile_name(p.name.clone().into());
        u.set_profile_id(p.id.clone().into());
        u.set_description(p.description.clone().into());
        u.set_mouse_mode(i32::from(p.mouse_backend == Backend::Background));
        u.set_key_mode(i32::from(p.keyboard_backend == Backend::Background));
        let b = &p.playback;
        u.set_speed(b.speed.to_string().into());
        u.set_repeats(b.repeats.max(1).to_string().into());
        u.set_continuous(b.repeats == 0);
        u.set_delay(duration_text(b.loop_delay_ms).into());
        u.set_countdown(duration_text(b.countdown_ms).into());
        u.set_minimum(duration_text(b.min_interval_ms).into());
        u.set_max_rate(b.max_actions_per_second.to_string().into());
        u.set_restore(b.restore_cursor);
        u.set_pause_input(b.pause_on_input);
        u.set_auto_focus_start(b.focus.auto_focus_on_start);
        u.set_focus_policy(match b.focus.policy {
            FocusPolicy::StopOnFocusLoss => 0,
            FocusPolicy::PauseUntilFocused => 1,
            FocusPolicy::AutoRefocus => 2,
        });
        u.set_focus_stabilize(duration_text(b.focus.stabilize_ms).into());
        u.set_focus_timeout(duration_text(b.focus.timeout_ms).into());
        u.set_focus_attempts(b.focus.max_attempts.to_string().into());
        u.set_focus_cooldown(duration_text(b.focus.cooldown_ms).into());
        u.set_focus_resume(b.focus.resume_on_recover);
        u.set_focus_restore_min(b.focus.restore_minimized);
        u.set_focus_pause_switch(b.focus.pause_on_user_switch);
        u.set_click_tolerance(b.click.position_tolerance_px.to_string().into());
        u.set_click_settle(duration_text(b.click.settle_delay_ms).into());
        u.set_click_min_hold(duration_text(b.click.min_hold_ms).into());
        u.set_click_timeout(duration_text(b.click.position_timeout_ms).into());
        u.set_click_retries(b.click.max_reposition_attempts.to_string().into());
        u.set_click_debug(b.click.debug_logging);
        u.set_keys(strings(&p.hotkeys));
        u.set_conflicts(strings(&self.conflicts));
        u.set_light(cfg.light);
        u.set_close_tray(cfg.close_to_tray);
        u.set_start_hidden(cfg.start_hidden);
        u.set_log_level(cfg.log_level.clone().into());
    }
    pub(super) fn load(&mut self, u: &Ui, open: bool) {
        self.tracks = Default::default();
        self.edit = None;
        self.quick = if self.p().points.is_empty() { 3 } else { 0 };
        self.recent_source = 1;
        self.conflicts.fill(String::new());
        let keys = self.p().hotkeys.clone();
        if self.catalog.settings.hotkeys != keys {
            self.catalog.settings.hotkeys = keys.clone();
        }
        if let Err(e) = self.host.update_hotkeys(keys) {
            u.set_error(e.into())
        }
        self.host.profile(&self.p().name);
        self.load_fields(u);
        let _ = self.mode(u, self.source());
        if !open {
            u.set_page(2)
        }
        self.catalog.active = self.p().id.clone();
        self.target = None;
        self.verdict = None;
        self.match_target(u);
        self.library(u);
    }
    pub(super) fn library(&self, u: &Ui) {
        let q = u.get_search().to_lowercase();
        let sort = u.get_sort();
        let mut list: Vec<_> = self
            .catalog
            .profiles
            .iter()
            .filter(|p| {
                (sort != 2 || p.favorite)
                    && [&p.name, &p.description, &p.target.title, &p.target.process]
                        .iter()
                        .any(|x| x.to_lowercase().contains(&q))
            })
            .collect();
        if sort == 1 {
            list.sort_by_cached_key(|p| p.name.to_lowercase())
        } else {
            list.sort_by_key(|p| std::cmp::Reverse(p.modified))
        }
        u.set_profiles(ModelRc::new(VecModel::from(
            list.into_iter()
                .map(|p| {
                    let age = now().saturating_sub(p.modified);
                    let when = if age < 60 {
                        "just now".into()
                    } else if age < 3600 {
                        format!("{} min ago", age / 60)
                    } else if age < 86400 {
                        format!("{} h ago", age / 3600)
                    } else {
                        format!("{} days ago", age / 86400)
                    };
                    Card {
                        icon: Default::default(),
                        uid: p.id.clone().into(),
                        title: p.name.clone().into(),
                        star: p.favorite,
                        badge: source_name(p.source).into(),
                        detail: if p.description.is_empty() {
                            "No description".into()
                        } else {
                            p.description.clone().into()
                        },
                        meta: format!(
                            "{} {}   •   {}   •   Edited {when}",
                            size(p.steps()),
                            if size(p.steps()) == 1 {
                                "action"
                            } else {
                                "actions"
                            },
                            if p.target.process.is_empty() {
                                "No target"
                            } else {
                                &p.target.process
                            }
                        )
                        .into(),
                    }
                })
                .collect::<Vec<_>>(),
        )));
    }
    pub(super) fn add_profile(&mut self, u: &Ui, mut p: Profile, open: bool) -> AppResult<()> {
        if self.catalog.profiles.len() >= 1000 {
            return Err("The library is full. Export and remove a profile first.".into());
        }
        p.prepare();
        p.validate(&[])?;
        self.active = self.catalog.profiles.len();
        self.catalog.profiles.push(p);
        u.set_search("".into());
        u.set_sort(0);
        self.load(u, open);
        self.touch();
        Ok(())
    }
    pub(super) fn delete(&mut self, u: &Ui) -> AppResult<()> {
        self.catalog.profiles.remove(self.active);
        if self.catalog.profiles.is_empty() {
            self.catalog.profiles.push(Profile::fresh());
        }
        self.active = 0;
        self.load(u, false);
        self.dirty = Some(Instant::now());
        Ok(())
    }
    pub(super) fn profile_action(&mut self, u: &Ui, c: Cmd, id_str: &str) -> AppResult<()> {
        if self.take.is_some() {
            u.set_modal(3);
            return Err("Keep or discard the current take first".into());
        }
        match c {
            Cmd::ImportFile => self.task(|| {
                Event::Import(Box::new(
                    rfd::FileDialog::new()
                        .add_filter("Profile", &["json"])
                        .pick_file()
                        .map(|path| Store::import(&path)),
                ))
            }),
            Cmd::ExportFile => {
                let p = self.p().clone();
                self.task(move || {
                    Event::Export(
                        rfd::FileDialog::new()
                            .set_file_name("profile.json")
                            .save_file()
                            .map(|path| Store::export(&path, &p)),
                    )
                })
            }
            Cmd::Create => self.add_profile(u, Profile::fresh(), false)?,
            Cmd::CloneProfile => {
                let mut p = self.p().clone();
                p.id = id();
                p.name = format!("{} copy", p.name.chars().take(60).collect::<String>());
                p.created = now();
                self.add_profile(u, p, false)?;
            }
            Cmd::DeleteProfile => self.request(
                u,
                c,
                &format!("Delete ‘{}’ and all its actions?", self.p().name),
            ),
            _ => {
                let i = self
                    .catalog
                    .profiles
                    .iter()
                    .position(|p| p.id == id_str)
                    .ok_or("Profile is no longer available")?;
                if c == Cmd::Favorite {
                    let p = &mut self.catalog.profiles[i];
                    p.favorite = !p.favorite;
                    self.library(u);
                } else {
                    self.active = i;
                    self.load(u, c == Cmd::OpenProfile);
                    if c == Cmd::RunProfile {
                        self.start(u, false)?;
                    }
                }
                self.dirty = Some(Instant::now());
            }
        }
        Ok(())
    }
    pub(super) fn cancel_key(&self, u: &Ui) {
        self.host.cancel_capture();
        u.set_capturing(-1);
    }
    pub(super) fn shortcut(&mut self, u: &Ui, i: usize, text: String) -> AppResult<()> {
        let mut keys = self.p().hotkeys.clone();
        keys[i] = text;
        if let Err(e) = validate_hotkeys(&keys) {
            self.conflicts[i] = "Already used".into();
            u.set_conflicts(strings(&self.conflicts));
            return Err(e);
        }
        self.conflicts.fill(String::new());
        self.host.update_hotkeys(keys.clone())?;
        self.pm().hotkeys = keys.clone();
        self.catalog.settings.hotkeys = keys.clone();
        u.set_keys(strings(&keys));
        u.set_conflicts(strings(&self.conflicts));
        self.touch();
        Ok(())
    }
    pub(super) fn placement(&mut self, w: &AppWindow) {
        let p = w.window().position();
        let s = self.full_size.unwrap_or_else(|| w.window().size());
        if s.width >= 700
            && s.height >= 500
            && on_monitor(p.x.saturating_add(40), p.y.saturating_add(40))
        {
            self.catalog.settings.placement = Some((p.x, p.y, s.width, s.height));
        }
    }
}
