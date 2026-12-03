//! Cue Points: pads for playing cues and a chronological list for preparing
//! them, over the player's Track or Full CD snapshot. A cue starts on press.
//! Edits open in a sheet below the cues, so every cue stays playable while
//! one is edited.
use super::{
    editor::{Form, action_button, timestamp},
    locator::ink_on,
    *,
};
use crate::{
    panels::{Home, Instances, Pane, PaneContent, PaneEvent, PanelType, header},
    theme::{Materials, materials, size},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ElementExt, Selectable, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    menu::{ContextMenuExt, DropdownMenu},
    v_flex,
};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

pub(crate) static TYPE: PanelType = PanelType {
    key: "dekzer.cue-points",
    title: "Cue Points",
    instances: Instances::Single,
    home: Home::Trailing,
    minimum_content: size(244., 156.),
    build: |services, record, _, cx| {
        Rc::new(cx.new(|cx| CuePoints::new(&services.player, record.state(), cx)))
    },
};

/// A bank is two rows of four pads, as on a performance pad controller.
const BANK_COLUMNS: usize = 4;
const BANK_PADS: usize = 2 * BANK_COLUMNS;
const PAD_HEIGHT: f32 = 50.;
/// A pad narrower than this shows its number and time without its name.
const NARROW_PAD: f32 = 84.;
const NARROW_PAD_HEIGHT: f32 = 44.;
const PAD_GAP: f32 = 6.;
const STATUS_HEIGHT: f32 = 28.;
/// Below this content height an open editor takes the space of the status
/// line and the cues, so its fields stay usable at the dock minimum.
const COMPACT_EDIT_HEIGHT: f32 = 280.;

pub(crate) fn edit_in_panel(
    pane: &Entity<Pane>,
    at: MarkerContext,
    row: ProjectedMarker,
    window: &mut Window,
    cx: &mut App,
) {
    let panel = pane
        .read(cx)
        .content
        .as_any()
        .downcast_ref::<Entity<CuePoints>>()
        .cloned();
    if let Some(panel) = panel {
        panel.update(cx, |p, cx| p.edit(row, at, window, cx));
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    /// Show the chronological list instead of pads.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    list: bool,
}

struct SettingsChanged;
impl EventEmitter<SettingsChanged> for CuePoints {}

struct CuePoints {
    settings: Settings,
    player: Entity<Player>,
    focus: FocusHandle,
    form: Option<Entity<Form>>,
    edit_focus: Rc<crate::disclosure::VirtualFocus<i64>>,
    /// The pad area's width, for what a pad has room to show.
    width: Rc<Cell<f32>>,
    /// The bank of pads in view and the scope it pages through.
    bank: usize,
    bank_scope: Option<(PathBuf, Range<usize>)>,
    /// Set once the view has moved to an accepted create's bank.
    followed_create: bool,
    /// A cue whose bank the next render brings into view.
    reveal: Option<i64>,
    /// The panel's content height, for the compact editor.
    height: Rc<Cell<f32>>,
    /// Redraws the current section when playback reaches the next cue.
    crossing: Option<(u64, Task<()>)>,
}

/// How a cue stands relative to the published snapshot and the transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Ready,
    /// A press is verifying and preparing a cold destination.
    Arming,
    /// An accepted update shows its provisional values.
    Saving,
    Removing,
    /// An accepted create waits for its allocated name and color.
    Adding,
}

/// One cue as the panel shows it.
#[derive(Clone)]
struct Entry {
    /// The published row a press plays and a menu edits.
    row: Option<ProjectedMarker>,
    segment: usize,
    key: u64,
    number: Option<usize>,
    name: SharedString,
    color: Option<u32>,
    /// Program time in nanoseconds.
    time: u64,
    status: Status,
}

impl Entry {
    fn id(&self) -> Option<i64> {
        self.row.as_ref().map(|row| row.marker.id)
    }

    fn playable(&self) -> bool {
        self.row.is_some() && matches!(self.status, Status::Ready | Status::Arming)
    }
}

