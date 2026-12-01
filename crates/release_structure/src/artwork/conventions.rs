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
    pub fn from_rules(rules: Vec<FolderRule>) -> Result<Self, String> {
        if rules.len() > 128 {
            return Err("Too many artwork convention scopes (maximum 128)".into());
        }
        for (index, rule) in rules.iter().enumerate() {
            let folder = rule.folder.display();
            if !rule.folder.is_absolute()
                || rule
                    .folder
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
            {
                return Err(format!(
                    "Artwork convention requires an absolute folder without traversal: {folder}"
                ));
            }
            if rules[..index].iter().any(|other| {
                within(&rule.folder, &other.folder) && within(&other.folder, &rule.folder)
            }) {
                return Err(format!("Duplicate artwork convention scope: {folder}"));
            }
            for (field, names) in [
                ("asset_folders", &rule.asset_folders),
                ("front_stems", &rule.front_stems),
            ] {
                let Some(names) = names else { continue };
                if names.len() > 32 {
                    return Err(format!("{folder}: {field} exceeds 32 names"));
                }
                for name in names {
                    if name.is_empty()
                        || name.len() > 128
                        || name.ends_with([' ', '.'])
                        || name.contains([':', '/', '\\', '\0', '*', '?', '"', '<', '>', '|'])
                        || !matches!(
                            Path::new(name).components().next(),
                            Some(Component::Normal(_))
                        )
                    {
                        return Err(format!("{folder}: invalid {field} name {name:?}"));
                    }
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
            .filter(|r| within(path, &r.folder))
            .filter_map(|r| Some((r.folder.as_path(), select(r)?)))
            .max_by_key(|(p, _)| p.components().count())
        {
            (names.iter().any(|n| same_name(n, name)), Some(origin))
        } else {
            (defaults.iter().any(|n| same_name(n, name)), None)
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

fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || ((!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase())
}

fn within(path: &Path, scope: &Path) -> bool {
    if path.starts_with(scope) {
        return true;
    }
    #[cfg(windows)]
    {
        let mut path = path.components();
        scope.components().all(|wanted| {
            path.next().is_some_and(|part| {
                part == wanted
                    || part
                        .as_os_str()
                        .to_str()
                        .zip(wanted.as_os_str().to_str())
                        .is_some_and(|(a, b)| same_name(a, b))
            })
        })
    }
    #[cfg(not(windows))]
    false
}
