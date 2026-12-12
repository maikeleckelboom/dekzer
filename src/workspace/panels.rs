//! Panel types and panel instances.
//!
//! The workspace distinguishes five things:
//!
//! 1. A **panel kind** ([`PanelKind`]): what kind of view exists. The set is
//!    closed: each kind's [`PanelSpec`] gives its persisted key, title,
//!    instance policy and builder, and every kind is installed in GPUI Kit's
//!    dock registry so a saved layout can rebuild it by key.
//! 2. A **panel instance** ([`Panel`]): one independently configured
//!    occurrence of a type, with a stable [`InstanceId`] that survives
//!    rearranging, saving and restoring.
//! 3. **Dock placement**: where the dock keeps the instance. The dock owns
//!    that tree; nothing here duplicates it.
//! 4. **Panel-local state**: navigation, scroll and view
//!    settings, owned by the instance's [`Content`] and saved with it.
//! 5. **Shared state** ([`Services`]): the catalog, playback and queue, and the
//!    Files tree. Closing or moving a panel never touches it.
//!
//! Adding a panel kind is a new module with a [`PanelSpec`] and a
//! [`PanelContent`] implementation, a [`PanelKind`] variant and a [`Content`]
//! variant. The compiler then names every match that must handle it. The
//! workspace creates, places, closes, saves and restores panels through these
//! closed types; only GPUI Kit's dock sees them as dynamic views.
pub(crate) mod artwork;
pub(crate) mod browser;
pub(crate) mod cue_points;
pub(crate) mod files;
mod instruments;
mod library;
pub(crate) mod listening;
pub(crate) mod preparation;
pub(crate) mod queue;
mod spectrum;
mod waveform;

use crate::{browse::router::Router, catalog::Catalog, playback::player::Player};
use gpui_kit::{
    component::{
        ElementExt,
        dock::{BasePanel, PanelEvent, PanelInfo, PanelState, TabGroup},
        input::{InputEvent, InputState},
        menu::PopupMenu,
        v_flex,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, rc::Rc};

/// A panel instance's identity. Saved with the layout and never reused for
/// another instance while this one exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InstanceId(pub u64);
impl InstanceId {
    /// A new identity none of `taken` uses.
    pub fn fresh(taken: impl Fn(InstanceId) -> bool) -> Self {
        loop {
            let id = Self(fastrand::u64(1..u64::MAX >> 11));
            if !taken(id) {
                return id;
            }
        }
    }
}

/// How many instances of a type the panel picker creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instances {
    /// The picker reveals the open instance instead of adding another.
    Single,
    /// Every pick opens a new, independent instance.
    Multiple,
}