/// The published cues in `scope` with accepted writes applied provisionally,
/// in program order. `at` maps a segment's source frame to program time.
fn entries<'a>(
    snapshot: &ProgramMarkers,
    scope: &Range<usize>,
    arming: Option<(usize, i64)>,
    pending: impl Iterator<Item = (usize, &'a PendingChange)>,
    at: impl Fn(usize, usize) -> u64,
) -> Vec<Entry> {
    let mut list: Vec<Entry> = row_range(snapshot, scope.clone())
        .map(|i| {
            let row = &snapshot.markers[i];
            Entry {
                row: Some(row.clone()),
                segment: row.segment,
                key: row.marker.id as u64,
                number: Some(cue_number(snapshot, i)),
                name: row.marker.name.clone().into(),
                color: Some(row.marker.color),
                time: row.time,
                status: if arming == Some((row.segment, row.marker.id)) {
                    Status::Arming
                } else {
                    Status::Ready
                },
            }
        })
        .collect();
    let mut created = 0;
    for (segment, change) in pending {
        if !scope.contains(&segment) {
            continue;
        }
        let at = |frame: usize| at(segment, frame);
        fn find(list: &mut [Entry], id: i64) -> Option<&mut Entry> {
            list.iter_mut().find(|e| e.id() == Some(id))
        }
        match change {
            PendingChange::Create { frame } => {
                created += 1;
                list.push(Entry {
                    row: None,
                    segment,
                    key: u64::MAX - created,
                    number: None,
                    name: "Adding…".into(),
                    color: None,
                    time: at(*frame),
                    status: Status::Adding,
                });
            }
            PendingChange::Update {
                id,
                frame,
                name,
                color,
            } => {
                if let Some(entry) = find(&mut list, *id) {
                    entry.name = name.clone().into();
                    entry.color = Some(*color);
                    entry.time = at(*frame);
                    entry.status = Status::Saving;
                }
            }
            PendingChange::Remove { id } => {
                if let Some(entry) = find(&mut list, *id) {
                    entry.status = Status::Removing;
                }
            }
        }
    }
    list.sort_by_key(|e| (e.segment, e.time));
    list
}

fn mix(base: Hsla, ink: Hsla, amount: f32) -> Hsla {
    let (a, b) = (Rgba::from(base), Rgba::from(ink));
    Rgba {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: 1.,
    }
    .into()
}

/// The cue's number on its color, as its flag in the detailed waveform.
fn badge(entry: &Entry, m: &Materials) -> Div {
    let (fill, ink, text) = match (entry.color, entry.number) {
        (Some(color), Some(number)) => (
            Hsla::from(rgb(color)),
            Hsla::from(ink_on(rgb(color))),
            number.to_string(),
        ),
        _ => (m.control_line, m.text_muted, "+".into()),
    };
    h_flex()
        .flex_shrink_0()
        .justify_center()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(4.))
        .rounded(px(3.))
        .bg(fill)
        .text_color(ink)
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(crate::theme::tabular())
        .child(text)
}

fn chapter_label(segment: &crate::timeline::Segment) -> String {
    match segment.track.display_number() {
        Some(n) => format!("{n:02} · {}", segment.track.title),
        None => segment.track.title.clone(),
    }
}

/// Banks page through the cues eight at a time in time order. The last bank
/// always has an empty pad, so a full bank is followed by an empty one.
fn bank_count(pads: usize) -> usize {
    pads / BANK_PADS + 1
}

/// A, B, … Z, AA, AB, …
fn bank_label(bank: usize) -> String {
    let mut n = bank + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    letters.iter().rev().collect()
}

