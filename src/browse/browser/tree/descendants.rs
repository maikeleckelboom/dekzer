//! Immutable membership of indexed folders under the active filter. Both the
//! catalog scan and page lookups run on a worker. Resident nodes carry one bit.
use super::{Branch, Item, RootId};
use library_core::store::{FolderMatches, Store};

pub(super) struct Descendants {
    pub(super) query: String,
    matches: FolderMatches,
}

impl Descendants {
    pub(super) fn build(
        store: &Store,
        root: Option<RootId>,
        query: String,
    ) -> anyhow::Result<Self> {
        let matches = FolderMatches::build(store, root, &query)?;
        Ok(Self { query, matches })
    }

    pub(super) fn annotate(&self, mut page: Branch) -> anyhow::Result<Branch> {
        let matches = self.matches.reader()?;
        for node in page
            .pages
            .iter_mut()
            .filter_map(|p| p.nodes.as_mut())
            .flatten()
        {
            node.has_matching_descendant = match &node.item {
                Item::Collection { path, .. } | Item::Folder { path, .. } => {
                    matches.contains(path)?
                }
                Item::Disc { disc, .. } => matches.contains(&disc.folder)?,
                Item::Release { release, .. } => {
                    let mut matched = false;
                    for disc in &release.discs {
                        if matches.contains(&disc.folder)? {
                            matched = true;
                            break;
                        }
                    }
                    matched
                }
                Item::Track { .. } => false,
            };
        }
        Ok(page)
    }
}
