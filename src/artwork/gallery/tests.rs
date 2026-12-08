use super::*;
use library_core::store::index_root;
use std::{fs, io::Cursor};

fn png(color: u8) -> Vec<u8> {
    let mut buffer = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 16, image::Rgb([color; 3])))
        .write_to(&mut buffer, image::ImageFormat::Png)
        .unwrap();
    buffer.into_inner()
}

#[test]
fn cover_resolution_shares_conventions_and_keeps_owner_precedence() -> Result<()> {
    use crate::artwork::cover::{Plan, View, album_plan, playing_plan};

    let temp = tempfile::tempdir()?;
    let edition = temp.path().join("Edition");
    let scans = edition.join("Scans");
    fs::create_dir_all(&scans)?;
    for number in 1..=2 {
        let disc = edition.join(format!("CD{number}"));
        fs::create_dir(&disc)?;
        media_core::fixtures::stereo_wav(&disc.join("disc.wav"), 44100, 44100);
        fs::write(
            disc.join("disc.cue"),
            format!(
                "TITLE \"Volume (CD{number})\"\nFILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\n INDEX 01 00:00:00\n"
            ),
        )?;
    }
    let release_front = Path::new("Scans").join("Sleeve.png");
    let disc_front = Path::new("CD1").join("Sleeve.png");
    let disc_label = Path::new("CD1").join("CD1.png");
    for (path, shade) in [(&release_front, 30), (&disc_front, 60), (&disc_label, 90)] {
        fs::write(edition.join(path), png(shade))?;
    }
    fs::write(edition.join("cover.png"), png(240))?;
    fs::write(
        temp.path().join("artwork-conventions.json"),
        serde_json::to_vec(&serde_json::json!([{"folder":edition,"front_stems":["Sleeve"]}]))?,
    )?;
    let db = temp.path().join(library_core::schema::FILE_NAME);
    let mut store = Store::open(&db)?;
    let color = |plan: Plan| {
        plan.candidates(None).find_map(|source| {
            Some(
                source
                    .render(128, &|| true, None)?
                    .to_rgb8()
                    .get_pixel(0, 0)[0],
            )
        })
    };
    let direct =
        std::sync::Arc::new(library_core::cue::read(&edition.join("CD1/disc.cue"))?.remove(0));
    let (plan, _) =
        playing_plan(&direct, Some(&db), &|| true).context("Direct track cover plan")?;
    assert_eq!(color(plan), Some(60));

    // Adding a file through a playlist gives it a track and album ID without
    // registering it. The album, playlist and player still use its CUE folder.
    let ids = store.resolve(std::slice::from_ref(&direct))?;
    let playlist = store.create_playlist("Set", &ids)?;
    let entry = store.entries(playlist)?[0].0;
    let row = store
        .rows(
            library_core::store::Scope::Playlist(playlist),
            &[entry.get()],
        )?
        .remove(0);
    assert_eq!(row.track.library_id, Some(ids[0]));
    assert!(row.root.is_none());
    let member = row.album.context("Detached album ID")?;
    assert_eq!(
        color(album_plan(&store, &db, member, View::Disc, 0, &|| true)?),
        Some(60)
    );
    let candidate = store
        .playlist_artwork(Some(playlist))?
        .remove(0)
        .1
        .remove(0);
    assert_eq!(candidate.album, Some(member));
    assert_eq!(
        color(album_plan(
            &store,
            &db,
            candidate.album.unwrap(),
            View::Release,
            0,
            &|| true
        )?),
        Some(60)
    );
    let (plan, _) =
        playing_plan(&row.track, Some(&db), &|| true).context("Adopted track cover plan")?;
    assert_eq!(color(plan), Some(60));

    let root = store.add_root(&edition)?;
    index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let first = store.albums(Some(root), "")?[0].id;
    let second = store.release_discs(first)?[1];
    let cover = |member, view| color(album_plan(&store, &db, member, view, 0, &|| true).unwrap());
    assert_eq!(cover(second, View::Release), Some(30));
    assert_eq!(cover(first, View::Disc), Some(60));
    assert_eq!(cover(second, View::Disc), Some(30));

    let competing_front = Path::new("Sleeve.png");
    fs::write(edition.join(competing_front), png(120))?;
    assert_eq!(cover(second, View::Release), Some(60));
    assert_eq!(cover(second, View::Disc), None);
    let commit = |member, kind, path: &Path, role| -> Result<()> {
        let gallery = Gallery::open(&db, member, kind, &|| true)?;
        let digest = gallery.edit_digest(path, &|| true)?;
        let change = match role {
            Some(role) => Change::SetRole {
                path: path.into(),
                digest,
                role,
            },
            None => Change::SetCover {
                path: path.into(),
                digest,
            },
        };
        gallery
            .commit(
                &EditRequest {
                    binding: gallery.binding.clone().unwrap(),
                    change,
                },
                &|| true,
            )
            .map(|_| ())
    };
    commit(
        first,
        OwnerKind::Release,
        competing_front,
        Some(Role::Proof),
    )?;
    assert_eq!(cover(second, View::Release), Some(30));
    commit(first, OwnerKind::Release, competing_front, None)?;
    commit(first, OwnerKind::Disc, &disc_label, None)?;
    assert_eq!(cover(second, View::Release), Some(120));
    assert_eq!(cover(first, View::Disc), Some(90));
    assert_eq!(cover(second, View::Disc), Some(120));

    let first_track = store.disc_keys(library_core::store::Scope::Album(first))?[0];
    let second_track = store.disc_keys(library_core::store::Scope::Album(second))?[0];
    let mut stale = store
        .rows(library_core::store::Scope::Album(second), &[second_track])?
        .remove(0)
        .track
        .as_ref()
        .clone();
    assert_eq!(
        store.find(&library_core::store::Locator::of(&stale))?,
        Some(library_core::store::TrackId::from_key(second_track))
    );
    // The physical locator has another valid track. It cannot redirect an
    // already assigned ID or supply embedded art for a missing ID.
    stale.library_id = Some(library_core::store::TrackId::from_key(first_track));
    let (plan, source) =
        playing_plan(&stale, Some(&db), &|| true).context("Current track by ID")?;
    assert_eq!(source, edition.join("CD1/disc.wav"));
    assert_eq!(color(plan), Some(90));
    stale.library_id = Some(library_core::store::TrackId::from_key(i64::MAX));
    assert!(playing_plan(&stale, Some(&db), &|| true).is_none());
    fs::write(edition.join(&disc_label), png(180))?;
    assert_eq!(cover(first, View::Disc), Some(120));
    fs::write(edition.join(competing_front), png(210))?;
    assert_eq!(cover(first, View::Disc), Some(60));
    assert_eq!(cover(second, View::Disc), Some(30));
    Ok(())
}

