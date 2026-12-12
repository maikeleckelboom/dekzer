//! The listener's manual library order, logical folders and pinned destinations.
use super::{PlaylistId, RootId, Store};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub type FolderId = u64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<FolderId>,
}

/// A catalog-local, non-owning reference to a navigation destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pin {
    Tracks,
    Releases,
    Artwork,
    Artists,
    Favorites,
    RecentlyPlayed,
    Collection(RootId),
    Playlist(PlaylistId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pinned {
    pub target: Pin,
    /// Name when pinned, available even when the target has been removed.
    pub name: String,
}

/// Removing a reference from this arrangement never removes the music.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Arrangement {
    pub collections: Vec<RootId>,
    pub pins: Vec<Pinned>,
    /// Every playlist's place among its siblings. Playlists missing here
    /// follow, in the catalog's order.
    pub order: Vec<PlaylistId>,
    /// Folders, each listed before its later siblings.
    pub folders: Vec<Folder>,
    /// The folder each playlist is in; absent means the top level.
    pub homes: BTreeMap<PlaylistId, FolderId>,
}

/// One row of the arranged playlists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    Folder(FolderId),
    Playlist(PlaylistId),
}

/// Where a dragged or moved entry lands, relative to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Before(Entry),
    After(Entry),
    /// At the end of a folder, or of the top level.
    Into(Option<FolderId>),
}

impl Arrangement {
    pub fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// The folder an entry is in.
    pub fn parent(&self, entry: Entry) -> Option<FolderId> {
        match entry {
            Entry::Folder(id) => self.folder(id).and_then(|f| f.parent),
            Entry::Playlist(id) => self.homes.get(&id).copied(),
        }
        .filter(|id| self.folder(*id).is_some())
    }

    /// Whether `inner` is `outer` or inside it, at any depth.
    pub fn within(&self, inner: FolderId, outer: FolderId) -> bool {
        let mut at = Some(inner);
        let mut steps = 0;
        while let Some(id) = at {
            if id == outer {
                return true;
            }
            at = self.folder(id).and_then(|f| f.parent);
            steps += 1;
            if steps > self.folders.len() {
                return false;
            }
        }
        false
    }

