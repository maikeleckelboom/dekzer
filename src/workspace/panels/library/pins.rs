//! Ordered shortcuts shared by every Library presentation in this catalog.
use super::*;

fn target(location: &Location) -> Option<Pin> {
    Some(match location {
        Location::Library(None) => Pin::Tracks,
        Location::Library(Some(id)) => Pin::Collection(*id),
        Location::Playlist(id) => Pin::Playlist(*id),
        Location::Releases => Pin::Releases,
        Location::Artists => Pin::Artists,
        Location::Artwork {
            root: None,
            release: None,
        } => Pin::Artwork,
        Location::Liked => Pin::Favorites,
        Location::RecentlyPlayed => Pin::RecentlyPlayed,
        _ => return None,
    })
}

fn destination(pin: Pin) -> (Location, IconName) {
    match pin {
        Pin::Tracks => (Location::Library(None), IconName::Music),
        Pin::Releases => (Location::Releases, IconName::DiscAlbum),
        Pin::Artists => (Location::Artists, IconName::UserRound),
        Pin::Artwork => (Location::artwork(), IconName::Images),
        Pin::Favorites => (Location::Liked, IconName::Heart),
        Pin::RecentlyPlayed => (Location::RecentlyPlayed, IconName::ClockFading),
        Pin::Collection(id) => (Location::Library(Some(id)), IconName::Folder),
        Pin::Playlist(id) => (Location::Playlist(id), IconName::ListMusic),
    }
}

impl LibraryPanel {
    pub(super) fn pin_item(
        menu: PopupMenu,
        catalog: &Entity<Catalog>,
        location: &Location,
        name: &str,
        cx: &App,
    ) -> PopupMenu {
        let Some(target) = target(location) else {
            return menu;
        };
        let pinned = catalog
            .read(cx)
            .organization
            .pins
            .iter()
            .any(|p| p.target == target);
        let catalog = catalog.clone();
        let name = name.to_owned();
        let label = if pinned { "Unpin" } else { "Pin to Library" };
        menu.item(
            PopupMenuItem::new(label)
                .disabled(!catalog.read(cx).loaded)
                .on_click(move |_, _, cx| {
                    catalog.update(cx, |c, cx| {
                        let mut next = c.organization.clone();
                        if pinned {
                            next.pins.retain(|p| p.target != target);
                        } else if !next.pins.iter().any(|p| p.target == target) {
                            next.pins.push(Pinned {
                                target,
                                name: name.clone(),
                            });
                        }
                        c.edit_organization(next, label, None, cx);
                    });
                }),
        )
    }

    pub(super) fn pinned_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        current: Option<&Location>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pins = self.catalog.read(cx).organization.pins.clone();
        if pins.is_empty() {
            return;
        }
        let m = *materials(cx);
        rows.push(
            div()
                .mt(px(GROUP_GAP))
                .px(px(EDGE))
                .py(px(4.))
                .text_size(px(crate::ui::theme::size::label()))
                .text_color(m.text_faint)
                .font_weight(FontWeight::SEMIBOLD)
                .child("Pinned")
                .into_any_element(),
        );
        for pin in pins {
            let catalog = self.catalog.read(cx);
            let (location, icon) = destination(pin.target);
            let removed = location.unavailable(catalog).is_some();
            let mut offline = false;
            let name = match pin.target {
                Pin::Playlist(id) => catalog.playlist(id).map(|p| p.name.clone()),
                Pin::Collection(id) => catalog.collection(id).map(|c| {
                    offline = !c.online;
                    c.root.name.clone()
                }),
                _ => None,
            }
            .unwrap_or(pin.name);
            let selected = current == Some(&location);
            let state = if removed {
                Some("Removed")
            } else if offline {
                Some("Offline")
            } else {
                None
            };
            let accessible = match state {
                Some(state) => format!("Pinned {name}, {state}"),
                None => format!("Pinned {name}"),
            };
            let key: ElementId = format!("pin-{:?}", pin.target).into();
            let subject = match pin.target {
                Pin::Collection(id) => Some(Subject::Collection(id)),
                Pin::Playlist(id) => Some(Subject::Playlist(id)),
                _ => None,
            };
            let row = if let Some(subject) = subject {
                let tile = if removed || offline {
                    identity::unavailable(ART, cx)
                } else {
                    self.identity(subject, rows.len(), window, cx)
                };
                identity_row(key, tile, name.clone().into(), selected, &m)
            } else {
                nav_row(key, Icon::new(icon), name.clone().into(), selected, &m)
            };
            let row = row.aria_label(accessible).when_some(state, |row, state| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(crate::ui::theme::size::label()))
                        .text_color(m.text_faint)
                        .child(state),
                )
            });
            let row = if removed {
                row
            } else {
                Self::opens(row, &self.router, location.clone())
            };
            let item = Item::Pin(pin.target);
            let row = self.reorderable(row, item, name.clone(), cx);
            let catalog = self.catalog.clone();
            let panel = cx.weak_entity();
            rows.push(
                row.context_menu(move |menu, _, cx| {
                    let menu = Self::pin_item(menu, &catalog, &location, &name, cx);
                    let movable = panel
                        .upgrade()
                        .map(|p| p.read(cx).movable(item, cx))
                        .unwrap_or_default();
                    Self::order_items(menu, panel.clone(), item, movable)
                })
                .into_any_element(),
            );
        }
    }
}