/// What the workspace knows about one panel kind.
pub struct PanelSpec {
    /// The name saved layouts know the type by. Never change it once shipped.
    pub key: &'static str,
    pub title: &'static str,
    pub instances: Instances,
    /// Operating width and height in logical pixels, below the group's tab strip.
    pub minimum_content: fn(&crate::ui::theme::Metrics) -> Size<f32>,
    /// The width its content reads comfortably at, when that is wider than
    /// its operating width. In the center, side docks give way to their own
    /// operating widths before the center narrows below it.
    pub comfortable_width: Option<fn(&crate::ui::theme::Metrics) -> f32>,
    /// Builds an instance from its saved record; a fresh one gets a default
    /// record.
    pub build: fn(&Services, &PanelRecord, &mut Window, &mut App) -> Content,
}
impl PanelSpec {
    /// The width its content reads comfortably at, never less than its
    /// operating width.
    pub fn comfortable_width(&self) -> f32 {
        let floor = self.content_floor().width;
        self.comfortable_width.map_or(floor, |width| {
            (width(crate::ui::theme::metrics()) * crate::ui::theme::size::type_scale().max(1.))
                .max(floor)
        })
    }
    pub fn content_floor(&self) -> Size<f32> {
        let minimum = (self.minimum_content)(crate::ui::theme::metrics());
        size(
            minimum.width * crate::ui::theme::size::type_scale().max(1.),
            minimum.height,
        )
    }
}
/// Every panel kind this build provides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelKind {
    Browser,
    Library,
    Files,
    Queue,
    History,
    Preparation,
    ListeningHistory,
    Statistics,
    Waveform,
    CuePoints,
    Artwork,
    Spectrum,
    Spectrogram,
    StereoField,
}
impl PanelKind {
    /// Every kind, in the order the panel picker lists them.
    pub const ALL: [Self; 14] = [
        Self::Browser,
        Self::Library,
        Self::Files,
        Self::Queue,
        Self::History,
        Self::Preparation,
        Self::ListeningHistory,
        Self::Statistics,
        Self::Waveform,
        Self::CuePoints,
        Self::Artwork,
        Self::Spectrum,
        Self::Spectrogram,
        Self::StereoField,
    ];
    pub fn spec(self) -> &'static PanelSpec {
        match self {
            Self::Browser => &browser::SPEC,
            Self::Library => &library::SPEC,
            Self::Files => &files::SPEC,
            Self::Queue => &queue::QUEUE,
            Self::History => &queue::HISTORY,
            Self::Preparation => &preparation::SPEC,
            Self::ListeningHistory => &listening::HISTORY,
            Self::Statistics => &listening::STATISTICS,
            Self::Waveform => &waveform::SPEC,
            Self::CuePoints => &cue_points::SPEC,
            Self::Artwork => &artwork::SPEC,
            Self::Spectrum => &spectrum::SPEC,
            Self::Spectrogram => &instruments::SPECTROGRAM,
            Self::StereoField => &instruments::STEREO_FIELD,
        }
    }
    /// The name saved layouts know the kind by.
    pub fn key(self) -> &'static str {
        self.spec().key
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// An instance's content. Each variant is one content type; the workspace
/// matches on it where it coordinates a particular kind.
pub enum Content {
    Browser(browser::BrowserPane),
    Library(Entity<library::LibraryPanel>),
    Files(Entity<files::FilesPanel>),
    /// Queue and History.
    Entries(Entity<queue::Entries>),
    Preparation(Entity<preparation::AnalysisPanel>),
    ListeningHistory(Entity<listening::History>),
    Statistics(Entity<listening::Stats>),
    Waveform(Entity<waveform::Waveform>),
    CuePoints(Entity<cue_points::CuePoints>),
    Artwork(Entity<artwork::ArtworkPanel>),
    Spectrum(Entity<spectrum::Spectrum>),
    /// Spectrogram and Stereo Field.
    Instrument(Entity<instruments::Instrument>),
}

/// Applies `$body` to the content whatever its variant.
macro_rules! each {
    ($content:expr, $c:ident => $body:expr) => {
        match $content {
            Content::Browser($c) => $body,
            Content::Library($c) => $body,
            Content::Files($c) => $body,
            Content::Entries($c) => $body,
            Content::Preparation($c) => $body,
            Content::ListeningHistory($c) => $body,
            Content::Statistics($c) => $body,
            Content::Waveform($c) => $body,
            Content::CuePoints($c) => $body,
            Content::Artwork($c) => $body,
            Content::Spectrum($c) => $body,
            Content::Instrument($c) => $body,
        }
    };
}

/// Each method is the content's [`PanelContent`] method.
impl Content {
    pub fn view(&self) -> AnyView {
        each!(self, c => c.view())
    }
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        each!(self, c => c.focus_handle(cx))
    }
    pub fn title(&self, cx: &App) -> SharedString {
        each!(self, c => c.title(cx))
    }
    pub fn short_title(&self, cx: &App) -> Option<SharedString> {
        each!(self, c => c.short_title(cx))
    }
    pub fn save(&self, cx: &App) -> serde_json::Value {
        each!(self, c => c.save(cx))
    }
    pub fn preference(&self, cx: &App) -> Option<serde_json::Value> {
        each!(self, c => c.preference(cx))
    }
    pub fn focused(&self, window: &mut Window, cx: &mut App) {
        each!(self, c => c.focused(window, cx))
    }
    pub fn set_presented(&self, presented: bool, cx: &mut App) {
        each!(self, c => c.set_presented(presented, cx))
    }
    pub fn accepts_folder(&self) -> bool {
        each!(self, c => c.accepts_folder())
    }
    pub fn drop_folder(&self, path: PathBuf, cx: &mut App) {
        each!(self, c => c.drop_folder(path, cx))
    }
    pub fn header(
        &self,
        header: crate::ui::header::HeaderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        each!(self, c => c.header(header, window, cx))
    }
    pub fn tab_actions(&self, cx: &App) -> usize {
        each!(self, c => c.tab_actions(cx))
    }
    pub fn names_itself(&self) -> bool {
        each!(self, c => c.names_itself())
    }
    pub fn watch(&self, cx: &mut Context<Panel>) -> Vec<Subscription> {
        each!(self, c => c.watch(cx))
    }
}

