//! Session editing history. Owners supply guarded forward and reverse operations.
//! Reserve at user intent so slow worker replies cannot reorder unrelated edits.
use gpui_kit::{App, Global, Window, component::WindowExt as _};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const MAX_ENTRIES: usize = 64;
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Undo,
    Redo,
}
impl Direction {
    pub fn values<'a, T>(self, before: &'a T, after: &'a T) -> (&'a T, &'a T) {
        match self {
            Self::Undo => (after, before),
            Self::Redo => (before, after),
        }
    }
}

type Apply = dyn Fn(Direction, &mut Window, &mut App, Replay);
struct Entry {
    label: &'static str,
    bytes: usize,
    apply: Rc<Apply>,
}
#[derive(Default)]
struct State {
    sequence: u64,
    pending: usize,
    busy: bool,
    closing: bool,
    failed: Option<(Direction, u64)>,
    drained: Option<async_channel::Sender<()>>,
    undo: BTreeMap<u64, Entry>,
    redo: BTreeMap<u64, Entry>,
}
#[derive(Clone, Default)]
struct History(Rc<RefCell<State>>);
impl Global for History {}

/// Dropping a reservation after a failure or no-op preserves both stacks.
pub(crate) struct Intent {
    history: History,
    id: u64,
}
impl Drop for Intent {
    fn drop(&mut self) {
        let mut state = self.history.0.borrow_mut();
        state.pending -= 1;
        state.signal_idle();
    }
}
pub(crate) fn begin(cx: &mut App) -> Intent {
    if !cx.has_global::<History>() {
        cx.set_global(History::default());
    }
    reserve(cx.global::<History>().clone())
}
fn reserve(history: History) -> Intent {
    let mut state = history.0.borrow_mut();
    state.sequence += 1;
    state.pending += 1;
    let id = state.sequence;
    drop(state);
    Intent { history, id }
}
impl Intent {
    /// Resolved queue selections may reach the transport after a later
    /// command. Keep inverses in FIFO submission order for that owner.
    pub fn submitted_after(&mut self, previous: &mut u64) {
        if self.id <= *previous {
            let mut state = self.history.0.borrow_mut();
            state.sequence += 1;
            self.id = state.sequence;
        }
        *previous = self.id;
    }

    pub fn commit(
        self,
        label: &'static str,
        bytes: usize,
        apply: impl Fn(Direction, &mut Window, &mut App, Replay) + 'static,
    ) {
        let mut state = self.history.0.borrow_mut();
        state.failed = None;
        state.redo.clear();
        state.undo.insert(
            self.id,
            Entry {
                label,
                bytes,
                apply: Rc::new(apply),
            },
        );
        state.trim();
    }
}

pub(crate) fn record(
    cx: &mut App,
    label: &'static str,
    apply: impl Fn(Direction, &mut Window, &mut App) -> anyhow::Result<()> + 'static,
) {
    begin(cx).commit(label, 0, move |dir, w, cx, replay| {
        match apply(dir, w, cx) {
            Ok(()) => replay.complete(),
            Err(e) => notify(w, format!("{e:#}"), cx),
        }
    });
}

/// Keep the same failure message visible and available to native assistive technology.
pub(crate) fn notify(
    window: &mut Window,
    message: impl Into<gpui_kit::SharedString>,
    cx: &mut App,
) {
    use gpui_kit::{
        InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
        StatefulInteractiveElement as _, Styled as _, component::notification::Notification, div,
    };
    let message = message.into();
    window.push_notification(
        Notification::new().content(move |_, _, _| {
            div()
                .id("edit-notice")
                .role(Role::Alert)
                .aria_label(message.clone())
                .text_sm()
                .child(message.clone())
                .into_any_element()
        }),
        cx,
    );
}