    /// The rows, in order, with their depth. A closed folder hides what it
    /// holds; `playlists` is the catalog's playlists in its own order.
    pub fn rows(
        &self,
        playlists: &[PlaylistId],
        closed: impl Fn(FolderId) -> bool,
    ) -> Vec<(Entry, usize)> {
        let mut ordered = playlists.to_vec();
        order_by(&mut ordered, &self.order, |id| *id);
        let known: HashSet<_> = self.folders.iter().map(|f| f.id).collect();
        let mut children: HashMap<Option<FolderId>, Vec<Entry>> = HashMap::new();
        for folder in &self.folders {
            let parent = folder.parent.filter(|id| known.contains(id));
            children
                .entry(parent)
                .or_default()
                .push(Entry::Folder(folder.id));
        }
        for playlist in ordered {
            let parent = self
                .homes
                .get(&playlist)
                .copied()
                .filter(|id| known.contains(id));
            children
                .entry(parent)
                .or_default()
                .push(Entry::Playlist(playlist));
        }
        let mut rows = Vec::with_capacity(playlists.len() + self.folders.len());
        let mut stack: Vec<_> = children
            .remove(&None)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|e| (e, 0))
            .collect();
        while let Some((entry, depth)) = stack.pop() {
            rows.push((entry, depth));
            if let Entry::Folder(id) = entry
                && !closed(id)
                && let Some(entries) = children.remove(&Some(id))
            {
                stack.extend(entries.into_iter().rev().map(|e| (e, depth + 1)));
            }
        }
        rows
    }

    /// The arrangement with `entry` moved to `place`, or `None` when the
    /// move changes nothing or would put a folder inside itself.
    pub fn placed(&self, entry: Entry, place: Place, playlists: &[PlaylistId]) -> Option<Self> {
        let mut next = self.clone();
        match (entry, place) {
            (Entry::Playlist(id), Place::Into(folder)) => {
                next.set_home(id, folder);
                // Last among its new siblings.
                let mut order = playlists.to_vec();
                order_by(&mut order, &self.order, |id| *id);
                order.retain(|p| *p != id);
                order.push(id);
                next.order = order;
            }
            (
                Entry::Playlist(id),
                Place::Before(Entry::Playlist(to)) | Place::After(Entry::Playlist(to)),
            ) => {
                next.set_home(id, self.parent(Entry::Playlist(to)));
                let after = matches!(place, Place::After(_));
                next.order = move_to(&self.order, playlists.iter().copied(), id, (to, after));
            }
            (Entry::Folder(id), Place::Into(folder)) => {
                if folder.is_some_and(|f| self.within(f, id)) {
                    return None;
                }
                let at = next.folders.iter().position(|f| f.id == id)?;
                let mut moved = next.folders.remove(at);
                moved.parent = folder;
                next.folders.push(moved);
            }
            (
                Entry::Folder(id),
                Place::Before(Entry::Folder(to)) | Place::After(Entry::Folder(to)),
            ) => {
                let parent = self.parent(Entry::Folder(to));
                if id == to || parent.is_some_and(|p| self.within(p, id)) {
                    return None;
                }
                let at = next.folders.iter().position(|f| f.id == id)?;
                let mut moved = next.folders.remove(at);
                moved.parent = parent;
                let target = next.folders.iter().position(|f| f.id == to)?;
                let after = matches!(place, Place::After(_));
                next.folders.insert(target + usize::from(after), moved);
            }
            _ => return None,
        }
        let same = |a: &Self| a.rows(playlists, |_| false) == self.rows(playlists, |_| false);
        (!same(&next)).then_some(next)
    }

    fn set_home(&mut self, id: PlaylistId, folder: Option<FolderId>) {
        match folder {
            Some(folder) => self.homes.insert(id, folder),
            None => self.homes.remove(&id),
        };
    }

    /// A new, empty folder at the end of `parent`.
    pub fn with_folder(&self, name: String, parent: Option<FolderId>) -> (Self, FolderId) {
        let id = loop {
            let id = fastrand::u64(1..=i64::MAX as u64);
            if self.folder(id).is_none() {
                break id;
            }
        };
        let mut next = self.clone();
        next.folders.push(Folder { id, name, parent });
        (next, id)
    }

    pub fn renamed(&self, id: FolderId, name: String) -> Option<Self> {
        let name = name.trim();
        if name.is_empty() || self.folder(id)?.name == name {
            return None;
        }
        let mut next = self.clone();
        next.folders.iter_mut().find(|f| f.id == id)?.name = name.to_owned();
        Some(next)
    }

    /// Without folder `id`; what it held moves to its parent, in its place.
    pub fn without_folder(&self, id: FolderId) -> Option<Self> {
        let at = self.folders.iter().position(|f| f.id == id)?;
        let parent = self.parent(Entry::Folder(id));
        let mut next = self.clone();
        next.folders.remove(at);
        let (mut inner, mut rest): (Vec<_>, Vec<_>) =
            next.folders.drain(..).partition(|f| f.parent == Some(id));
        for f in &mut inner {
            f.parent = parent;
        }
        // A moved parent can follow its children in the flat storage order.
        // Count its position among the folders that remain after extraction.
        let at = self.folders[..at]
            .iter()
            .filter(|f| f.parent != Some(id))
            .count();
        rest.splice(at..at, inner);
        next.folders = rest;
        next.homes = self
            .homes
            .iter()
            .filter_map(|(playlist, home)| match *home == id {
                true => parent.map(|parent| (*playlist, parent)),
                false => Some((*playlist, *home)),
            })
            .collect();
        Some(next)
    }

    /// Every folder with its depth, for a Move To menu.
    pub fn folder_tree(&self) -> Vec<(FolderId, usize)> {
        self.rows(&[], |_| false)
            .into_iter()
            .filter_map(|(e, depth)| match e {
                Entry::Folder(id) => Some((id, depth)),
                Entry::Playlist(_) => None,
            })
            .collect()
    }

    /// How many playlists a folder holds, at any depth.
    pub fn folder_counts(&self, playlists: &[PlaylistId]) -> HashMap<FolderId, usize> {
        let mut counts = HashMap::new();
        for id in playlists {
            if let Some(home) = self.homes.get(id) {
                *counts.entry(*home).or_default() += 1;
            }
        }
        let parents: HashMap<_, _> = self.folders.iter().map(|f| (f.id, f.parent)).collect();
        for (id, _) in self.folder_tree().into_iter().rev() {
            if let Some(Some(parent)) = parents.get(&id) {
                let held = counts.get(&id).copied().unwrap_or_default();
                *counts.entry(*parent).or_default() += held;
            }
        }
        counts
    }
}

