use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

const FOLDERS: &[&str] = &["artwork", "covers", "scans", "booklet"];
const FRONTS: &[&str] = &["cover", "folder", "front"];

/// Fields inherit independently. An empty list disables a field. Names are exact,
/// case-insensitive local folder names or image filename stems.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderRule {
    pub folder: PathBuf,
    pub asset_folders: Option<Vec<String>>,
    pub front_stems: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Conventions(Vec<FolderRule>);
impl Conventions {
    pub fn from_rules(mut rules: Vec<FolderRule>) -> Result<Self, &'static str> {
        if rules.len() > 128 {
            return Err("Too many artwork convention scopes");
        }
        rules.sort_by(|a, b| a.folder.cmp(&b.folder));
        if rules.windows(2).any(|p| p[0].folder == p[1].folder) {
            return Err("Duplicate artwork convention scope");
        }
        for rule in &rules {
            if !rule.folder.is_absolute()
                || rule
                    .folder
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
            {
                return Err("Artwork convention scope requires an absolute folder");
            }
            for names in [&rule.asset_folders, &rule.front_stems]
                .into_iter()
                .flatten()
            {
                if names.len() > 32
                    || names.iter().any(|s| {
                        s.is_empty()
                            || s.len() > 128
                            || s.ends_with([' ', '.'])
                            || s.contains([':', '/', '\\', '\0', '*', '?', '"', '<', '>', '|'])
                            || !matches!(
                                Path::new(s).components().next(),
                                Some(Component::Normal(_))
                            )
                    })
                {
                    return Err("Invalid artwork convention name");
                }
            }
        }
        Ok(Self(rules))
    }
    fn matches<'a>(
        &'a self,
        path: &Path,
        name: &str,
        select: impl Fn(&FolderRule) -> Option<&Vec<String>>,
        defaults: &[&str],
    ) -> (bool, Option<&'a Path>) {
        if let Some((origin, names)) = self
            .0
            .iter()
            .filter(|r| path.starts_with(&r.folder))
            .filter_map(|r| Some((r.folder.as_path(), select(r)?)))
            .max_by_key(|(p, _)| p.components().count())
        {
            (
                names.iter().any(|n| n.eq_ignore_ascii_case(name)),
                Some(origin),
            )
        } else {
            (defaults.iter().any(|n| n.eq_ignore_ascii_case(name)), None)
        }
    }
    pub(super) fn asset_folder(&self, parent: &Path, name: &str) -> bool {
        self.matches(parent, name, |r| r.asset_folders.as_ref(), FOLDERS)
            .0
    }
    pub(super) fn front(&self, folder: &Path, stem: &str) -> (bool, Option<&Path>) {
        self.matches(folder, stem, |r| r.front_stems.as_ref(), FRONTS)
    }
}
