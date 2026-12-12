//! An on-demand, metadata-only inventory of an already recognized local release.
//! Owner numbers are local to this manifest. Persisted edits use catalog identities.
mod conventions;
mod observe;

pub use conventions::{Conventions, FolderRule};
pub use observe::{Budget, cover_inventory, inventory};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    root: PathBuf,
    discs: BTreeMap<u32, PathBuf>,
}
impl Scope {
    /// Each folder contains a sheet or tagged disc. An external CUE source never
    /// contributes a folder. A lone disc only grants access to its own directory.
    pub fn from_discs(
        discs: impl IntoIterator<Item = (u32, PathBuf)>,
    ) -> Result<Self, &'static str> {
        let mut members = BTreeMap::new();
        for (number, folder) in discs {
            if number == 0
                || !folder.is_absolute()
                || folder
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                || members.len() >= 256
                || members.insert(number, folder).is_some()
            {
                return Err("Invalid or duplicate disc folder");
            }
        }
        let first = members.values().next().ok_or("Missing disc folders")?;
        let root = if members.values().all(|p| p == first) {
            first
        } else {
            let parent = first.parent().ok_or("Missing release directory")?;
            if !members.values().all(|p| p.parent() == Some(parent)) {
                return Err("Disc folders do not share one release directory");
            }
            parent
        }
        .to_owned();
        Ok(Self {
            root,
            discs: members,
        })
    }
    /// Admit shared packaging beside a single literal CD or Disc folder only
    /// after the caller establishes exclusive music and authority for this parent.
    pub fn include_exclusive_parent(&mut self, parent: &Path) {
        if self.discs.len() == 1 && single_disc_parent(&self.root) == Some(parent) {
            self.root = parent.to_owned();
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn first_disc(&self) -> u32 {
        *self
            .discs
            .first_key_value()
            .expect("nonempty artwork scope")
            .0
    }
}

pub fn single_disc_parent(folder: &Path) -> Option<&Path> {
    let name = folder.file_name()?.to_str()?;
    ["cd", "disc", "disk"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
        .then(|| folder.parent())
        .flatten()
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    Release,
    Disc(u32),
    Unresolved,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[serde(rename = "front")]
    FrontCover,
    Back,
    DiscLabel,
    DiscReverse,
    Inlay,
    BookletFront,
    BookletBack,
    BookletPage {
        first: u32,
        last: u32,
    },
    BookletDocument,
    Proof,
    Unclassified,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub path: PathBuf,
    /// Directory observation only. The verified image reader measures its own payload.
    pub encoded_length: Option<u64>,
    pub owner: Owner,
    pub role: Role,
    /// Folder that supplied a customized filename rule.
    pub rule_origin: Option<PathBuf>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Issue {
    pub path: PathBuf,
    pub reason: String,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Manifest {
    /// Cover lookups retain at most one potential substitute per owner. A
    /// second image makes the choice ambiguous. No artwork role is inferred.
    #[serde(skip)]
    lone_images: std::collections::HashMap<Owner, Option<PathBuf>>,
    pub assets: Vec<Candidate>,
    pub issues: Vec<Issue>,
    pub entries_visited: usize,
}
impl Manifest {
    pub fn lone_image(&self, owner: &Owner) -> Option<&Path> {
        if !self.issues.is_empty() || owner == &Owner::Unresolved {
            return None;
        }
        self.lone_images.get(owner)?.as_deref()
    }

    /// Auto selection requires complete coverage and an unambiguous owner front.
    pub fn front(&self, owner: &Owner) -> Option<&Candidate> {
        self.role_with(owner, &Role::FrontCover, |a| Some(&a.role))
    }

    /// A disc's own label picture, under the same rules as its front.
    pub fn disc_label(&self, owner: &Owner) -> Option<&Candidate> {
        self.unique(owner, &Role::DiscLabel, |a| Some(&a.role))
    }

    /// The one image of `owner` in the `wanted` role after applying this
    /// owner's verified role corrections, if exactly one.
    pub fn role_with<'a>(
        &'a self,
        owner: &Owner,
        wanted: &Role,
        role: impl Fn(&'a Candidate) -> Option<&'a Role>,
    ) -> Option<&'a Candidate> {
        self.unique(owner, wanted, role)
    }

    /// The one image of `owner` in the `wanted` role, if exactly one.
    fn unique<'a>(
        &'a self,
        owner: &Owner,
        wanted: &Role,
        role: impl Fn(&'a Candidate) -> Option<&'a Role>,
    ) -> Option<&'a Candidate> {
        if !self.issues.is_empty() || owner == &Owner::Unresolved {
            return None;
        }
        let mut fronts = self.assets.iter().filter(|a| {
            &a.owner == owner
                && a.path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ["jpg", "jpeg", "png"]
                            .iter()
                            .any(|e| e.eq_ignore_ascii_case(ext))
                    })
                && role(a) == Some(wanted)
        });
        let first = fronts.next()?;
        fronts.next().is_none().then_some(first)
    }
}

#[cfg(test)]
mod tests;