/// Pads show whole seconds. The list, tooltips and editor keep milliseconds.
fn pad_time(nanos: u64) -> String {
    let s = nanos / 1_000_000_000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl CuePoints {
    fn new(player: &Entity<Player>, settings: Settings, cx: &mut Context<Self>) -> Self {
        cx.subscribe(player, |_, _, e, cx| {
            if matches!(
                e,
                PlayerEvent::WaveChanged
                    | PlayerEvent::TrackChanged
                    | PlayerEvent::MarkersChanged
                    | PlayerEvent::CueActivity
                    | PlayerEvent::StateChanged
            ) {
                cx.notify();
            }
        })
        .detach();
        Self {
            settings,
            player: player.clone(),
            focus: cx.focus_handle(),
            form: None,
            edit_focus: Default::default(),
            width: Rc::new(Cell::new(f32::INFINITY)),
            bank: 0,
            bank_scope: None,
            followed_create: false,
            reveal: None,
            height: Rc::new(Cell::new(f32::INFINITY)),
            crossing: None,
        }
    }

    fn edit(
        &mut self,
        row: ProjectedMarker,
        at: MarkerContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !at.current() {
            return;
        }
        if let Some(form) = &self.form {
            if form.read(cx).editing(row.marker.id) {
                form.update(cx, |form, cx| form.focus_name(window, cx));
                return;
            }
            if form.read(cx).writing() {
                self.player.update(cx, |_, cx| {
                    cx.emit(PlayerEvent::Notice(
                        "Wait for the cue point to finish saving.".into(),
                    ))
                });
                return;
            }
        }
        self.reveal = Some(row.marker.id);
        let restore = self.edit_focus.handle(row.marker.id, cx);
        let form = Form::open(&self.player, at, row, window, cx);
        cx.subscribe_in(
            &form,
            window,
            move |p, form, closed: &editor::Closed, w, cx| {
                if p.form.as_ref() != Some(form) {
                    return;
                }
                p.form = None;
                // A save can finish after the listener moves to another panel.
                if p.focus.contains_focused(w, cx) {
                    if closed.removed {
                        p.focus.focus(w, cx);
                    } else {
                        restore.focus(w, cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn set_list(&mut self, list: bool, cx: &mut Context<Self>) {
        if self.settings.list != list {
            self.settings.list = list;
            cx.emit(SettingsChanged);
            cx.notify();
        }
    }

    /// Redraw when playback reaches the next cue, so the current section
    /// follows. `next` is that cue's key and its distance in nanoseconds. A
    /// seek or pause redraws first and replaces or drops the timer.
    fn follow_crossing(&mut self, next: Option<(u64, u64)>, cx: &mut Context<Self>) {
        let Some((target, delay)) = next.filter(|&(_, delay)| delay > 0) else {
            self.crossing = None;
            return;
        };
        if self.crossing.as_ref().is_some_and(|(t, _)| *t == target) {
            return;
        }
        let task = cx.spawn(async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_nanos(delay) + Duration::from_millis(4))
                .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.crossing = None;
                cx.notify();
            });
        });
        self.crossing = Some((target, task));
    }

    fn view_choice(&self, cx: &mut Context<Self>) -> Div {
        let m = *materials(cx);
        let mut choice = h_flex().flex_shrink_0();
        for (list, id, icon, label) in [
            (false, "cue-view-pads", IconName::LayoutGrid, "Pads"),
            (true, "cue-view-list", IconName::List, "List"),
        ] {
            let selected = self.settings.list == list;
            let panel = cx.weak_entity();
            choice = choice.child(action_button(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .w(px(26.))
                    .h(px(24.))
                    .icon(icon)
                    .text_color(if selected { m.text } else { m.text_faint })
                    .selected(selected)
                    .when(selected, |b| b.bg(m.selected))
                    .when(!selected, |b| b.bg(transparent_black()))
                    .tooltip(label)
                    .accessibility_label(format!("Show cue {}", label.to_lowercase())),
                false,
                move |_, cx| {
                    let _ = panel.update(cx, |p, cx| p.set_list(list, cx));
                },
            ));
        }
        choice
    }
}

/// A press plays the cue at once. Enter and Space do the same from the keyboard.
fn on_press(
    player: &WeakEntity<Player>,
    at: &Option<MarkerContext>,
    row: &ProjectedMarker,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let (player, at, row) = (player.clone(), at.clone(), row.clone());
    move |_, cx| {
        if let Some(at) = &at {
            let _ = player.update(cx, |p, cx| p.go_to_marker(at.clone(), &row, cx));
        }
    }
}

/// A shared control action.
type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// A cue control that plays on press rather than on release.
fn pressable(
    button: Button,
    enabled: bool,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let press = Rc::new(press);
    let key = press.clone();
    div()
        .key_context("CuePointControl")
        .on_action(move |_: &editor::ActivateCuePointControl, window, cx| {
            cx.stop_propagation();
            if enabled {
                key(window, cx);
            }
        })
        .child(
            button
                .disabled(!enabled)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if enabled {
                        press(window, cx);
                    }
                }),
        )
}

/// F2 on a focused cue opens its editor, the keyboard path to the pad menu's
/// Edit Cue Point.
fn editable(
    control: Div,
    panel: &WeakEntity<CuePoints>,
    at: &Option<MarkerContext>,
    row: &ProjectedMarker,
) -> Div {
    let (panel, at, row) = (panel.clone(), at.clone(), row.clone());
    control.on_action(move |_: &editor::EditCuePointControl, w, cx| {
        cx.stop_propagation();
        if let Some(at) = &at {
            let _ = panel.update(cx, |p, cx| p.edit(row.clone(), at.clone(), w, cx));
        }
    })
}

struct Shown<'a> {
    m: &'a Materials,
    full: bool,
    program: &'a crate::timeline::Program,
    lit: Option<u64>,
    editing: Option<i64>,
    at: &'a Option<MarkerContext>,
    player: &'a WeakEntity<Player>,
    strong: &'a Entity<Player>,
}