/// What an instance saves in the layout, under its type's key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelRecord {
    pub id: Option<InstanceId>,
    /// A name the listener gave the tab. `None` shows the content's title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The content's own state.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub state: serde_json::Value,
}
impl PanelRecord {
    pub fn read(info: &PanelInfo) -> Self {
        match info {
            PanelInfo::Panel(value) => serde_json::from_value(value.clone()).unwrap_or_default(),
            _ => Self::default(),
        }
    }
    pub fn with_state(state: impl Serialize) -> Self {
        Self {
            state: serde_json::to_value(state).unwrap_or_default(),
            ..Default::default()
        }
    }
    pub fn state<T: serde::de::DeserializeOwned + Default>(&self) -> T {
        serde_json::from_value(self.state.clone()).unwrap_or_default()
    }
    pub fn to_state(&self, key: &str) -> PanelState {
        let mut state = PanelState::new(key);
        state.info = PanelInfo::panel(serde_json::to_value(self).unwrap_or_default());
        state
    }
}

/// What every panel draws and saves. Content holds entities, so the methods
/// take the app rather than a context of their own.
pub trait PanelContent: 'static {
    fn view(&self) -> AnyView;
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    /// The tab label: what the instance shows now.
    fn title(&self, cx: &App) -> SharedString;
    /// What a tab too narrow for its title shows instead, where the panels
    /// beside it already say the rest, such as History beside Queue. Its
    /// accessible name stays the whole title.
    fn short_title(&self, _cx: &App) -> Option<SharedString> {
        None
    }
    fn save(&self, _cx: &App) -> serde_json::Value {
        serde_json::Value::Null
    }
    /// Settings a new instance of the type starts with after the listener
    /// changed this one's. `None` keeps nothing between instances.
    fn preference(&self, _cx: &App) -> Option<serde_json::Value> {
        None
    }
    /// The listener brought the panel forward: clicked inside it or chose
    /// its tab.
    fn focused(&self, _window: &mut Window, _cx: &mut App) {}
    /// A displayed tab in a visible window can run its presentation work.
    /// Analysis and animations can pause between these edges.
    fn set_presented(&self, _presented: bool, _cx: &mut App) {}
    /// A folder dragged from Files onto this panel's tab.
    fn accepts_folder(&self) -> bool {
        false
    }
    fn drop_folder(&self, _path: PathBuf, _cx: &mut App) {}
    /// The panel's contextual controls: what it shows and how. Its pane
    /// draws them in its header beside the panel's identity, or in a row
    /// below the tab strip while the pane holds several panels.
    ///
    /// The pane keeps the controls out of the window caption. Flexible space
    /// made with [`crate::ui::header::HeaderContext::space`] moves the window when the
    /// header is in the window's top row.
    fn header(
        &self,
        _header: crate::ui::header::HeaderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }
    /// Number of compact actions that can live beside a group of tabs.
    fn tab_actions(&self, _cx: &App) -> usize {
        0
    }

    /// The controls name the panel, as the Music Browser's location does, so
    /// a pane holding only this panel shows them in place of its label.
    fn names_itself(&self) -> bool {
        false
    }
    /// Subscriptions that notify the pane when its title or content changes,
    /// so its tab follows even while another tab is displayed.
    fn watch(&self, _cx: &mut Context<Panel>) -> Vec<Subscription> {
        Vec::new()
    }
}

/// What a pane asks of the workspace that owns the dock.
pub enum PanelRequest {
    /// Something saved with the instance changed.
    Changed,
    Close,
    /// Open the same content in a new instance.
    Duplicate,
    /// The listener began working in this panel: it took focus or a press.
    Activated,
}