#[test]
fn disc_labels_follow_verified_role_corrections() -> Result<()> {
    use crate::artwork::cover::{View, album_plan};

    let temp = tempfile::tempdir()?;
    let edition = temp.path().join("Edition");
    fs::create_dir_all(edition.join("Covers"))?;
    for number in 1..=2 {
        let disc = edition.join(format!("CD{number}"));
        fs::create_dir(&disc)?;
        media_core::fixtures::stereo_wav(&disc.join("disc.wav"), 44100, 44100);
        fs::write(
            disc.join("disc.cue"),
            format!(
                "TITLE \"Volume (CD{number})\"
FILE \"disc.wav\" WAVE
TRACK 01 AUDIO
 INDEX 01 00:00:00
"
            ),
        )?;
    }
    let printed = Path::new("Covers").join("cd1.png");
    let picture = Path::new("CD1").join("Picture.png");
    fs::write(edition.join(&printed), png(70))?;
    fs::write(edition.join(&picture), png(150))?;
    let db = temp.path().join(library_core::schema::FILE_NAME);
    let mut store = Store::open(&db)?;
    let root = store.add_root(&edition)?;
    index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let first = store.albums(Some(root), "")?[0].id;
    let label = || -> Result<Option<u8>> {
        let plan = album_plan(&store, &db, first, View::Disc, 0, &|| true)?;
        Ok(plan.label.and_then(|source| {
            Some(
                source
                    .render(128, &|| true, None)?
                    .to_rgb8()
                    .get_pixel(0, 0)[0],
            )
        }))
    };
    let commit = |path: &Path, role| -> Result<()> {
        let gallery = Gallery::open(&db, first, OwnerKind::Disc, &|| true)?;
        let digest = gallery.edit_digest(path, &|| true)?;
        gallery
            .commit(
                &EditRequest {
                    binding: gallery.binding.clone().unwrap(),
                    change: Change::SetRole {
                        path: path.into(),
                        digest,
                        role,
                    },
                },
                &|| true,
            )
            .map(|_| ())
    };
    assert_eq!(label()?, Some(70));
    // A verified correction takes the role from the conventional label…
    commit(&printed, Role::Proof)?;
    assert_eq!(label()?, None);
    // …and gives it to the picture the owner names, shown from its pin.
    commit(&picture, Role::DiscLabel)?;
    assert_eq!(label()?, Some(150));
    // A changed image no longer carries its verified role.
    fs::write(edition.join(&picture), png(200))?;
    assert_eq!(label()?, None);
    Ok(())
}