impl Shown<'_> {
    /// Disc time in Full CD, otherwise time from the track start.
    fn elapsed(&self, entry: &Entry) -> u64 {
        if self.full {
            entry.time
        } else {
            entry.time - self.program.segments[entry.segment].time.start
        }
    }

    fn time(&self, entry: &Entry) -> String {
        timestamp(self.elapsed(entry))
    }

    fn description(&self, entry: &Entry) -> String {
        let time = self.time(entry);
        match entry.status {
            Status::Adding => format!("Adding cue point at {time}"),
            Status::Removing => format!("Removing {} · {time}", entry.name),
            Status::Saving => format!("Saving {} · {time}", entry.name),
            _ => format!("{} · {time}", entry.name),
        }
    }

    fn pad(
        &self,
        entry: &Entry,
        focus: Option<FocusHandle>,
        narrow: bool,
        panel: &WeakEntity<CuePoints>,
        cx: &App,
    ) -> AnyElement {
        let m = self.m;
        let tint = entry.color.map_or(m.text_faint, |c| rgb(c).into());
        let lit = self.lit == Some(entry.key);
        let editing = entry.id().is_some() && entry.id() == self.editing;
        let pressed = mix(m.canvas, tint, 0.5);
        let variant = ButtonCustomVariant::new(cx)
            .color(tint)
            .foreground(m.text)
            .hover(mix(m.canvas, tint, 0.34))
            .active(pressed);
        let border = if editing {
            m.text
        } else if lit {
            tint
        } else {
            tint.opacity(0.32)
        };
        let segment = &self.program.segments[entry.segment];
        let time = div()
            .text_size(px(size::LABEL))
            .text_color(m.text_muted)
            .font_features(crate::theme::tabular())
            .child(pad_time(self.elapsed(entry)));
        // A narrow pad keeps its number and time. The name stays in its
        // tooltip, its accessible name and the list.
        let content = if narrow {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .child(badge(entry, m))
                .child(time)
        } else {
            // The name has the whole first line. The number and time share the
            // second, and Full CD adds the chapter that numbers the cue.
            let chapter = self.full.then(|| segment.track.display_number()).flatten();
            v_flex()
                .size_full()
                .min_w_0()
                .justify_between()
                .py(px(6.))
                .px(px(8.))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_size(px(size::TEXT_SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.name.clone()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(6.))
                        .child(badge(entry, m))
                        .child(time)
                        .when_some(chapter, |row, n| {
                            row.child(
                                div()
                                    .ml_auto()
                                    .text_size(px(size::LABEL))
                                    .text_color(m.text_faint)
                                    .font_features(crate::theme::tabular())
                                    .child(format!("{n:02}")),
                            )
                        }),
                )
        };
        let tooltip = if self.full {
            format!("{} · {}", chapter_label(segment), self.description(entry))
        } else {
            self.description(entry)
        };
        let label = match &entry.row {
            Some(row) if entry.playable() => format!("Play {}", row.marker.name),
            _ => self.description(entry),
        };
        let button = Button::new(("cue-pad", entry.key))
            .custom(variant)
            .w_full()
            .h(px(if narrow {
                NARROW_PAD_HEIGHT
            } else {
                PAD_HEIGHT
            }))
            .p_0()
            .rounded(px(size::RADIUS))
            .border_1()
            .border_color(border)
            .when(lit, |b| b.bg(mix(m.canvas, tint, 0.27)))
            .when(entry.status == Status::Arming, |b| b.bg(pressed))
            .when(
                matches!(entry.status, Status::Saving | Status::Adding),
                |b| b.opacity(0.7),
            )
            .when(entry.status == Status::Removing, |b| b.opacity(0.38))
            .when_some(focus, |b, focus| b.track_focus(&focus))
            .accessibility_label(label)
            .tooltip(tooltip)
            .child(content);
        let Some(row) = entry.row.clone().filter(|_| entry.playable()) else {
            return pressable(button, false, |_, _| {}).into_any_element();
        };
        let press = on_press(self.player, self.at, &row);
        let (player, menu_player, menu_row) =
            (self.strong.clone(), self.strong.clone(), row.clone());
        let group = SharedString::from(format!("cue-pad-{}", entry.key));
        // The pad's menu also opens from a button that appears beside the name
        // on hover. It sits over the pad and blocks the press beneath it, so a
        // narrow pad, whose center it would cover, leaves it out.
        let options = div()
            .absolute()
            .top(px(5.))
            .right(px(5.))
            .occlude()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .child(
                Button::new(("cue-pad-options", entry.key))
                    .ghost()
                    .xsmall()
                    .tab_stop(false)
                    .icon(IconName::ChevronDown)
                    .tooltip("Cue options")
                    .accessibility_label(format!("{} options", row.marker.name))
                    .dropdown_menu(move |menu, window, cx| {
                        Player::cue_context_menu(&menu_player, menu, &menu_row, window, cx)
                    }),
            );
        div()
            .relative()
            .group(group)
            .child(
                editable(
                    pressable(button, self.at.is_some(), press),
                    panel,
                    self.at,
                    &row,
                )
                .id(("cue-pad-menu", entry.key))
                .context_menu(move |menu, window, cx| {
                    Player::cue_context_menu(&player, menu, &row, window, cx)
                }),
            )
            .when(!narrow, |pad| pad.child(options))
            .into_any_element()
    }

    /// An unoccupied pad. A press adds a cue at the playhead, where the
    /// listener's hand already is, and the cue takes its place in time order.
    fn empty_pad(&self, index: usize, narrow: bool, add: Option<Action>, cx: &App) -> AnyElement {
        let m = self.m;
        let enabled = add.is_some();
        let variant = ButtonCustomVariant::new(cx)
            .color(m.canvas)
            .foreground(m.text_faint)
            .hover(m.hover)
            .active(m.selected);
        pressable(
            Button::new(("cue-pad-empty", index as u64))
                .custom(variant)
                .w_full()
                .h(px(if narrow {
                    NARROW_PAD_HEIGHT
                } else {
                    PAD_HEIGHT
                }))
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(m.line)
                .icon(IconName::Plus)
                .when(enabled, |b| b.tooltip("Add a cue point at the playhead"))
                .accessibility_label(if enabled {
                    "Add cue at playhead"
                } else {
                    "Empty cue pad"
                }),
            enabled,
            move |w, cx| {
                if let Some(add) = &add {
                    add(w, cx);
                }
            },
        )
        .into_any_element()
    }

    fn row(
        &self,
        entry: &Entry,
        height: f32,
        edit: Option<FocusHandle>,
        panel: &WeakEntity<CuePoints>,
    ) -> AnyElement {
        let m = self.m;
        let lit = self.lit == Some(entry.key);
        let editing = entry.id().is_some() && entry.id() == self.editing;
        let segment = &self.program.segments[entry.segment];
        let content = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.))
            .child(badge(entry, m))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(size::TEXT))
                            .child(entry.name.clone()),
                    )
                    .when(self.full, |v| {
                        v.child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(size::LABEL))
                                .text_color(m.text_muted)
                                .child(segment.track.title.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(size::TEXT_SMALL))
                    .text_color(m.text_muted)
                    .font_features(crate::theme::tabular())
                    .child(self.time(entry)),
            );
        let name = &entry.name;
        let go = Button::new(("go-cue-point", entry.key))
            .ghost()
            .w_full()
            .h(px(height - 2.))
            .selected(lit || editing)
            .when(entry.status == Status::Arming, |b| b.bg(m.selected))
            .when(
                matches!(entry.status, Status::Saving | Status::Adding),
                |b| b.opacity(0.7),
            )
            .when(entry.status == Status::Removing, |b| b.opacity(0.38))
            .accessibility_label(if entry.playable() {
                format!("Go to {name}")
            } else {
                self.description(entry)
            })
            .tooltip(format!(
                "{} · {}",
                segment.track.title,
                self.description(entry)
            ))
            .child(content);
        let go = match entry.row.clone().filter(|_| entry.playable()) {
            Some(row) => editable(
                pressable(go, self.at.is_some(), on_press(self.player, self.at, &row)),
                panel,
                self.at,
                &row,
            ),
            None => pressable(go, false, |_, _| {}),
        };
        let mut line = h_flex()
            .id(("cue-row", entry.key))
            .w_full()
            .h(px(height))
            .px_1()
            .gap_1()
            .border_b_1()
            .border_color(m.line)
            .child(go.flex_1().min_w_0());
        if let Some(row) = entry.row.clone() {
            let (at, panel, edit_row) = (self.at.clone(), panel.clone(), row.clone());
            line = line.child(action_button(
                Button::new(("edit-cue-point", entry.key))
                    .when_some(edit, |b, focus| b.track_focus(&focus))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip(format!("Edit {name}"))
                    .accessibility_label(format!("Edit {name}")),
                at.is_none() || !entry.playable(),
                move |w, cx| {
                    if let Some(at) = &at {
                        let _ =
                            panel.update(cx, |p, cx| p.edit(edit_row.clone(), at.clone(), w, cx));
                    }
                },
            ));
            if entry.playable() {
                let player = self.strong.clone();
                return line
                    .context_menu(move |menu, window, cx| {
                        Player::cue_context_menu(&player, menu, &row, window, cx)
                    })
                    .into_any_element();
            }
        }
        line.into_any_element()
    }
}

