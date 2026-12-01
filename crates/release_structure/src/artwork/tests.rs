use super::*;
use std::fs;

#[test]
fn shared_and_disc_art_preserve_occurrences_and_booklet_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["CD1", "CD2", "Covers", "Bonus"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    for path in [
        "CD1/front.jpg",
        "CD2/front.jpg",
        "Covers/Front.jpg",
        "Covers/CD2 Back.jpg",
        "Covers/CD3.jpg",
        "Covers/Booklet Page 10-11.jpg",
        "Covers/Booklet Page 2-3.jpg",
        "Covers/Booklet Back.jpg",
        "Covers/Booklet Front.jpg",
        "000-compilation-4cd-proof.jpg",
        "Bonus/unrelated.png",
    ] {
        fs::write(root.join(path), b"same encoded content").unwrap();
    }
    let scope = Scope::from_discs([(2, root.join("CD2")), (1, root.join("CD1"))]).unwrap();
    let manifest = inventory(&scope, &Conventions::default(), Budget::default(), || true);
    assert!(manifest.issues.is_empty());
    assert_eq!(
        manifest.front(&Owner::Release).unwrap().path,
        Path::new("Covers/Front.jpg")
    );
    assert_eq!(
        manifest.front(&Owner::Disc(2)).unwrap().path,
        Path::new("CD2/front.jpg")
    );
    assert_eq!(manifest.assets.len(), 10);
    assert!(
        manifest
            .assets
            .iter()
            .any(|a| a.role == Role::DiscReverse && a.owner == Owner::Disc(2))
    );
    assert!(
        manifest
            .assets
            .iter()
            .any(|a| a.role == Role::DiscLabel && a.owner == Owner::Unresolved)
    );
    assert!(manifest.assets.iter().any(|a| a.role == Role::Proof));
    let pages: Vec<_> = manifest
        .assets
        .iter()
        .filter_map(|a| match a.role {
            Role::BookletPage { first, last } => Some((first, last)),
            _ => None,
        })
        .collect();
    assert_eq!(pages, [(2, 3), (10, 11)]);
}

#[test]
fn independent_policy_fields_inherit_and_ambiguity_withdraws_automatic_selection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let child = root.join("Release");
    let art = child.join("Album Photos");
    fs::create_dir_all(&art).unwrap();
    fs::write(art.join("Sleeve.png"), []).unwrap();
    fs::write(art.join("front.jpg"), []).unwrap();
    let scope = Scope::from_discs([(1, child.clone())]).unwrap();
    let policy = Conventions::from_rules(vec![
        FolderRule {
            folder: root.into(),
            asset_folders: Some(vec!["Album Photos".into()]),
            front_stems: None,
        },
        FolderRule {
            folder: child.clone(),
            asset_folders: None,
            front_stems: Some(vec!["sleeve".into()]),
        },
    ])
    .unwrap();
    let scan = || inventory(&scope, &policy, Budget::default(), || true);
    assert_eq!(
        scan()
            .front(&Owner::Release)
            .unwrap()
            .rule_origin
            .as_deref(),
        Some(child.as_path())
    );
    fs::write(art.join("Sleeve.jpg"), []).unwrap();
    assert!(scan().front(&Owner::Release).is_none());
    let error = Conventions::from_rules(vec![FolderRule {
        folder: root.into(),
        asset_folders: Some(vec!["../other".into()]),
        front_stems: None,
    }])
    .err()
    .unwrap();
    assert!(
        error.contains("asset_folders")
            && error.contains("../other")
            && error.contains(root.to_str().unwrap())
    );
    let partial = inventory(
        &scope,
        &policy,
        Budget {
            entries: 1,
            folders: 3,
        },
        || true,
    );
    assert!(!partial.issues.is_empty());
    assert!(partial.front(&Owner::Release).is_none());
}

#[test]
fn flat_proof_is_release_evidence_and_offline_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("flat");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("000-example-4cd-proof.jpg"), []).unwrap();
    let scope = Scope::from_discs((1..=4).map(|n| (n, root.clone()))).unwrap();
    let scan = || inventory(&scope, &Conventions::default(), Budget::default(), || true);
    assert_eq!(scan().assets[0].role, Role::Proof);
    assert!(scan().front(&Owner::Release).is_none());
    fs::rename(root, dir.path().join("unmounted")).unwrap();
    assert_eq!(scan().issues.len(), 1);
}

#[cfg(windows)]
#[test]
fn convention_scope_uses_windows_component_case_and_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Éditions");
    let rule = FolderRule {
        folder: folder.clone(),
        asset_folders: None,
        front_stems: Some(vec!["Façade".into()]),
    };
    let rules = Conventions::from_rules(vec![rule.clone()]).unwrap();
    assert!(rules.front(&dir.path().join("éDITIONS/Record"), "faÇade").0);
    assert!(!rules.front(&dir.path().join("ÉditionsExtra"), "façade").0);
    let alias = FolderRule {
        folder: dir.path().join("éditions"),
        ..rule.clone()
    };
    assert!(Conventions::from_rules(vec![alias, rule]).is_err());
}