pub(crate) struct Replay {
    history: History,
    id: u64,
    direction: Direction,
    entry: Option<Entry>,
}
impl Drop for Replay {
    fn drop(&mut self) {
        let mut state = self.history.0.borrow_mut();
        if let Some(entry) = self.entry.take() {
            state.failed = Some((self.direction, self.id));
            match self.direction {
                Direction::Undo => {
                    state.undo.insert(self.id, entry);
                }
                Direction::Redo if state.undo.range(self.id..).next().is_none() => {
                    state.redo.insert(self.id, entry);
                }
                _ => {}
            }
        }
        state.busy = false;
        state.trim();
        state.signal_idle();
    }
}
impl Replay {
    pub fn complete(mut self) {
        let entry = self.entry.take().expect("active history entry");
        let mut state = self.history.0.borrow_mut();
        match self.direction {
            Direction::Undo if state.undo.range(self.id..).next().is_none() => {
                state.redo.insert(self.id, entry);
            }
            Direction::Redo => {
                state.undo.insert(self.id, entry);
            }
            _ => {}
        }
    }
}
impl State {
    fn trim(&mut self) {
        while self.undo.len() + self.redo.len() > MAX_ENTRIES
            || self
                .undo
                .values()
                .chain(self.redo.values())
                .map(|e| e.bytes)
                .sum::<usize>()
                > MAX_BYTES
        {
            if self.undo.pop_first().is_none() {
                self.redo.pop_last();
            }
        }
    }
    fn signal_idle(&mut self) {
        if self.pending == 0
            && !self.busy
            && let Some(tx) = self.drained.take()
        {
            let _ = tx.try_send(());
        }
    }
    fn top(&self, dir: Direction) -> Option<(&u64, &Entry)> {
        if self.pending > 0 || self.busy || self.closing {
            return None;
        }
        match dir {
            Direction::Undo => self.undo.last_key_value(),
            Direction::Redo => self.redo.first_key_value(),
        }
    }
}
/// Quit waits for accepted worker replies before the workspace and transport snapshot.
pub(crate) fn drain(cx: &mut App) -> async_channel::Receiver<()> {
    if !cx.has_global::<History>() {
        cx.set_global(History::default());
    }
    let mut state = cx.global::<History>().0.borrow_mut();
    let (tx, rx) = async_channel::bounded(1);
    state.closing = true;
    state.drained = Some(tx);
    state.signal_idle();
    rx
}
pub(crate) fn resume(cx: &App) {
    if let Some(history) = cx.try_global::<History>() {
        history.0.borrow_mut().closing = false;
    }
}
pub(crate) fn label(dir: Direction, cx: &App) -> Option<&'static str> {
    cx.try_global::<History>()?
        .0
        .borrow()
        .top(dir)
        .map(|(_, e)| e.label)
}
pub(crate) fn failed(cx: &App) -> Option<(Direction, u64)> {
    let state = cx.try_global::<History>()?.0.borrow();
    let (dir, id) = state.failed?;
    (state.top(dir)?.0 == &id).then_some((dir, id))
}
pub(crate) fn skip_failed(failure: (Direction, u64), cx: &App) {
    if failed(cx) != Some(failure) {
        return;
    }
    let mut state = cx.global::<History>().0.borrow_mut();
    let (dir, id) = failure;
    if dir == Direction::Undo {
        state.undo.remove(&id);
    }
    state.redo.clear();
    state.failed = None;
}
pub(crate) fn travel(dir: Direction, w: &mut Window, cx: &mut App) {
    let Some(history) = cx.try_global::<History>().cloned() else {
        return;
    };
    if let Some((apply, replay)) = take(history, dir) {
        apply(dir, w, cx, replay);
    }
}
fn take(history: History, dir: Direction) -> Option<(Rc<Apply>, Replay)> {
    let mut state = history.0.borrow_mut();
    let (&id, entry) = state.top(dir)?;
    let apply = entry.apply.clone();
    let entry = match dir {
        Direction::Undo => state.undo.remove(&id),
        Direction::Redo => state.redo.remove(&id),
    };
    state.failed = None;
    state.busy = true;
    drop(state);
    Some((
        apply,
        Replay {
            history,
            id,
            direction: dir,
            entry,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn commit(intent: Intent, label: &'static str, bytes: usize) {
        intent.commit(label, bytes, |_, _, _, _| unreachable!());
    }
    fn top(h: &History, dir: Direction) -> Option<&'static str> {
        h.0.borrow().top(dir).map(|(_, e)| e.label)
    }
    #[test]
    fn reservations_failures_divergence_and_budget() {
        use Direction::*;
        let h = History::default();
        let slow = reserve(h.clone());
        commit(reserve(h.clone()), "later", 1);
        assert!(top(&h, Undo).is_none());
        commit(slow, "earlier", 1);
        assert_eq!(top(&h, Undo), Some("later"));
        let (_, failed) = take(h.clone(), Undo).unwrap();
        drop(failed);
        assert_eq!(top(&h, Undo), Some("later"));
        take(h.clone(), Undo).unwrap().1.complete();
        drop(reserve(h.clone()));
        assert_eq!(top(&h, Redo), Some("later"));
        take(h.clone(), Redo).unwrap().1.complete();
        let (_, pending) = take(h.clone(), Undo).unwrap();
        commit(reserve(h.clone()), "diverged", 1);
        pending.complete();
        assert_eq!(top(&h, Redo), None);
        assert_eq!(top(&h, Undo), Some("diverged"));
        commit(reserve(h.clone()), "large", MAX_BYTES);
        assert_eq!(h.0.borrow().undo.len(), 1);
        for _ in 0..MAX_ENTRIES + 2 {
            commit(reserve(h.clone()), "small", 1);
        }
        assert_eq!(h.0.borrow().undo.len(), MAX_ENTRIES);
    }
}