impl Render for CuePoints {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        let measured = self.height.clone();
        let panel = cx.weak_entity();
        let root = v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(m.canvas)
            .track_focus(&self.focus)
            .child(
                canvas(
                    move |bounds, window, _| {
                        let height = f32::from(bounds.size.height);
                        let was = measured.replace(height) < COMPACT_EDIT_HEIGHT;
                        if was != (height < COMPACT_EDIT_HEIGHT) {
                            window.on_next_frame(move |_, cx| {
                                let _ = panel.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        let p = self.player.read(cx);
        let note = |message: String| {
            div()
                .px(px(size::INSET))
                .py_2()
                .text_size(px(size::TEXT_SMALL))
                .text_color(m.text_muted)
                .child(message)
        };
        let Some(track) = p.status.track.clone() else {
            self.crossing = None;
            return root.child(note("Play a track to see or add cue points.".into()));
        };
        let full = p.disc_view();
        let scope_label = if full {
            p.overview().map_or("Full CD", |o| o.label)
        } else {
            "Track"
        };
        let scope = p.marker_scope();
        let at = p.marker_context();
        let snapshot = p.program_markers().cloned();
        let here = p.marker_playhead();
        let playable = here.is_some_and(|point| {
            snapshot
                .as_ref()
                .and_then(|s| s.segments.get(point.segment))
                .is_some_and(Option::is_some)
        });
        let player = self.player.downgrade();
        let captured = at.clone();
        let title = if full && !track.album.is_empty() {
            track.album.clone()
        } else if full {
            p.program
                .as_ref()
                .and_then(|program| program.sheet.as_ref()?.0.file_stem()?.to_str())
                .unwrap_or(scope_label)
                .to_owned()
        } else {
            track.title.clone()
        };
        let add_cue: Action = Rc::new(move |_, cx| {
            let _ = player.update(cx, |p, cx| {
                if let Some(at) = captured.as_ref().filter(|at| at.current())
                    && let Some(point) = p.marker_playhead()
                {
                    p.add_cue_point(at.clone(), point, cx);
                }
            });
        });
        let add = pressable(
            Button::new("add-cue-at-playhead")
                .small()
                .icon(IconName::Plus)
                .label("Add cue")
                .tooltip("Add a cue point at the playhead")
                .accessibility_label("Add cue point at playhead"),
            playable && at.is_some(),
            {
                let add_cue = add_cue.clone();
                move |w, cx| add_cue(w, cx)
            },
        );
        let views = self.view_choice(cx);
        let p = self.player.read(cx);
        let root = root.child(
            header::panel_header()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(size::TEXT_SMALL))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(views)
                .child(add),
        );
        let (Some(program), Some(scope), Some(snapshot)) = (p.program.clone(), scope, snapshot)
        else {
            self.crossing = None;
            let message = if p.markers.store.is_none() {
                "Cue point storage unavailable.".into()
            } else {
                p.markers
                    .error
                    .clone()
                    .or_else(|| p.unavailable.clone())
                    .unwrap_or_else(|| "Loading cue points…".into())
            };
            return root.child(note(message));
        };
        let list = entries(
            &snapshot,
            &scope,
            p.arming_cue(),
            p.pending_cues(),
            |segment, frame| program.segments[segment].at(frame),
        );
        let count = list.iter().filter(|e| e.row.is_some()).count();
        // The section playback is in: the last cue at or before the playhead.
        let now = here.map(|point| {
            (
                point.segment,
                program.segments[point.segment].at(point.frame),
            )
        });
        let lit = now.and_then(|now| {
            list.iter()
                .rfind(|e| e.row.is_some() && (e.segment, e.time) <= now)
                .map(|e| e.key)
        });
        let crossing = now
            .filter(|_| p.status.playing)
            .and_then(|(segment, time)| {
                list.iter()
                    .find(|e| e.row.is_some() && (e.segment, e.time) > (segment, time))
                    .filter(|e| e.segment == segment)
                    .map(|e| (e.key, e.time - time))
            });
        let unit = if count == 1 { "cue" } else { "cues" };
        let summary = format!("{scope_label} · {count} {unit}");
        let mut nav = h_flex().flex_shrink_0();
        for (next, label, icon) in [
            (false, "Previous cue", IconName::ChevronLeft),
            (true, "Next cue", IconName::ChevronRight),
        ] {
            let weak = self.player.downgrade();
            let enabled = at.is_some()
                && count > 0
                && (p.status.playing || p.adjacent_marker(scope.clone(), next).is_some());
            nav = nav.child(pressable(
                Button::new(label)
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip(label)
                    .accessibility_label(label),
                enabled,
                move |_, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        if let Some((at, row)) = p.marker_context().zip(
                            p.marker_scope()
                                .and_then(|scope| p.adjacent_marker(scope, next).cloned()),
                        ) {
                            p.go_to_marker(at, &row, cx);
                        }
                    });
                },
            ));
        }
        let compact = self.form.is_some() && self.height.get() < COMPACT_EDIT_HEIGHT;
        let mut root = root.when(!compact, |root| {
            root.child(
                h_flex()
                    .id("cue-scope-summary")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .flex_shrink_0()
                    .pl(px(size::INSET))
                    .pr(px(size::INSET - 6.))
                    .h(px(STATUS_HEIGHT))
                    .justify_between()
                    .text_size(px(size::LABEL))
                    .text_color(m.text_muted)
                    .border_b_1()
                    .border_color(m.line)
                    .child(summary)
                    .child(nav),
            )
        });
        if let Some((_, reason)) = snapshot.unavailable.iter().find(|(i, _)| scope.contains(i)) {
            root = root.child(note(format!("Cue points unavailable · {reason}")));
        }
        let editing = self.form.as_ref().map(|form| form.read(cx).cue());
        let strong = self.player.clone();
        let weak = self.player.downgrade();
        let shown = Shown {
            m: &m,
            full,
            program: &program,
            lit,
            editing,
            at: &at,
            player: &weak,
            strong: &strong,
        };
        let adding = (playable && at.is_some()).then(|| add_cue.clone());
        let hint = if playable {
            "Add a cue at the playhead to mark a moment to return to. Alt-click a waveform to add one where you point."
        } else {
            "This track has no cue points."
        };
        // Banks page through the cues in time order. A new cue's bank comes
        // into view when the cue is accepted, and so does the bank of a cue
        // opened for editing. Otherwise only the listener changes banks, so
        // the pads stay under the hand while playback moves on.
        let banks = bank_count(list.len());
        let bank_scope = (
            program.segments[scope.start].track.source.clone(),
            scope.clone(),
        );
        if self.bank_scope.as_ref() != Some(&bank_scope) {
            self.bank_scope = Some(bank_scope);
            self.bank = lit
                .and_then(|key| list.iter().position(|e| e.key == key))
                .map_or(0, |i| i / BANK_PADS);
        }
        match list.iter().position(|e| e.status == Status::Adding) {
            Some(i) if !self.followed_create => {
                self.bank = i / BANK_PADS;
                self.followed_create = true;
            }
            Some(_) => {}
            None => self.followed_create = false,
        }
        if let Some(i) = self
            .reveal
            .take()
            .and_then(|id| list.iter().position(|e| e.id() == Some(id)))
        {
            self.bank = i / BANK_PADS;
        }
        self.bank = self.bank.min(banks - 1);
        let content = if self.settings.list {
            if list.is_empty() {
                div()
                    .id("cue-points-empty")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(note(hint.into()))
                    .into_any_element()
            } else {
                let panel = cx.weak_entity();
                let height = if full {
                    size::ROW + size::SECTION
                } else {
                    size::ROW + 6.
                };
                let rows: Vec<AnyElement> = list
                    .iter()
                    .map(|entry| {
                        let edit = entry.id().map(|id| self.edit_focus.handle(id, cx));
                        shown.row(entry, height, edit, &panel)
                    })
                    .collect();
                div()
                    .id("cue-point-list")
                    .flex_1()
                    .min_h(px(if editing.is_some() { 0. } else { height }))
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            }
        } else {
            let pad_width =
                (self.width.get() - 2. * size::INSET - (BANK_COLUMNS - 1) as f32 * PAD_GAP)
                    / BANK_COLUMNS as f32;
            let narrow = pad_width < NARROW_PAD;
            let first = self.bank * BANK_PADS;
            let panel = cx.weak_entity();
            let mut pads: Vec<AnyElement> = list
                .iter()
                .skip(first)
                .take(BANK_PADS)
                .map(|entry| {
                    let focus = entry.id().map(|id| self.edit_focus.handle(id, cx));
                    shown.pad(entry, focus, narrow, &panel, cx)
                })
                .collect();
            for index in first + pads.len()..first + BANK_PADS {
                pads.push(shown.empty_pad(index, narrow, adding.clone(), cx));
            }
            let label = bank_label(self.bank);
            let page = |forward: bool| {
                let (id, name, icon) = if forward {
                    ("cue-bank-next", "Next cue bank", IconName::ChevronRight)
                } else {
                    (
                        "cue-bank-previous",
                        "Previous cue bank",
                        IconName::ChevronLeft,
                    )
                };
                let target = if forward {
                    self.bank + 1
                } else {
                    self.bank.wrapping_sub(1)
                };
                let panel = panel.clone();
                action_button(
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip(name)
                        .accessibility_label(name),
                    target >= banks,
                    move |_, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.bank = target;
                            cx.notify();
                        });
                    },
                )
            };
            let paging = h_flex()
                .flex_shrink_0()
                .justify_end()
                .pt(px(PAD_GAP))
                .child(page(false))
                .child(
                    h_flex()
                        .id("cue-bank")
                        .role(Role::Status)
                        .aria_label(format!("Bank {label} of {banks}"))
                        .justify_center()
                        .min_w(px(52.))
                        .text_size(px(size::LABEL))
                        .text_color(m.text_muted)
                        .child(format!("Bank {label}")),
                )
                .child(page(true));
            let measured = self.width.clone();
            div()
                .id("cue-pads")
                .flex_1()
                .min_h(px(if editing.is_some() {
                    0.
                } else {
                    PAD_HEIGHT + 2. * PAD_GAP
                }))
                .overflow_y_scroll()
                .px(px(size::INSET))
                .py(px(PAD_GAP + 2.))
                .on_prepaint(
                    move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                        let width = f32::from(bounds.size.width);
                        if measured.replace(width) != width {
                            let panel = panel.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = panel.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(BANK_COLUMNS as u16)
                        .gap(px(PAD_GAP))
                        .children(pads),
                )
                .child(paging)
                .when(list.is_empty(), |d| {
                    d.child(
                        div()
                            .pt_2()
                            .text_size(px(size::TEXT_SMALL))
                            .text_color(m.text_muted)
                            .child(hint),
                    )
                })
                .into_any_element()
        };
        self.follow_crossing(crossing, cx);
        root.when(!compact, |root| root.child(content)).when_some(
            self.form.clone(),
            |root, form| {
                root.child(
                    div()
                        // The sheet keeps its fields in a short panel. The cues
                        // above take the remaining height.
                        .flex_shrink_1()
                        .min_h_0()
                        .max_h_full()
                        .flex()
                        .flex_col()
                        .border_t_1()
                        .border_color(m.control_line)
                        .bg(m.raised)
                        .child(form),
                )
            },
        )
    }
}