#[test]
fn verified_booklet_sequence_is_per_owner_and_recoverable_after_a_replacement() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let album = temp.path().join("Album");
    fs::create_dir(&album)?;
    media_core::fixtures::stereo_wav(&album.join("disc.wav"), 44100, 44100);
    fs::write(
        album.join("disc.cue"),
        "TITLE \"Volume\"\nFILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\n",
    )?;
    let scan = png(80);
    let a = Path::new("booklet page 1.png");
    let b = Path::new("booklet page 2 3.png");
    fs::write(album.join(a), &scan)?;
    fs::write(album.join(b), &scan)?;
    let db = temp.path().join(library_core::schema::FILE_NAME);
    let mut store = Store::open(&db)?;
    let root = store.add_root(&album)?;
    index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let member = store.albums(Some(root), "")?[0].id;
    let open = |kind| Gallery::open(&db, member, kind, &|| true);
    let mut gallery = open(OwnerKind::Release)?;
    let paths = |g: &Gallery| {
        g.booklet
            .iter()
            .map(|&i| g.assets[i].path.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(&gallery), [a, b]);
    let digest = hex(gallery.verified_asset(b, &|| true)?.digest());
    assert_eq!(digest, hex(gallery.verified_asset(a, &|| true)?.digest()));
    let stale = gallery.binding.clone().unwrap();
    let commit = |g: &Gallery, change| {
        g.commit(
            &EditRequest {
                binding: g.binding.clone().unwrap(),
                change,
            },
            &|| true,
        )
    };
    commit(
        &gallery,
        Change::SetBookletOrder {
            path: b.into(),
            digest: digest.clone(),
            position: 0,
        },
    )?;
    assert_eq!(gallery.observe()?, Observation::EditsChanged);
    assert!(gallery.check_current().is_err());
    // A DB-only refresh does not pick up a directory mutation.
    fs::write(album.join("booklet front.png"), &scan)?;
    gallery = gallery.refresh_edits(&|| true)?;
    assert_eq!(paths(&gallery), [b, a]);
    commit(
        &gallery,
        Change::SetRole {
            path: b.into(),
            digest: digest.clone(),
            role: Role::BookletPage { first: 7, last: 8 },
        },
    )?;
    gallery = gallery.refresh_edits(&|| true)?;
    assert_eq!(
        gallery.assets[gallery.booklet[0]].role(),
        &Role::BookletPage { first: 7, last: 8 }
    );
    assert!(
        gallery
            .commit(
                &EditRequest {
                    binding: stale,
                    change: Change::ResetCover
                },
                &|| true
            )
            .is_err()
    );
    let cover_edit = commit(
        &gallery,
        Change::SetCover {
            path: b.into(),
            digest: digest.clone(),
        },
    )?;
    let cover_edit = cover_edit.unwrap();
    assert_eq!(store.artwork_revision()?, 3);
    let plan = super::super::cover::album_plan(
        &store,
        &db,
        member,
        super::super::cover::View::Disc,
        0,
        &|| true,
    )?;
    let [cover] = plan.explicit.as_slice() else {
        panic!("Expected a release cover selection")
    };
    let crate::artwork::ThumbnailSource::Pinned { pin, .. } = cover else {
        panic!("Expected a cover pin")
    };
    assert_eq!(pin.location, Path::new(b));
    let mut cache = library_core::cache::Cache::open(&db.with_file_name("Cache"))?;
    assert!(cover.render(128, &|| true, Some(&mut cache)).is_some());
    let disc = open(OwnerKind::Disc)?;
    assert!(disc.assets.iter().all(|asset| asset.edit.is_none()));
    cover_edit.apply(library_core::store::Direction::Undo)?;
    assert!(
        !open(OwnerKind::Release)?
            .assets
            .iter()
            .any(|a| a.edit.as_ref().is_some_and(|e| e.is_cover))
    );
    cover_edit.apply(library_core::store::Direction::Redo)?;
    assert!(
        cover.render(128, &|| true, Some(&mut cache)).is_none(),
        "replay invalidated the old publication"
    );
    let new_plan = super::super::cover::album_plan(
        &store,
        &db,
        member,
        super::super::cover::View::Disc,
        0,
        &|| true,
    )?;
    let [cover] = new_plan.explicit.as_slice() else {
        panic!("Missing restored cover")
    };
    fs::write(album.join(b), png(220))?;
    assert!(
        cover_edit
            .apply(library_core::store::Direction::Undo)
            .is_err(),
        "reversing a cover still needs its restored role and order to match the verified image"
    );
    let replaced = open(OwnerKind::Release)?;
    assert_eq!(replaced.detached_edits.len(), 1);
    assert_eq!(replaced.detached_edits[0].state, PinState::Changed);
    assert!(cover.render(128, &|| true, Some(&mut cache)).is_none());
    fs::write(album.join(b), &scan)?;
    let recovered = open(OwnerKind::Release)?;
    assert!(recovered.detached_edits.is_empty());
    let recovered_page = &recovered.assets[recovered.booklet[0]];
    assert_eq!(recovered_page.path, b);
    assert!(recovered_page.edit.as_ref().unwrap().is_cover);
    assert_eq!(
        recovered_page.role(),
        &Role::BookletPage { first: 7, last: 8 }
    );
    assert!(cover.render(128, &|| true, Some(&mut cache)).is_some());
    Ok(())
}