/// One panel instance in the dock.
pub struct Panel {
    pub kind: PanelKind,
    pub id: InstanceId,
    pub name: Option<String>,
    presented: bool,
    pub content: Rc<Content>,
    reveal_scroll: Option<ScrollHandle>,
    /// The tab group holding the pane, as the dock last reported it.
    pub group: Option<WeakEntity<TabGroup>>,
    /// The tab's name field while the listener renames it.
    pub renaming: Option<Entity<InputState>>,
    pub tab_focus: FocusHandle,
    pub controls_focus: FocusHandle,
    focus: FocusHandle,
    /// The panel the listener is working in. Its tab says so.
    active: bool,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<PanelEvent> for Panel {}
impl EventEmitter<PanelRequest> for Panel {}

impl Panel {
    pub fn new(
        kind: PanelKind,
        id: InstanceId,
        record: &PanelRecord,
        services: &Services,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let content = Rc::new((kind.spec().build)(services, record, window, cx));
        let focus = cx.focus_handle();
        let mut subscriptions = content.watch(cx);
        let controls_focus = cx.focus_handle();
        let tab_focus = cx.focus_handle();
        for handle in [&focus, &controls_focus, &tab_focus] {
            subscriptions.push(cx.on_focus_in(handle, window, |pane: &mut Self, w, cx| {
                pane.content.focused(w, cx);
                cx.emit(PanelRequest::Activated);
            }));
        }
        Self {
            kind,
            id,
            name: record.name.clone().filter(|n| !n.trim().is_empty()),
            presented: false,
            reveal_scroll: None,
            content,
            group: None,
            renaming: None,
            tab_focus,
            controls_focus,
            focus,
            active: false,
            _subscriptions: subscriptions,
        }
    }
    pub(crate) fn reveal_in(&mut self, scroll: ScrollHandle, cx: &mut Context<Self>) {
        self.reveal_scroll = Some(scroll);
        cx.notify();
    }
    pub fn record(&self, cx: &App) -> PanelRecord {
        PanelRecord {
            id: Some(self.id),
            name: self.name.clone(),
            state: self.content.save(cx),
        }
    }
    /// The tab label: the listener's name for it, or what it shows.
    pub fn label(&self, cx: &App) -> SharedString {
        match &self.name {
            Some(name) => name.clone().into(),
            None => self.content.title(cx),
        }
    }
    /// The label of a tab too narrow for [`Self::label`]. A name the
    /// listener chose is never replaced.
    pub fn short_label(&self, cx: &App) -> Option<SharedString> {
        self.name
            .is_none()
            .then(|| self.content.short_title(cx))
            .flatten()
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.refresh(cx);
        }
    }
    /// Redraws the tab as well as the content: the group draws the tab of a
    /// pane that is not displayed, and is not told otherwise.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(group) = self.group.as_ref().and_then(WeakEntity::upgrade) {
            group.update(cx, |_, cx| cx.notify());
        }
    }
    pub(crate) fn set_presented(&mut self, presented: bool, cx: &mut Context<Self>) {
        if self.presented != presented {
            self.presented = presented;
            self.content.set_presented(presented, cx);
        }
    }
    /// Turns the tab label into a name field.
    pub fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.label(cx).to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        cx.subscribe_in(&input, window, |pane, input, e, window, cx| match e {
            InputEvent::PressEnter { .. } | InputEvent::Blur
                if pane.renaming.as_ref() == Some(input) =>
            {
                let name = input.read(cx).value().trim().to_string();
                pane.renaming = None;
                // A name equal to the content's own title follows the content.
                let name =
                    (!name.is_empty() && name != pane.content.title(cx).as_ref()).then_some(name);
                pane.edit_name(name, cx);
                if matches!(e, InputEvent::PressEnter { .. }) {
                    pane.content.focus_handle(cx).focus(window, cx);
                }
                pane.refresh(cx);
            }
            _ => {}
        })
        .detach();
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        self.renaming = Some(input);
        self.refresh(cx);
    }
    pub fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            self.content.focus_handle(cx).focus(window, cx);
            self.refresh(cx);
        }
    }
    pub fn reset_name(&mut self, cx: &mut Context<Self>) {
        self.edit_name(None, cx);
    }
    fn edit_name(&mut self, after: Option<String>, cx: &mut Context<Self>) {
        if self.name == after {
            return;
        }
        let before = std::mem::replace(&mut self.name, after.clone());
        let pane = cx.weak_entity();
        crate::editing::record(cx, "Rename Tab", move |dir, _, cx| {
            let (expected, target) = dir.values(&before, &after);
            pane.update(cx, |p, cx| {
                anyhow::ensure!(&p.name == expected, "The tab name has changed.");
                p.name = target.clone();
                cx.emit(PanelRequest::Changed);
                p.refresh(cx);
                Ok(())
            })?
        });
        cx.emit(PanelRequest::Changed);
        self.refresh(cx);
    }
    /// Instance operations shared by tab menus.
    pub fn menu(this: &Entity<Self>, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        use gpui_kit::component::menu::PopupMenuItem;
        let pane = this.read(cx);
        let (spec, named) = (pane.kind.spec(), pane.name.is_some());
        // Only instances of a kind that can be opened several times need
        // names of their own. A fixed panel such as Queue keeps its title.
        if spec.instances != Instances::Multiple {
            return menu;
        }
        let (b, c, d) = (this.downgrade(), this.downgrade(), this.downgrade());
        menu.item(
            PopupMenuItem::new("Duplicate Tab").on_click(move |_, _, cx| {
                let _ = b.update(cx, |_, cx| cx.emit(PanelRequest::Duplicate));
            }),
        )
        .item(PopupMenuItem::new("Rename Tab…").on_click(move |_, w, cx| {
            let _ = c.update(cx, |p, cx| p.rename(w, cx));
        }))
        .when(named, |menu| {
            menu.item(
                PopupMenuItem::new("Reset Tab Name").on_click(move |_, _, cx| {
                    let _ = d.update(cx, |p, cx| p.reset_name(cx));
                }),
            )
        })
    }
    /// Closing a browser tab discards that instance. A fixed panel is only
    /// hidden: the workspace menu shows it again where it was.
    pub fn close_item(this: &Entity<Self>, cx: &App) -> gpui_kit::component::menu::PopupMenuItem {
        let spec = this.read(cx).kind.spec();
        let label = match spec.instances {
            Instances::Multiple => "Close Tab".to_string(),
            Instances::Single => format!("Hide {}", spec.title),
        };
        let this = this.downgrade();
        gpui_kit::component::menu::PopupMenuItem::new(label)
            .action(Box::new(crate::workspace::shell::CloseTab))
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |_, cx| cx.emit(PanelRequest::Close));
            })
    }
}

