//! The active Music Browser, which navigation panels, the address bar and
//! the search field address, and where navigation goes. The workspace places
//! browsers in the dock when the router asks for a new one.
use crate::{
    browse::browser::Browser, browse::collection::ViewPrefs, browse::table::Layouts,
    catalog::Location,
};
use gpui_kit::{component::menu::PopupMenu, *};
use std::path::PathBuf;

/// Where navigation goes: a folder on disk or a library view.
#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
    /// A folder, shown under the Place `root` when one is named.
    Folder {
        path: PathBuf,
        root: Option<PathBuf>,
    },
    FolderPage {
        path: PathBuf,
        page: crate::catalog::Page,
    },
    View(Location),
}
impl Destination {
    /// The same explicit browser actions for every navigation destination.
    pub fn open_items(self, menu: PopupMenu, router: Entity<Router>) -> PopupMenu {
        use gpui_kit::component::menu::PopupMenuItem;
        let beside = router.clone();
        let destination = self.clone();
        self.open_in_new_tab(menu, router)
            .item(PopupMenuItem::new("Open Beside").on_click(move |_, _, cx| {
                beside.update(cx, |_, cx| {
                    cx.emit(RouterEvent::Beside(destination.clone()))
                });
            }))
    }

    pub fn open_in_new_tab(self, menu: PopupMenu, router: Entity<Router>) -> PopupMenu {
        use gpui_kit::component::menu::PopupMenuItem;
        menu.item(
            PopupMenuItem::new("Open in New Tab").on_click(move |_, _, cx| {
                router.update(cx, |_, cx| cx.emit(RouterEvent::Open(self.clone())));
            }),
        )
    }

    pub fn apply(self, browser: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
        match self {
            Self::Folder {
                path,
                root: Some(root),
            } => browser.open_in(path, root, window, cx),
            Self::Folder { path, root: None } => browser.open(path, window, cx),
            Self::FolderPage { path, page } => browser.open_folder_page(path, page, window, cx),
            Self::View(location) => browser.show(location, window, cx),
        }
    }
}

/// What new Music Browsers start with: the column layouts and view settings
/// most recently changed in any browser.
#[derive(Clone)]
pub struct Template {
    pub layouts: Layouts,
    pub prefs: ViewPrefs,
}

#[derive(Clone)]
pub struct SearchVisit {
    pub query: String,
    pub page: Option<usize>,
    pub filter: Option<library_core::store::search::Kind>,
    pub selection: library_core::store::search::Target,
}

pub enum RouterEvent {
    Search(SearchVisit),
    /// Open a destination in a new Music Browser.
    Open(Destination),
    Beside(Destination),
    /// Show the active browser where it sits in the dock.
    Reveal(EntityId),
    /// Keep a release in an Artwork panel.
    ShowArtwork(crate::artwork::viewer::Pin),
    Analysis(Option<([u8; 16], analysis_core::RequestId)>),
}

/// The active Music Browser, which navigation panels, the address bar and
/// the search field address. It is the browser that last had focus.
pub struct Router {
    active: Option<WeakEntity<Browser>>,
    pub template: Template,
}
impl EventEmitter<RouterEvent> for Router {}
impl Router {
    pub fn new(template: Template) -> Self {
        Self {
            active: None,
            template,
        }
    }
    pub fn active(&self) -> Option<Entity<Browser>> {
        self.active.as_ref().and_then(WeakEntity::upgrade)
    }
    pub fn set_active(&mut self, browser: Option<&Entity<Browser>>, cx: &mut Context<Self>) {
        if self.active.as_ref().map(|b| b.entity_id()) == browser.map(|b| b.entity_id()) {
            return;
        }
        if let Some(previous) = self.active() {
            previous.update(cx, |b, cx| b.set_active(false, cx));
        }
        self.active = browser.map(Entity::downgrade);
        if let Some(browser) = browser {
            browser.update(cx, |b, cx| b.set_active(true, cx));
        }
        cx.notify();
    }
    /// Ordinary navigation addresses an existing browser. Only the new-tab
    /// action asks the dock to create an instance.
    pub fn open(
        router: &Entity<Self>,
        destination: Destination,
        new_tab: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !new_tab && let Some(browser) = router.read(cx).active() {
            browser.update(cx, |b, cx| destination.apply(b, window, cx));
            router.update(cx, |_, cx| {
                cx.emit(RouterEvent::Reveal(browser.entity_id()))
            });
        } else {
            router.update(cx, |_, cx| cx.emit(RouterEvent::Open(destination)));
        }
    }
}
