use super::*;
use slint::{Model, SharedString};
pub(super) fn strings(values: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        values.iter().map(Into::into).collect::<Vec<_>>(),
    ))
}
pub(super) fn kind(a: &Action) -> i32 {
    match a {
        Action::Click { .. } => 0,
        Action::KeyDown { .. } => 1,
        Action::KeyUp { .. } => 2,
        Action::Tap { .. } => 3,
        Action::Combo { .. } => 4,
        Action::Wait { .. } => 5,
        Action::Move { .. } => 6,
        Action::Button { down: true, .. } => 7,
        Action::Button { down: false, .. } => 8,
        Action::Scroll { .. } => 9,
        Action::Stop => 10,
        Action::Repeat { .. } => 11,
    }
}
pub(super) fn new_step(k: i32) -> Step {
    let position = Position {
        x: 100.,
        y: 150.,
        mode: Coordinates::Client,
    };
    let key = Key::vk(69);
    let (name, action) = match k {
        1 => ("Key down", Action::KeyDown { key }),
        2 => ("Key up", Action::KeyUp { key }),
        3 => ("Press key", Action::Tap { key, hold_ms: 50 }),
        4 => (
            "Combination",
            Action::Combo {
                keys: vec![Key::vk(17), key],
                hold_ms: 50,
            },
        ),
        5 => ("Wait", Action::Wait { ms: 500 }),
        6 => ("Move pointer", Action::Move { position }),
        7 | 8 => (
            if k == 7 { "Button down" } else { "Button up" },
            Action::Button {
                button: Button::Left,
                down: k == 7,
                position,
            },
        ),
        9 => (
            "Scroll",
            Action::Scroll {
                position,
                vertical: 120,
                horizontal: 0,
            },
        ),
        10 => ("Stop", Action::Stop),
        11 => (
            "Repeat group",
            Action::Repeat {
                count: 2,
                interval_ms: 0,
                actions: vec![new_step(5)],
            },
        ),
        _ => (
            "Click",
            Action::Click {
                position,
                button: Button::Left,
                count: 1,
                hold_ms: 50,
                interval_ms: 100,
            },
        ),
    };
    Step::new(name, action)
}
fn keys_text(keys: &[Key]) -> String {
    keys.iter()
        .map(|k| key_name(*k))
        .collect::<Vec<_>>()
        .join("+")
}
pub(super) fn position(a: &Action) -> Option<&Position> {
    match a {
        Action::Move { position }
        | Action::Click { position, .. }
        | Action::Button { position, .. }
        | Action::Scroll { position, .. } => Some(position),
        _ => None,
    }
}
pub(super) fn draft(s: &Step) -> Draft {
    let mut d = Draft {
        uid: s.id.clone().into(),
        kind: kind(&s.action),
        name: s.name.clone().into(),
        active: s.enabled,
        bound: s.target.is_some(),
        before: duration_text(s.before_ms).into(),
        after: duration_text(s.after_ms).into(),
        ..Draft::default()
    };
    if let Some(p) = position(&s.action) {
        d.x = p.x.to_string().into();
        d.y = p.y.to_string().into();
        d.coord = p.mode as i32;
    }
    match &s.action {
        Action::Click {
            button,
            count,
            hold_ms,
            interval_ms,
            ..
        } => {
            d.button = *button as i32;
            d.count = count.to_string().into();
            d.hold = duration_text(*hold_ms).into();
            d.interval = duration_text(*interval_ms).into();
        }
        Action::Button { button, .. } => d.button = *button as i32,
        Action::KeyUp { key } | Action::KeyDown { key } => d.key = key_name(*key).into(),
        Action::Tap { key, hold_ms } => {
            d.key = key_name(*key).into();
            d.hold = duration_text(*hold_ms).into();
        }
        Action::Combo { keys, hold_ms } => {
            d.key = keys_text(keys).into();
            d.hold = duration_text(*hold_ms).into();
        }
        Action::Wait { ms } => d.hold = duration_text(*ms).into(),
        Action::Repeat {
            count, interval_ms, ..
        } => {
            d.count = count.to_string().into();
            d.interval = duration_text(*interval_ms).into();
        }
        Action::Scroll {
            vertical,
            horizontal,
            ..
        } => {
            d.vertical = vertical.to_string().into();
            d.horizontal = horizontal.to_string().into();
        }
        _ => {}
    }
    d
}
pub(super) fn coords(n: i32) -> Coordinates {
    match n {
        1 => Coordinates::Client,
        2 => Coordinates::Normalized,
        3 => Coordinates::Cursor,
        _ => Coordinates::Screen,
    }
}
pub(super) fn commit_draft(d: &Draft, original: &Step, target: Option<&Target>) -> AppResult<Step> {
    if d.uid != original.id || d.kind != kind(&original.action) {
        return Err("Action changed. Select it again.".into());
    }
    let mut s = original.clone();
    s.name = d.name.trim().into();
    if s.name.is_empty() {
        return Err("Enter an action name".into());
    }
    s.before_ms = parse_duration(&d.before)?;
    s.after_ms = parse_duration(&d.after)?;
    if !d.bound {
        s.target = None
    } else if s.target.is_none() {
        s.target = Some(
            target
                .ok_or("Select a window before binding this action")?
                .identity(),
        )
    }
    let pos = || -> AppResult<Position> {
        if d.coord == 3 {
            return Ok(Position {
                mode: Coordinates::Cursor,
                ..Default::default()
            });
        }
        Ok(Position {
            x: d.x.trim().parse().map_err(|_| "Enter a number for X")?,
            y: d.y.trim().parse().map_err(|_| "Enter a number for Y")?,
            mode: coords(d.coord),
        })
    };
    let button = match d.button {
        1 => Button::Right,
        2 => Button::Middle,
        _ => Button::Left,
    };
    let count = || {
        d.count
            .trim()
            .parse::<u32>()
            .map_err(|_| "Enter a whole number for count")
    };
    match &mut s.action {
        Action::Click {
            position,
            button: b,
            count: c,
            hold_ms,
            interval_ms,
        } => {
            *position = pos()?;
            *b = button;
            *c = count()?;
            *hold_ms = parse_duration(&d.hold)?;
            *interval_ms = parse_duration(&d.interval)?;
        }
        Action::Button {
            button: b,
            position,
            ..
        } => {
            *b = button;
            *position = pos()?;
        }
        Action::Move { position } => *position = pos()?,
        Action::Scroll {
            position,
            vertical,
            horizontal,
        } => {
            *position = pos()?;
            *vertical = d
                .vertical
                .parse()
                .map_err(|_| "Enter a vertical scroll amount")?;
            *horizontal = d
                .horizontal
                .parse()
                .map_err(|_| "Enter a horizontal scroll amount")?;
        }
        Action::Wait { ms } => *ms = parse_duration(&d.hold)?,
        Action::Repeat {
            count: c,
            interval_ms,
            ..
        } => {
            *c = count()?;
            *interval_ms = parse_duration(&d.interval)?;
        }
        Action::KeyDown { key } | Action::KeyUp { key } | Action::Tap { key, .. } => {
            if d.key != key_name(*key) {
                *key = parse_key(&d.key)?
            }
            if let Action::Tap { hold_ms, .. } = &mut s.action {
                *hold_ms = parse_duration(&d.hold)?;
            }
        }
        Action::Combo { keys, hold_ms } => {
            if d.key != keys_text(keys) {
                *keys = d.key.split('+').map(parse_key).collect::<AppResult<_>>()?;
            }
            *hold_ms = parse_duration(&d.hold)?;
        }
        Action::Stop => {}
    }
    validate_steps(std::slice::from_ref(&s), 0, &mut 0, &[])?;
    Ok(s)
}
fn point(p: &Position) -> String {
    match p.mode {
        Coordinates::Cursor => "Current cursor".into(),
        Coordinates::Normalized => format!("{:.1}% • {:.1}%", p.x * 100., p.y * 100.),
        _ => format!(
            "{}  X {}  Y {}",
            if p.mode == Coordinates::Screen {
                "Screen"
            } else {
                "Window"
            },
            p.x,
            p.y
        ),
    }
}
fn row(s: &Step, level: i32, marked: bool, folded: bool) -> Row {
    let (glyph, detail, ms) = match &s.action {
        Action::Click {
            position,
            button,
            count,
            hold_ms,
            ..
        } => (
            "",
            format!("{button:?} ×{count}  •  {}", point(position)),
            *hold_ms,
        ),
        Action::Button {
            position,
            button,
            down,
        } => (
            "",
            format!(
                "{button:?} {}  •  {}",
                if *down { "down" } else { "up" },
                point(position)
            ),
            0,
        ),
        Action::Move { position } => ("", point(position), 0),
        Action::Scroll {
            position,
            vertical,
            horizontal,
        } => (
            "",
            format!("{vertical} / {horizontal}  •  {}", point(position)),
            0,
        ),
        Action::KeyUp { key } => ("", format!("Release {}", key_name(*key)), 0),
        Action::KeyDown { key } => ("", format!("Hold {}", key_name(*key)), 0),
        Action::Tap { key, hold_ms } => ("", format!("Press {}", key_name(*key)), *hold_ms),
        Action::Combo { keys, hold_ms } => ("", keys_text(keys), *hold_ms),
        Action::Wait { ms } => ("", "Delay".into(), *ms),
        Action::Repeat {
            actions,
            count,
            interval_ms,
        } => (
            "",
            format!("{} actions  •  {count} times", actions.len()),
            *interval_ms,
        ),
        Action::Stop => ("", "End playback".into(), 0),
    };
    let k = kind(&s.action);
    let mut title = s.name.clone();
    if title == "Recorded" || title == "Press key" {
        title = match k {
            0 => "Click".into(),
            6 => "Move pointer".into(),
            7 => "Button down".into(),
            8 => "Button up".into(),
            9 => "Scroll".into(),
            _ => detail.clone(),
        };
    }
    let detail = if title == detail {
        if k == 3 { "Key tap / hold" } else { "Keyboard" }.into()
    } else {
        detail
    };
    let timing = if s.before_ms + s.after_ms > 0 {
        format!("+{}", duration_text(s.before_ms + s.after_ms))
    } else if let Action::Repeat { count, .. } = &s.action {
        format!("×{count}")
    } else {
        duration_text(ms)
    };
    Row {
        uid: s.id.clone().into(),
        title: title.into(),
        detail: detail.into(),
        timing: timing.into(),
        level,
        active: s.enabled,
        marked,
        folded,
        group: k == 11,
        category: if (1..=4).contains(&k) {
            1
        } else if k == 11 {
            2
        } else {
            0
        },
        glyph: glyph.into(),
    }
}