impl Focusable for Panel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.content.focus_handle(cx)
    }
}

impl BasePanel for Panel {
    fn panel_name(&self) -> &'static str {
        self.kind.key()
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.group = Some(group);
    }
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.group = None;
        self.set_presented(false, cx);
    }
    fn dump(&self, cx: &App) -> PanelState {
        self.record(cx).to_state(self.kind.key())
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .when_some(self.reveal_scroll.take(), |pane, scroll| {
                pane.on_prepaint(move |bounds, window, _| {
                    let viewport = scroll.bounds();
                    // Preserve manual scrolling when the selected pane is already visible.
                    let dx = if bounds.size.width > viewport.size.width
                        || bounds.left() < viewport.left()
                    {
                        viewport.left() - bounds.left()
                    } else {
                        (viewport.right() - bounds.right()).min(px(0.))
                    };
                    if dx != px(0.) {
                        let offset = scroll.offset();
                        scroll.set_offset(point(offset.x + dx, offset.y));
                        window.refresh();
                    }
                })
            })
            .track_focus(&self.focus)
            // Seen before the content handles the press, so a click anywhere in
            // the panel makes it the one the workspace addresses.
            .capture_any_mouse_down(cx.listener(|pane, _, w, cx| {
                pane.content.clone().focused(w, cx);
                cx.emit(PanelRequest::Activated);
            }))
            .size_full()
            .relative()
            .overflow_hidden()
            .child(div().flex_1().min_h_0().child(self.content.view()))
    }
}

/// The state every panel shares, whatever its type or placement.
#[derive(Clone)]
pub struct Services {
    /// Presented Stereo Field instances providing the workspace's stereo readouts.
    pub player: Entity<Player>,
    pub(crate) wave_motion: crate::waveform::motion::Motion,
    pub catalog: Entity<Catalog>,
    pub files: Entity<files::Files>,
    pub router: Entity<Router>,
}

#[cfg(test)]
mod tests {
    use super::{InstanceId, PanelKind, PanelRecord};
    use gpui_kit::component::dock::PanelInfo;

    #[test]
    fn every_kind_has_a_distinct_persisted_key() {
        for kind in PanelKind::ALL {
            assert_eq!(PanelKind::from_key(kind.key()), Some(kind));
        }
        assert_eq!(PanelKind::from_key("dekzer.unknown"), None);
    }

    #[test]
    fn records_round_trip_through_the_dock_state() {
        let record = PanelRecord {
            id: Some(InstanceId(42)),
            name: Some("Bass".into()),
            state: serde_json::json!({"zoom": 4}),
        };
        let state = record.to_state("dekzer.browser");
        assert_eq!(state.panel_name, "dekzer.browser");
        assert_eq!(PanelRecord::read(&state.info), record);
    }

    #[test]
    fn a_minimal_record_writes_only_its_identity() {
        let record = PanelRecord {
            id: Some(InstanceId(7)),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            serde_json::json!({"id": 7})
        );
        // Unknown or damaged state falls back to a fresh instance.
        assert_eq!(
            PanelRecord::read(&PanelInfo::panel(serde_json::json!("garbage"))),
            PanelRecord::default()
        );
    }

    #[test]
    fn fresh_identities_avoid_those_taken() {
        let taken = [InstanceId(1), InstanceId(2)];
        for _ in 0..100 {
            let id = InstanceId::fresh(|id| taken.contains(&id));
            assert!(!taken.contains(&id));
            // Kept below 2^53 so the JSON value is exact in any reader.
            assert!(id.0 < 1 << 53);
        }
    }
}