#[test]
#[ignore = "requires DEKZER_BOOKLET_RELEASE with an indexed local edition and scanned pages"]
fn read_only_booklet_release() -> Result<()> {
    let edition =
        PathBuf::from(std::env::var_os("DEKZER_BOOKLET_RELEASE").context("Missing release path")?);
    let temp = tempfile::tempdir()?;
    let db = temp.path().join(library_core::schema::FILE_NAME);
    let mut store = Store::open(&db)?;
    let root = store.add_root(&edition)?;
    let scan = index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let albums = store.albums(Some(root), "")?;
    let member = albums.first().context("No indexed disc")?.id;
    let gallery = Gallery::open(&db, member, OwnerKind::Release, &|| true)?;
    let disc = Gallery::open(&db, member, OwnerKind::Disc, &|| true)?;
    assert!(gallery.booklet.iter().any(
        |&i| matches!(gallery.assets[i].role(), Role::BookletPage{ first,last } if first<last)
    ));
    println!(
        "complete_scan={} discs={} release_assets={} first_disc_assets={} booklet_entries={} coverage_issues={}",
        scan.complete,
        gallery.discs.len(),
        gallery.assets.len(),
        disc.assets.len(),
        gallery.booklet.len(),
        gallery.issues.len()
    );
    for i in gallery.booklet {
        println!(
            "{} {:?}",
            gallery.assets[i].path.display(),
            gallery.assets[i].role()
        );
    }
    Ok(())
}

