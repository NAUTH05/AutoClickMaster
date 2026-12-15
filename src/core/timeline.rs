//! ID-based editing. Each timeline owns its selection, expansion and undo history.
use super::action::*;
use std::collections::{HashSet, VecDeque};

pub fn locate<'a>(list: &'a [Step], id: &str) -> Option<&'a Step> {
    for s in list {
        if s.id == id {
            return Some(s);
        }
        if let Action::Repeat { actions, .. } = &s.action
            && let Some(hit) = locate(actions, id)
        {
            return Some(hit);
        }
    }
    None
}
pub fn siblings<'a>(list: &'a mut Vec<Step>, id: &str) -> Option<(&'a mut Vec<Step>, usize)> {
    if let Some(i) = list.iter().position(|s| s.id == id) {
        return Some((list, i));
    }
    for s in list {
        if let Action::Repeat { actions, .. } = &mut s.action
            && let Some(hit) = siblings(actions, id)
        {
            return Some(hit);
        }
    }
    None
}
pub fn rekey(steps: &mut [Step]) {
    for s in steps {
        s.id = id();
        if let Action::Repeat { actions, .. } = &mut s.action {
            rekey(actions)
        }
    }
}
pub fn size(steps: &[Step]) -> usize {
    steps.len()
        + steps
            .iter()
            .map(|s| match &s.action {
                Action::Repeat { actions, .. } => size(actions),
                _ => 0,
            })
            .sum::<usize>()
}
#[derive(Default, Clone)]
struct Revision {
    list: Vec<Step>,
    focus: String,
    cost: usize,
}
#[derive(Default)]
pub struct Track {
    pub focus: String,
    pub marked: HashSet<String>,
    pub folded: HashSet<String>,
    undo: VecDeque<Revision>,
    redo: VecDeque<Revision>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Up,
    Down,
    Move(isize),
    Duplicate,
    Delete,
    Toggle,
    Group,
    Ungroup,
    Trim,
    NoMoves,
    NoIdle,
}
impl Track {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn select(&mut self, id: &str) {
        self.focus = id.into();
        self.marked.clear();
    }
    pub fn restore(&mut self, list: &mut Vec<Step>, undo: bool) {
        let (from, to) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(mut rev) = from.pop_back() {
            std::mem::swap(&mut rev.list, list);
            std::mem::swap(&mut rev.focus, &mut self.focus);
            rev.cost = size(&rev.list);
            to.push_back(rev);
            self.marked.clear();
            self.folded.clear();
        }
    }
    pub fn transact(
        &mut self,
        list: &mut Vec<Step>,
        budget: usize,
        change: impl FnOnce(&mut Vec<Step>, &str, &HashSet<String>) -> AppResult<String>,
    ) -> AppResult<()> {
        let mut next = list.clone();
        let id = change(&mut next, &self.focus, &self.marked)?;
        let mut n = 0;
        validate_steps(&next, 0, &mut n, &[])?;
        if n > budget {
            return Err("Profile limit reached. Save the take as a new macro.".into());
        }
        if next == *list {
            return Ok(());
        }
        self.undo.push_back(Revision {
            cost: size(list),
            list: std::mem::replace(list, next),
            focus: self.focus.clone(),
        });
        while self.undo.len() > 40 || self.undo.iter().map(|r| r.cost).sum::<usize>() > 200_000 {
            self.undo.pop_front();
        }
        self.redo.clear();
        self.select(&id);
        Ok(())
    }
    pub fn insert(
        &mut self,
        list: &mut Vec<Step>,
        budget: usize,
        mut items: Vec<Step>,
        before: bool,
        inside: bool,
    ) -> AppResult<()> {
        let id = items.first().ok_or("Nothing to insert")?.id.clone();
        self.folded.remove(&self.focus);
        self.transact(list, budget, move |list, focus, _| {
            if focus.is_empty() {
                list.append(&mut items)
            } else {
                let (v, i) = siblings(list, focus).ok_or("Select a destination first")?;
                if inside {
                    if let Action::Repeat { actions, .. } = &mut v[i].action {
                        actions.append(&mut items)
                    } else {
                        return Err("Select a repeat group first".into());
                    }
                } else {
                    let at = i + usize::from(!before);
                    v.splice(at..at, items);
                }
            }
            Ok(id)
        })
    }
    pub fn copy(&self, list: &mut Vec<Step>) -> AppResult<Vec<Step>> {
        let (v, _) = siblings(list, &self.focus).ok_or("Select an action first")?;
        let items: Vec<_> = v
            .iter()
            .filter(|s| self.marked.contains(&s.id) || s.id == self.focus)
            .cloned()
            .collect();
        if items.len() != self.marked.len() + 1 {
            return Err("Choose actions in the same group".into());
        }
        Ok(items)
    }
    pub fn edit(&mut self, list: &mut Vec<Step>, budget: usize, op: Op) -> AppResult<()> {
        self.transact(list, budget, |list, focus, marked| {
            let (v, i) = siblings(list, focus).ok_or("Select an action first")?;
            let chosen = |s: &Step| s.id == focus || marked.contains(&s.id);
            let mut items: Vec<_> = v.iter().filter(|s| chosen(s)).cloned().collect();
            if items.len() != marked.len() + 1 {
                return Err("Choose actions in the same group".into());
            }
            let first = v.iter().position(chosen).unwrap();
            let last = v.iter().rposition(chosen).unwrap();
            match op {
                Op::Up | Op::Down | Op::Move(_) => {
                    let offset = match op {
                        Op::Move(n) => n,
                        Op::Up => -1,
                        _ => 1,
                    };
                    let at = i.saturating_add_signed(offset).min(v.len() - 1);
                    let s = v.remove(i);
                    v.insert(at, s);
                }
                Op::Duplicate => {
                    rekey(&mut items);
                    let id = items[0].id.clone();
                    v.splice(last + 1..last + 1, items);
                    return Ok(id);
                }
                Op::Delete => {
                    v.retain(|s| !chosen(s));
                    return Ok(v
                        .get(first.min(v.len().saturating_sub(1)))
                        .map(|s| s.id.clone())
                        .unwrap_or_default());
                }
                Op::Toggle => {
                    for s in v.iter_mut().filter(|s| chosen(s)) {
                        s.enabled = !s.enabled
                    }
                }
                Op::Group => {
                    if last - first + 1 != items.len() {
                        return Err("Select consecutive actions to keep the playback order".into());
                    }
                    let group = Step::new(
                        "Repeat group",
                        Action::Repeat {
                            count: 2,
                            interval_ms: 0,
                            actions: items,
                        },
                    );
                    let id = group.id.clone();
                    v.splice(first..=last, [group]);
                    return Ok(id);
                }
                Op::Ungroup => {
                    if let Action::Repeat { actions, .. } = v[i].action.clone() {
                        let id = actions[0].id.clone();
                        v.splice(i..=i, actions);
                        return Ok(id);
                    }
                    return Err("Select a group to ungroup".into());
                }
                Op::Trim => {
                    v.truncate(last + 1);
                    v.drain(..first);
                    v[0].before_ms = 0;
                    v.last_mut().unwrap().after_ms = 0;
                }
                Op::NoMoves => {
                    let mut carry = 0;
                    v.retain_mut(|s| {
                        if matches!(s.action, Action::Move { .. }) {
                            carry += s.before_ms + s.after_ms;
                            false
                        } else {
                            s.before_ms += std::mem::take(&mut carry);
                            true
                        }
                    });
                    if let Some(s) = v.last_mut() {
                        s.after_ms += carry
                    }
                    return Ok(v
                        .get(i.min(v.len().saturating_sub(1)))
                        .map(|s| s.id.clone())
                        .unwrap_or_default());
                }
                Op::NoIdle => {
                    for s in v.iter_mut().filter(|s| chosen(s)) {
                        s.before_ms = 0;
                        s.after_ms = 0;
                        if let Action::Wait { ms } = &mut s.action {
                            *ms = 0
                        }
                    }
                }
            }
            Ok(focus.into())
        })
    }
}
pub fn duration_text(ms: u64) -> String {
    for (unit, factor) in [("h", 3600000), ("min", 60000), ("s", 1000)] {
        if ms >= factor && ms.is_multiple_of(factor) {
            return format!("{} {unit}", ms / factor);
        }
    }
    format!("{ms} ms")
}
pub fn parse_duration(s: &str) -> AppResult<u64> {
    let s = s.trim().to_lowercase();
    let (number, unit) = [("ms", 1.), ("min", 60000.), ("s", 1000.), ("h", 3600000.)]
        .into_iter()
        .find_map(|(u, k)| s.strip_suffix(u).map(|x| (x.trim(), k)))
        .unwrap_or((&s, 1.));
    let ms = number
        .parse::<f64>()
        .map_err(|_| "Enter a duration like 50 ms, 1.5 s, 2 min or 1 h")?
        * unit;
    if !(0.0..=86400000.).contains(&ms) {
        return Err("Duration must be between 0 and 24 hours".into());
    }
    Ok(ms.round() as u64)
}
