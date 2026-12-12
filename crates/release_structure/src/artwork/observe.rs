use super::{Candidate, Conventions, Issue, Manifest, Owner, Role, Scope};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Hard caps apply to directory entries as well as retained candidates.
#[derive(Clone, Copy)]
pub struct Budget {
    pub entries: usize,
    pub folders: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: 16_384,
            folders: 256,
        }
    }
}

/// Read only names and file types. Limits, interrupted scans and inaccessible
/// directories are visible to the caller. No covered source is retired on a partial scan.
pub fn inventory(
    scope: &Scope,
    policy: &Conventions,
    budget: Budget,
    active: impl Fn() -> bool,
) -> Manifest {
    observe(scope, policy, budget, active, None)
}

/// Keep only raster front and disc label suggestions and locations with saved
/// cover or role edits. Traverse the same names so ambiguity and coverage mean the same thing.
pub fn cover_inventory(
    scope: &Scope,
    policy: &Conventions,
    budget: Budget,
    active: impl Fn() -> bool,
    edited: &std::collections::HashSet<&Path>,
) -> Manifest {
    observe(scope, policy, budget, active, Some(edited))
}

fn observe(
    scope: &Scope,
    policy: &Conventions,
    budget: Budget,
    active: impl Fn() -> bool,
    edited: Option<&std::collections::HashSet<&Path>>,
) -> Manifest {
    let mut result = Manifest::default();
    let mut folders = BTreeMap::from([(scope.root.clone(), (Owner::Release, 0usize))]);
    for (&disc, folder) in &scope.discs {
        if folder != &scope.root {
            folders.insert(folder.clone(), (Owner::Disc(disc), 0));
        }
    }
    let mut visited = 0;
    while let Some((folder, (owner, depth))) = folders.pop_first() {
        let local = folder.strip_prefix(&scope.root).expect("validated scope");
        if !active() || visited >= budget.folders.min(1024) {
            result.issue(local, "Inventory interrupted or folder limit reached");
            break;
        }
        visited += 1;
        if !safe_directory(&scope.root, local) {
            result.issue(local, "Folder is unavailable or linked");
            continue;
        }
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                result.issue(local, &error.to_string());
                continue;
            }
        };
        for entry in entries {
            if !active() || result.entries_visited == budget.entries.min(65_536) {
                result.issue(local, "Inventory interrupted or entry limit reached");
                result.sort();
                return result;
            }
            result.entries_visited += 1;
            let (entry, kind) = match entry.and_then(|e| Ok((e.file_type()?, e))) {
                Ok((kind, e)) => (e, kind),
                Err(e) => {
                    result.issue(local, &e.to_string());
                    continue;
                }
            };
            let name = entry.file_name();
            if kind.is_symlink() || name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                let Some(name) = name.to_str() else { continue };
                if policy.asset_folder(&folder, name) {
                    if depth == 4 {
                        result.issue(&local.join(name), "Artwork nesting limit reached");
                    } else if folders.len() + visited >= budget.folders.min(1024) {
                        result.issue(local, "Artwork folder limit reached");
                        result.sort();
                        return result;
                    } else {
                        folders.entry(path).or_insert((owner.clone(), depth + 1));
                    }
                }
            } else if kind.is_file() {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if !["jpg", "jpeg", "png", "pdf", "tiff", "tif"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(ext))
                {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                let relative = local.join(name);
                let (owner, role, rule_origin) =
                    classify(stem, ext, &owner, scope, policy, &folder, depth > 0);
                if let Some(edited) = edited {
                    let raster = ["jpg", "jpeg", "png"]
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(ext));
                    let authored = edited.contains(relative.as_path());
                    if raster {
                        result
                            .lone_images
                            .entry(owner.clone())
                            .and_modify(|path| *path = None)
                            .or_insert_with(|| {
                                (!authored && !matches!(role, Role::Proof | Role::FrontCover))
                                    .then(|| relative.clone())
                            });
                    }
                    if !authored && !(raster && matches!(role, Role::FrontCover | Role::DiscLabel))
                    {
                        continue;
                    }
                }
                result.assets.push(Candidate {
                    path: relative,
                    encoded_length: edited
                        .is_none()
                        .then(|| entry.metadata().ok())
                        .flatten()
                        .map(|m| m.len()),
                    owner,
                    role,
                    rule_origin,
                });
            }
        }
    }
    booklet_covers(&mut result.assets);
    result.sort();
    result
}

/// A word that names paged scans in a folder, such as `Inlay` in
/// `Inlay page 3-4`, names that folder's booklet. Its `front` and `back`
/// are the booklet's covers rather than a tray card's sides.
fn booklet_covers(assets: &mut [Candidate]) {
    let family = |path: &Path| -> Option<(PathBuf, Vec<String>)> {
        let mut words = words(path.file_stem()?.to_str()?);
        let page = words.iter().position(|w| w == "page" || w == "pages")?;
        words.truncate(page);
        (!words.is_empty()).then(|| (path.parent().unwrap_or(Path::new("")).to_owned(), words))
    };
    let families: std::collections::HashSet<_> = assets
        .iter()
        .filter(|a| matches!(a.role, Role::BookletPage { .. }))
        .filter_map(|a| family(&a.path))
        .collect();
    if families.is_empty() {
        return;
    }
    for asset in assets
        .iter_mut()
        .filter(|a| matches!(a.role, Role::Inlay | Role::Unclassified))
    {
        let Some(mut words) = asset.path.file_stem().and_then(|s| s.to_str()).map(words) else {
            continue;
        };
        let role = match words.pop().as_deref() {
            Some("front") => Role::BookletFront,
            Some("back") => Role::BookletBack,
            _ => continue,
        };
        let folder = asset.path.parent().unwrap_or(Path::new("")).to_owned();
        if families.contains(&(folder, words)) {
            asset.role = role;
        }
    }
}