#[test]
fn owner_edits_reproject_hidden_disc_occurrences_without_rescanning_directories() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let release = temp.path().join("Edition");
    for n in 1..=2 {
        let disc = release.join(format!("CD{n}"));
        fs::create_dir_all(&disc)?;
        media_core::fixtures::stereo_wav(&disc.join("disc.wav"), 44100, 44100 + n);
        fs::write(
            disc.join("disc.cue"),
            format!(
                "TITLE \"Volume (CD{n})\"\nFILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\n"
            ),
        )?;
        fs::write(disc.join("back.png"), png(n as u8))?;
    }
    let db = temp.path().join(library_core::schema::FILE_NAME);
    let mut store = Store::open(&db)?;
    let root = store.add_root(&release)?;
    index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    let first = store.albums(Some(root), "")?[0].id;
    let full = Gallery::open(&db, first, OwnerKind::Release, &|| true)?;
    let disc = Gallery::open(&db, first, OwnerKind::Disc, &|| true)?;
    let outside = full
        .assets
        .iter()
        .find(|a| matches!(a.inferred_owner,Owner::Disc(n) if n!=disc.disc))
        .context("Second disc")?;
    let visible = |g: &Gallery| g.assets.iter().any(|a| a.path == outside.path);
    assert!(!visible(&disc));
    disc.commit(
        &EditRequest {
            binding: disc.binding.clone().unwrap(),
            change: Change::SetCover {
                path: outside.path.clone(),
                digest: full.edit_digest(&outside.path, &|| true)?,
            },
        },
        &|| true,
    )?;
    let updated = disc.refresh_edits(&|| true)?;
    assert!(visible(&updated));
    assert!(updated.detached_edits.is_empty());
    updated.commit(
        &EditRequest {
            binding: updated.binding.clone().unwrap(),
            change: Change::ResetCover,
        },
        &|| true,
    )?;
    assert!(!visible(&updated.refresh_edits(&|| true)?));
    Ok(())
}

#[test]
fn a_folder_release_shows_its_artwork_without_a_catalog_owner() -> Result<()> {
    use crate::artwork::delivery::{ImageDelivery, ImageView};
    use artwork_image::Size;
    use library_core::store::artwork_edits::Change;
    let temp = tempfile::tempdir()?;
    let edition = temp.path().join("Edition");
    let covers = edition.join("Covers");
    fs::create_dir_all(&covers)?;
    for number in 1..=2 {
        fs::create_dir(edition.join(format!("CD{number}")))?;
    }
    for (name, shade) in [
        ("Front.png", 20),
        ("Booklet page 1-2.png", 40),
        ("cd2.png", 60),
    ] {
        fs::write(covers.join(name), png(shade))?;
    }
    let scope = crate::release::artwork::Scope::from_discs(
        (1..=2).map(|n| (n, edition.join(format!("CD{n}")))),
    )
    .map_err(anyhow::Error::msg)?;
    let gallery = Gallery::open_folder(&scope, &|| true)?;
    assert!(!gallery.editable() && gallery.binding.is_none());
    assert_eq!(gallery.assets.len(), 3);
    assert_eq!(gallery.booklet.len(), 1);
    assert_eq!(gallery.observe()?, Observation::Current);
    let page = Path::new("Covers").join("Booklet page 1-2.png");
    let digest = gallery.edit_digest(&page, &|| true)?;
    // Nothing a folder release shows can be saved without adding it.
    let binding = library_core::store::artwork_edits::Binding {
        catalog: String::new(),
        owner: 0,
        kind: OwnerKind::Release,
        generation: 0,
        edit: 0,
    };
    let refused = gallery.commit(
        &EditRequest {
            binding,
            change: Change::SetCover {
                path: page.clone(),
                digest,
            },
        },
        &|| true,
    );
    assert!(refused.unwrap_err().to_string().contains("Library"));
    // The same bounded delivery serves its pixels.
    let delivery = ImageDelivery::new()?;
    let view = ImageView::default();
    let ticket = delivery.request(&view, std::sync::Arc::new(gallery), page, Size::Preview)?;
    let pixels = gpui_kit::block_on(ticket.receive_on_worker())?.publish()?;
    assert_eq!(pixels.original_dimensions, (32, 16));
    assert_eq!(pixels.pixels.to_rgb8().get_pixel(0, 0)[0], 40);
    Ok(())
}