impl PaneContent for Entity<CuePoints> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).settings).unwrap_or_default()
    }
    fn watch(&self, cx: &mut Context<Pane>) -> Vec<Subscription> {
        vec![cx.subscribe(self, |_, _, _: &SettingsChanged, cx| {
            cx.emit(PaneEvent::Changed)
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PendingChange, ProgramMarkers, ProjectedMarker, Settings, Status, bank_count, bank_label,
        entries, pad_time,
    };
    use crate::store::markers::SavedMarker;

    /// Accepted writes show provisionally in place, never as playable cues,
    /// and published numbers stay with their cues until the snapshot changes.
    #[test]
    fn pending_writes_show_in_program_order_without_becoming_playable() {
        let row = |segment, id, frame| ProjectedMarker {
            segment,
            time: frame as u64,
            marker: SavedMarker::fixture(id, frame),
        };
        let snapshot = ProgramMarkers {
            segments: vec![None, None],
            markers: vec![
                row(0, 1, 100),
                row(0, 2, 200),
                row(0, 3, 300),
                row(1, 4, 50),
            ],
            unavailable: Vec::new(),
        };
        let pending = [
            (0, PendingChange::Create { frame: 150 }),
            (
                0,
                PendingChange::Update {
                    id: 1,
                    frame: 250,
                    name: "Drop".into(),
                    color: 0x54c5be,
                },
            ),
            (0, PendingChange::Remove { id: 3 }),
            (1, PendingChange::Create { frame: 10 }),
        ];
        let list = entries(
            &snapshot,
            &(0..1),
            Some((0, 2)),
            pending.iter().map(|(s, c)| (*s, c)),
            |_, frame| frame as u64,
        );
        let shown: Vec<_> = list
            .iter()
            .map(|e| (e.time, e.number, e.name.as_ref(), e.status, e.playable()))
            .collect();
        assert_eq!(
            shown,
            [
                (150, None, "Adding…", Status::Adding, false),
                (200, Some(2), "Cue 2", Status::Arming, true),
                (250, Some(1), "Drop", Status::Saving, false),
                (300, Some(3), "Cue 3", Status::Removing, false),
            ]
        );
        // The other chapter numbers its cues from one.
        let chapter = entries(&snapshot, &(1..2), None, std::iter::empty(), |_, f| {
            f as u64
        });
        assert_eq!(chapter[0].number, Some(1));
    }

    /// Banks hold eight pads and always end with an empty one, as far as the
    /// labels need to go.
    #[test]
    fn banks_page_eight_pads_and_end_with_an_empty_pad() {
        assert_eq!([0, 7, 8, 15, 16, 256].map(bank_count), [1, 1, 2, 2, 3, 33]);
        assert_eq!(
            [0, 1, 25, 26, 27, 32].map(bank_label),
            ["A", "B", "Z", "AA", "AB", "AG"]
        );
        assert_eq!(pad_time(13_999_999_999), "0:13");
        assert_eq!(pad_time(3_725_000_000_000), "1:02:05");
    }

    #[test]
    fn pads_are_the_default_and_the_list_choice_is_saved() {
        let fresh: Settings = serde_json::from_value(serde_json::Value::Null).unwrap_or_default();
        assert!(!fresh.list);
        assert_eq!(serde_json::to_value(fresh).unwrap(), serde_json::json!({}));
        let list = Settings { list: true };
        let saved = serde_json::to_value(list).unwrap();
        assert_eq!(saved, serde_json::json!({ "list": true }));
        assert!(serde_json::from_value::<Settings>(saved).unwrap().list);
    }
}