fn words(stem: &str) -> Vec<String> {
    stem.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn safe_directory(root: &Path, relative: &Path) -> bool {
    fn ordinary(path: &Path) -> bool {
        let Ok(meta) = path.symlink_metadata() else {
            return false;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        meta.is_dir() && !meta.is_symlink()
    }
    let mut path = root.to_owned();
    if !ordinary(&path) {
        return false;
    }
    relative.iter().all(|part| {
        path.push(part);
        ordinary(&path)
    })
}

impl Manifest {
    fn issue(&mut self, path: &Path, reason: &str) {
        self.issues.push(Issue {
            path: path.into(),
            reason: reason.to_owned(),
        });
    }
    fn sort(&mut self) {
        self.assets.sort_by(|a, b| {
            let rank = |r: &Role| match r {
                Role::BookletFront => (1, 0, 0),
                Role::BookletPage { first, last } => (2, *first, *last),
                Role::BookletBack => (3, 0, 0),
                _ => (0, 0, 0),
            };
            rank(&a.role)
                .cmp(&rank(&b.role))
                .then_with(|| natural(&a.path.to_string_lossy(), &b.path.to_string_lossy()))
                .then_with(|| a.path.cmp(&b.path))
        });
        self.issues
            .sort_by(|a, b| (&a.path, &a.reason).cmp(&(&b.path, &b.reason)));
    }
}

fn natural(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left.as_bytes(), right.as_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
            let (n, m) = (digits(a), digits(b));
            let (ad, bd) = (&a[..n], &b[..m]);
            let (ad, bd) = (
                &ad[ad.iter().take_while(|&&d| d == b'0').count()..],
                &bd[bd.iter().take_while(|&&d| d == b'0').count()..],
            );
            let ord = ad.len().cmp(&bd.len()).then_with(|| ad.cmp(bd));
            if ord != Ordering::Equal {
                return ord;
            }
            (a, b) = (&a[n..], &b[m..]);
        } else {
            let ord = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            (a, b) = (&a[1..], &b[1..]);
        }
    }
    a.len().cmp(&b.len())
}

/// `artwork_folder` is a recognized artwork folder below the release or a
/// disc, where bare printed page numbers such as `3-4` name booklet scans.
fn classify(
    stem: &str,
    ext: &str,
    owner: &Owner,
    scope: &Scope,
    policy: &Conventions,
    folder: &Path,
    artwork_folder: bool,
) -> (Owner, Role, Option<PathBuf>) {
    let (front, origin) = policy.front(folder, stem);
    let words = words(stem);
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    let numeric = |w: &str| w.bytes().all(|b| b.is_ascii_digit());
    // A lone CD of a release names its label and reverse without a number.
    let only_disc = (scope.discs.len() == 1)
        .then(|| scope.first_disc())
        .filter(|n| *owner == Owner::Release || *owner == Owner::Disc(*n));
    let mut target = owner.clone();
    let mut evidence = None;
    let role = if ext.eq_ignore_ascii_case("pdf") {
        if words.contains(&"booklet")
            || folder
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("booklet"))
        {
            Role::BookletDocument
        } else {
            Role::Unclassified
        }
    } else if front {
        evidence = origin.map(Path::to_owned);
        Role::FrontCover
    } else if words.last() == Some(&"proof") {
        Role::Proof
    } else if let Some((number, side)) = crate::disc_folder(stem) {
        target = if scope.discs.contains_key(&number)
            && (*owner == Owner::Release || *owner == Owner::Disc(number))
        {
            Owner::Disc(number)
        } else {
            Owner::Unresolved
        };
        if side.is_empty() {
            Role::DiscLabel
        } else if side.eq_ignore_ascii_case("back") {
            Role::DiscReverse
        } else {
            Role::Unclassified
        }
    } else if let (Some(disc), ["cd" | "disc" | "disk", side @ ..]) = (only_disc, words.as_slice())
    {
        target = Owner::Disc(disc);
        match side {
            [] => Role::DiscLabel,
            ["back"] => Role::DiscReverse,
            _ => Role::Unclassified,
        }
    } else {
        match words.as_slice() {
            // A tray card's outer and inner sides.
            ["back"] | ["front", "of", "back"] => Role::Back,
            ["back", "of", "back"] => Role::Inlay,
            // Printed pages under any name: Booklet, Inlay or Insert.
            [.., "page" | "pages", a] if numeric(a) => page(a, a),
            [.., "page" | "pages", a, b] if numeric(a) && numeric(b) => page(a, b),
            ["inlay", ..] | ["tray", "card", ..] => Role::Inlay,
            ["booklet", "front"] => Role::BookletFront,
            ["booklet", "back"] => Role::BookletBack,
            [a] if artwork_folder && numeric(a) => page(a, a),
            [a, b] if artwork_folder && numeric(a) && numeric(b) => page(a, b),
            _ => Role::Unclassified,
        }
    };
    (target, role, evidence)
}
fn page(first: &str, last: &str) -> Role {
    match (first.parse::<u32>(), last.parse::<u32>()) {
        (Ok(first), Ok(last)) if first > 0 && last >= first => Role::BookletPage { first, last },
        _ => Role::Unclassified,
    }
}
