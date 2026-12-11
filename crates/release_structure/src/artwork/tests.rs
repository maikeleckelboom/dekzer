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

#[test]
fn printed_pages_under_any_name_read_as_one_booklet() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["CD1", "CD2", "Covers", "Artwork", "Scans"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    for path in [
        // A booklet named for its insert, with its own covers.
        "Covers/Inlay front.jpg",
        "Covers/Inlay page 3-4.jpg",
        "Covers/Inlay page 1-2.jpg",
        "Covers/Inlay back.jpg",
        // A misspelled family still reads as printed pages.
        "Covers/Booket page 5-6.jpg",
        // The tray card's outer and inner sides.
        "Covers/Front of back.jpg",
        "Covers/Back of back.jpg",
        // Bare page numbers inside an artwork folder.
        "Artwork/1-2.jpg",
        "Artwork/3-4.jpg",
        "Scans/7.jpg",
        // A bare number beside the music is not a page.
        "01.jpg",
        // Without paged siblings an inlay keeps its tray role.
        "Scans/Inlay front.jpg",
    ] {
        fs::write(root.join(path), b"scan").unwrap();
    }
    let scope = Scope::from_discs([(1, root.join("CD1")), (2, root.join("CD2"))]).unwrap();
    let manifest = inventory(&scope, &Conventions::default(), Budget::default(), || true);
    let role = |path: &str| {
        manifest
            .assets
            .iter()
            .find(|a| a.path == Path::new(path))
            .unwrap_or_else(|| panic!("{path} missing"))
            .role
            .clone()
    };
    let page = |first, last| Role::BookletPage { first, last };
    assert_eq!(role("Covers/Inlay front.jpg"), Role::BookletFront);
    assert_eq!(role("Covers/Inlay back.jpg"), Role::BookletBack);
    assert_eq!(role("Covers/Inlay page 1-2.jpg"), page(1, 2));
    assert_eq!(role("Covers/Booket page 5-6.jpg"), page(5, 6));
    assert_eq!(role("Covers/Front of back.jpg"), Role::Back);
    assert_eq!(role("Covers/Back of back.jpg"), Role::Inlay);
    assert_eq!(role("Artwork/1-2.jpg"), page(1, 2));
    assert_eq!(role("Artwork/3-4.jpg"), page(3, 4));
    assert_eq!(role("Scans/7.jpg"), page(7, 7));
    assert_eq!(role("01.jpg"), Role::Unclassified);
    assert_eq!(role("Scans/Inlay front.jpg"), Role::Inlay);
    // The booklet keeps its covers around its pages in printed order.
    let booklet: Vec<_> = manifest
        .assets
        .iter()
        .filter(|a| a.path.starts_with("Covers"))
        .filter(|a| {
            matches!(
                a.role,
                Role::BookletFront | Role::BookletPage { .. } | Role::BookletBack
            )
        })
        .map(|a| a.path.clone())
        .collect();
    let expected: Vec<_> = [
        "Inlay front.jpg",
        "Inlay page 1-2.jpg",
        "Inlay page 3-4.jpg",
        "Booket page 5-6.jpg",
        "Inlay back.jpg",
    ]
    .into_iter()
    .map(|name| Path::new("Covers").join(name))
    .collect();
    assert_eq!(booklet, expected);
}

#[test]
fn a_single_cd_names_its_label_and_reverse_without_a_number() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("CD")).unwrap();
    fs::create_dir_all(root.join("Covers")).unwrap();
    for path in ["Covers/cd.jpg", "Covers/cd back.jpg"] {
        fs::write(root.join(path), b"scan").unwrap();
    }
    // A literal CD folder shares the packaging beside it.
    let mut single = Scope::from_discs([(1, root.join("CD"))]).unwrap();
    single.include_exclusive_parent(root);
    let scan =
        |scope: &Scope| inventory(scope, &Conventions::default(), Budget::default(), || true);
    let manifest = scan(&single);
    let found = |m: &Manifest, path: &str| {
        let a = m.assets.iter().find(|a| a.path == Path::new(path)).unwrap();
        (a.owner.clone(), a.role.clone())
    };
    assert_eq!(
        found(&manifest, "Covers/cd.jpg"),
        (Owner::Disc(1), Role::DiscLabel)
    );
    assert_eq!(
        found(&manifest, "Covers/cd back.jpg"),
        (Owner::Disc(1), Role::DiscReverse)
    );
    // Cover lookups keep the label beside the fronts, and only the label.
    let covers = cover_inventory(
        &single,
        &Conventions::default(),
        Budget::default(),
        || true,
        &Default::default(),
    );
    assert_eq!(
        covers.disc_label(&Owner::Disc(1)).map(|a| a.path.as_path()),
        Some(Path::new("Covers/cd.jpg"))
    );
    assert!(!covers.assets.iter().any(|a| a.role == Role::DiscReverse));
    // Beside several CDs the same names do not say which one they show.
    fs::create_dir_all(root.join("CD2")).unwrap();
    let both = Scope::from_discs([(1, root.join("CD")), (2, root.join("CD2"))]).unwrap();
    let manifest = scan(&both);
    assert_eq!(found(&manifest, "Covers/cd.jpg").1, Role::Unclassified);
}

#[test]
fn a_single_raster_can_represent_its_owner_without_changing_its_role() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let scope = Scope::from_discs([(1, folder.to_owned())]).unwrap();
    let scan = || {
        cover_inventory(
            &scope,
            &Conventions::default(),
            Budget::default(),
            || true,
            &Default::default(),
        )
    };
    fs::write(folder.join("Booklet.pdf"), b"document").unwrap();
    fs::write(folder.join("Back.jpg"), b"image").unwrap();
    let manifest = scan();
    assert!(manifest.front(&Owner::Release).is_none());
    assert_eq!(
        manifest.lone_image(&Owner::Release),
        Some(Path::new("Back.jpg"))
    );
    let all = inventory(&scope, &Conventions::default(), Budget::default(), || true);
    assert_eq!(
        all.assets
            .iter()
            .find(|p| p.path == Path::new("Back.jpg"))
            .unwrap()
            .role,
        Role::Back
    );
    fs::write(folder.join("Inlay.png"), b"other").unwrap();
    assert!(scan().lone_image(&Owner::Release).is_none());
}