pub fn order_by<T>(rows: &mut [T], order: &[i64], id: impl Fn(&T) -> i64) {
    if order.is_empty() {
        return;
    }
    let ranks: std::collections::HashMap<_, _> = order
        .iter()
        .copied()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    rows.sort_by_key(|r| ranks.get(&id(r)).copied().unwrap_or(usize::MAX));
}
/// Moves `from` to the `to` side of `to`, where `after` says which side,
/// and returns the whole order. The insertion line shows the same edge.
pub fn move_to(
    order: &[i64],
    ids: impl Iterator<Item = i64>,
    from: i64,
    (to, after): (i64, bool),
) -> Vec<i64> {
    let mut ids: Vec<_> = ids.collect();
    order_by(&mut ids, order, |id| *id);
    if from == to {
        return ids;
    }
    if let Some(a) = ids.iter().position(|&id| id == from) {
        let id = ids.remove(a);
        if let Some(b) = ids.iter().position(|&id| id == to) {
            ids.insert(b + usize::from(after), id);
        } else {
            ids.insert(a, id);
        }
    }
    ids
}

impl Store {
    pub fn organization(&self) -> Result<Arrangement> {
        let value: String = self.db.query_row(
            "SELECT arrangement FROM personal_organization WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&value)?)
    }

    /// Compare under the write lock so a stale window cannot erase another edit.
    pub fn replace_organization(&self, before: &Arrangement, after: &Arrangement) -> Result<()> {
        let tx = super::WriteTransaction::begin(&self.db)?;
        let value: String = tx.query_row(
            "SELECT arrangement FROM personal_organization WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            &serde_json::from_str::<Arrangement>(&value)? == before,
            "Library organization changed in another edit."
        );
        tx.execute(
            "UPDATE personal_organization SET arrangement=?1 WHERE id=1",
            [serde_json::to_string(after)?],
        )?;
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::{Arrangement, Entry, Place};

    fn names(a: &Arrangement, playlists: &[i64]) -> Vec<String> {
        a.rows(playlists, |_| false)
            .into_iter()
            .map(|(e, depth)| {
                let indent = "  ".repeat(depth);
                match e {
                    Entry::Folder(id) => format!("{indent}{}", a.folder(id).unwrap().name),
                    Entry::Playlist(id) => format!("{indent}{id}"),
                }
            })
            .collect()
    }

    #[test]
    fn nested_playlist_creation_replays_the_same_home_and_rejects_stale_organization() {
        use super::Store;
        use crate::store::Direction;
        let mut store = Store::memory();
        let initial = store.organization().unwrap();
        let (folders, folder) = initial.with_folder("Warm-up".into(), None);
        store.replace_organization(&initial, &folders).unwrap();
        assert!(store.replace_organization(&initial, &initial).is_err());
        let (playlist, delta) = store
            .capture_playlist(None, |store| {
                let playlist = store.create_playlist("Tonight", &[])?;
                let mut placed = folders.clone();
                placed.homes.insert(playlist, folder);
                store.replace_organization(&folders, &placed)?;
                Ok((playlist, playlist))
            })
            .unwrap();
        let delta = delta.unwrap();
        store.replay(&delta, Direction::Undo, |_| Ok(())).unwrap();
        assert!(store.playlists().unwrap().is_empty());
        assert_eq!(store.organization().unwrap(), folders);
        store.replay(&delta, Direction::Redo, |_| Ok(())).unwrap();
        assert_eq!(store.playlists().unwrap()[0].id, playlist);
        assert_eq!(store.organization().unwrap().homes[&playlist], folder);
    }

    #[test]
    fn undo_of_top_level_creation_refuses_a_later_move_and_rolls_back() {
        use super::Store;
        use crate::store::Direction;
        let mut store = Store::memory();
        let (playlist, delta) = store
            .capture_playlist(None, |store| {
                let id = store.create_playlist("Moved", &[])?;
                Ok((id, id))
            })
            .unwrap();
        let initial = store.organization().unwrap();
        let (mut organized, folder) = initial.with_folder("Later".into(), None);
        organized.homes.insert(playlist, folder);
        store.replace_organization(&initial, &organized).unwrap();
        assert!(
            store
                .replay(&delta.unwrap(), Direction::Undo, |_| Ok(()))
                .is_err()
        );
        assert_eq!(store.playlists().unwrap()[0].id, playlist);
        assert_eq!(store.organization().unwrap(), organized);
    }

    #[test]
    fn folders_hold_playlists_and_folders_in_the_order_given() {
        let playlists = [1, 2, 3];
        let (a, sets) = Arrangement::default().with_folder("Sets".into(), None);
        let (a, warm) = a.with_folder("Warm-up".into(), Some(sets));
        let a = a
            .placed(Entry::Playlist(2), Place::Into(Some(warm)), &playlists)
            .unwrap();
        let a = a
            .placed(Entry::Playlist(3), Place::Into(Some(sets)), &playlists)
            .unwrap();
        assert_eq!(
            names(&a, &playlists),
            ["Sets", "  Warm-up", "    2", "  3", "1"]
        );
        // Placed beside a playlist, a playlist joins that playlist's folder.
        let a = a
            .placed(
                Entry::Playlist(1),
                Place::Before(Entry::Playlist(2)),
                &playlists,
            )
            .unwrap();
        assert_eq!(
            names(&a, &playlists),
            ["Sets", "  Warm-up", "    1", "    2", "  3"]
        );
        assert_eq!(a.folder_counts(&playlists)[&sets], 3);
        // A closed folder hides what it holds.
        let rows = a.rows(&playlists, |id| id == warm);
        assert_eq!(rows.len(), 3);
        // A folder never goes inside itself.
        assert!(
            a.placed(Entry::Folder(sets), Place::Into(Some(warm)), &playlists)
                .is_none()
        );
        // Nothing moves, nothing changes.
        assert!(
            a.placed(Entry::Playlist(3), Place::Into(Some(sets)), &playlists)
                .is_none()
        );
    }

    #[test]
    fn promoting_an_earlier_child_keeps_its_parents_position() {
        let (a, early) = Arrangement::default().with_folder("Early".into(), None);
        let (a, parent) = a.with_folder("Parent".into(), None);
        let (a, _) = a.with_folder("Last".into(), None);
        let a = a
            .placed(Entry::Folder(early), Place::Into(Some(parent)), &[])
            .unwrap();
        // Moving the parent after its child in storage must not change its visible order.
        let (a, middle) = a.with_folder("Middle".into(), None);
        let a = a
            .placed(
                Entry::Folder(parent),
                Place::Before(Entry::Folder(middle)),
                &[],
            )
            .unwrap();
        assert_eq!(names(&a, &[]), ["Last", "Parent", "  Early", "Middle"]);
        assert_eq!(
            names(&a.without_folder(parent).unwrap(), &[]),
            ["Last", "Early", "Middle"]
        );
    }

    #[test]
    fn removing_a_folder_keeps_what_it_held_one_level_up() {
        let playlists = [1, 2];
        let (a, outer) = Arrangement::default().with_folder("Outer".into(), None);
        let (a, inner) = a.with_folder("Inner".into(), Some(outer));
        let a = a
            .placed(Entry::Playlist(1), Place::Into(Some(inner)), &playlists)
            .unwrap();
        let a = a
            .placed(Entry::Playlist(2), Place::Into(Some(outer)), &playlists)
            .unwrap();
        let removed = a.without_folder(outer).unwrap();
        assert_eq!(names(&removed, &playlists), ["Inner", "  1", "2"]);
        // A playlist whose folder is gone from the record sits at the top.
        let mut damaged = a.clone();
        damaged.folders.clear();
        assert_eq!(names(&damaged, &playlists), ["1", "2"]);
        assert_eq!(
            a.renamed(inner, "  Peak ".into())
                .unwrap()
                .folder(inner)
                .unwrap()
                .name,
            "Peak"
        );
        assert!(a.renamed(inner, " ".into()).is_none());
    }
}