/// Only format labels for rows requested by ListView. The model holds a read-only
/// snapshot so a Slint layout pass never borrows the controller during a callback.
#[derive(Default)]
pub(super) struct TimelineModel {
    visible: RefCell<Vec<Entry>>,
    notify: slint::ModelNotify,
}
struct Entry {
    step: Step,
    level: i32,
    marked: bool,
    folded: bool,
}
impl Model for TimelineModel {
    type Data = Row;
    fn row_count(&self) -> usize {
        self.visible.borrow().len()
    }
    fn row_data(&self, index: usize) -> Option<Row> {
        let entries = self.visible.borrow();
        let e = entries.get(index)?;
        Some(row(&e.step, e.level, e.marked, e.folded))
    }
    fn model_tracker(&self) -> &dyn slint::ModelTracker {
        &self.notify
    }
}
pub(super) fn update_rows(model: &TimelineModel, list: &[Step], track: &Track) {
    fn flatten<'a>(list: &'a [Step], track: &Track, level: i32, out: &mut Vec<(&'a Step, i32)>) {
        for s in list {
            out.push((s, level));
            if let Action::Repeat { actions, .. } = &s.action
                && !track.folded.contains(&s.id)
            {
                flatten(actions, track, level + 1, out);
            }
        }
    }
    let mut next = Vec::with_capacity(list.len());
    flatten(list, track, 0, &mut next);
    let mut visible = model.visible.borrow_mut();
    let old = visible.len();
    let len = next.len();
    let mut changed = vec![];
    visible.truncate(len);
    for (i, (s, level)) in next.into_iter().enumerate() {
        let marked = track.marked.contains(&s.id);
        let folded = track.folded.contains(&s.id);
        if let Some(e) = visible.get_mut(i) {
            if e.level != level || e.marked != marked || e.folded != folded || e.step != *s {
                if e.step != *s {
                    e.step.clone_from(s);
                }
                e.level = level;
                e.marked = marked;
                e.folded = folded;
                changed.push(i);
            }
        } else {
            visible.push(Entry {
                step: s.clone(),
                level,
                marked,
                folded,
            });
        }
    }
    drop(visible);
    if changed.len() > 256 {
        model.notify.reset();
        return;
    }
    if len < old {
        model.notify.row_removed(len, old - len)
    } else if len > old {
        model.notify.row_added(old, len - old)
    }
    for i in changed {
        model.notify.row_changed(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_and_invalid_drafts_cannot_change_another_row() {
        let a = new_step(0);
        let b = new_step(0);
        let mut d = draft(&a);
        assert!(commit_draft(&d, &b, None).is_err());
        d.x = "bad".into();
        assert!(commit_draft(&d, &a, None).is_err());
        let w = new_step(5);
        let mut d = draft(&w);
        d.x = "bad".into();
        d.hold = "1.5 s".into();
        assert_eq!(
            commit_draft(&d, &w, None).unwrap().action,
            Action::Wait { ms: 1500 }
        );
    }
    #[test]
    fn folded_rows_retain_child_selection_data_after_reopening() {
        let model = TimelineModel::default();
        let mut t = Track::default();
        let steps = [new_step(11), new_step(3)];
        update_rows(&model, &steps, &t);
        let child = model.row_data(1).unwrap();
        assert_eq!(child.level, 1);
        t.folded.insert(steps[0].id.clone());
        update_rows(&model, &steps, &t);
        assert_eq!(model.row_count(), 2);
        assert_eq!(model.row_data(1).unwrap().uid, steps[1].id);
        t.folded.clear();
        update_rows(&model, &steps, &t);
        assert_eq!(model.row_data(1).unwrap().uid, child.uid);
    }
}
