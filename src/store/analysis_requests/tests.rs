use super::*;
use crate::{
    audio,
    store::{Store, index_root},
};
use analysis_core::{Output, ResolvedMember};
use std::{fs, path::PathBuf};

struct Fixture {
    _temp: tempfile::TempDir,
    profile: PathBuf,
    media: PathBuf,
    store: Store,
    root: i64,
    tracks: Vec<i64>,
    albums: Vec<i64>,
}

fn fixture(count: usize) -> Result<Fixture> {
    let temp = tempfile::tempdir()?;
    let profile = temp.path().join("profile");
    let media = temp.path().join("set");
    for n in 1..=2 {
        let dir = media.join(format!("CD{n}"));
        fs::create_dir_all(&dir)?;
        let mut sheet = format!("TITLE \"Program (CD{n})\"\nFILE image.wav WAVE\n");
        audio::tests::fixture(&dir.join("image.wav"), 32000, 64000);
        for at in 0..count {
            use std::fmt::Write;
            writeln!(
                &mut sheet,
                "TRACK {:02} AUDIO\nINDEX 01 00:00:{at:02}",
                at + 1
            )?;
        }
        fs::write(dir.join("disc.cue"), sheet)?;
    }
    let mut store = Store::open(&profile.join("library.sqlite3"))?;
    let root = store.add_root(&media)?;
    let scan = index_root(&mut store, root, None, &|| true, &mut |_| {})?;
    assert_eq!(scan.tracks, 2 * count);
    let tracks = store
        .db
        .prepare("SELECT id FROM tracks WHERE present ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let albums = store
        .albums(Some(root), "")?
        .into_iter()
        .map(|row| row.id)
        .collect();
    Ok(Fixture {
        _temp: temp,
        profile,
        media,
        store,
        root,
        tracks,
        albums,
    })
}

#[test]
fn all_catalog_scopes_seal_distinct_recordings_and_durable_owners() -> Result<()> {
    let mut f = fixture(65)?;
    // An interpretation upgrade can retain the existing strong container authority.
    f.store.db.execute(
        "UPDATE files SET audio_scheme='previous-scheme',verified_audio=zeroblob(32) WHERE kind=0",
        [],
    )?;
    let profile = &f.profile;
    let c = Coordinator::open(profile, Default::default())?;
    c.set_pressure(true);
    let disc = owner(profile, f.albums[0], false)?;
    let release = owner(profile, f.albums[1], true)?;
    assert_eq!(release, owner(profile, f.albums[0], true)?);
    let one = f.tracks[0];
    let last = *f.tracks.last().unwrap();
    let mix = f
        .store
        .create_playlist("Order", &track_ids(&[one, last, one]))?;
    for (name, scope, count) in [
        ("track", Scope::Track(one), 1),
        ("select", Scope::Selection(vec![one, last, one]), 2),
        ("cd", Scope::Disc(disc), 65),
        ("release", Scope::Release(release), 130),
        ("mix", Scope::Playlist(mix), 2),
        ("set", Scope::Collection(f.root), 130),
        ("everything", Scope::Library, 130),
    ] {
        let submission = c.begin_all(name, catalog_instance(profile)?, scope.clone())?;
        complete(profile, &c, submission, &|| true)?;
        let ids = c.workload_requests(submission.id)?;
        assert_eq!(ids.len(), analysis_core::TRACK_PRODUCTS.len());
        for (id, output) in ids.into_iter().zip(analysis_core::TRACK_PRODUCTS) {
            let status = c.status(id)?;
            assert_eq!(
                (status.total, status.queued),
                (count, count),
                "{name}: {status:?}"
            );
            let info = c.request(id)?;
            assert_eq!(info.output, output);
            assert!(info.sealed);
        }
        assert_eq!(
            c.begin_all(name, catalog_instance(profile)?, scope)?.id,
            submission.id
        );
    }
    // A numeric ID in the other owner namespace is not a different release.
    assert!(
        submit(
            profile,
            &c,
            "bad-owner",
            Scope::Release(disc),
            Output::SpectralPreview,
            &|| true
        )
        .is_err()
    );
    let info = c
        .requests(None, 32)?
        .into_iter()
        .find(|r| r.token == "bad-owner")
        .unwrap();
    assert!(!info.sealed);
    assert!(info.resolution_error.is_some());
    Ok(())
}

#[test]
fn retry_uses_sealed_membership_and_rejects_replaced_media_and_sheets() -> Result<()> {
    let mut f = fixture(2)?;
    let source = f.media.join("CD1/image.wav");
    let sheet = f.media.join("CD1/disc.cue");
    let hidden = source.with_extension("offline");
    let media_key = super::super::path_key(&source);
    let one: i64 = f.store.db.query_row(
        "SELECT t.id FROM tracks t JOIN files f ON f.id=t.source WHERE f.path_key=? AND t.part=1",
        [media_key],
        |r| r.get(0),
    )?;
    let mix = f
        .store
        .create_playlist("Working set", &track_ids(&[one, one]))?;
    let c = Coordinator::open(&f.profile, Default::default())?;
    c.set_pressure(true);
    fs::rename(&source, &hidden)?;
    let id = submit(
        &f.profile,
        &c,
        "offline",
        Scope::Playlist(mix),
        Output::SpectralPreview,
        &|| true,
    )?;
    assert_eq!(c.status(id)?.unavailable, 1);
    f.store
        .db
        .execute("DELETE FROM playlists WHERE id=?", [mix])?;
    assert_eq!(
        submit(
            &f.profile,
            &c,
            "offline",
            Scope::Playlist(mix),
            Output::SpectralPreview,
            &|| true
        )?,
        id
    );
    fs::rename(&hidden, &source)?;
    let previous = fs::read(&source)?;
    let mut changed = previous.clone();
    *changed.last_mut().unwrap() ^= 0x40;
    let stamp = fs::metadata(&source)?.modified()?;
    fs::write(&source, changed)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&source)?
        .set_modified(stamp)?;
    retry(&f.profile, &c, id, &|| true)?;
    assert_eq!(c.status(id)?.outdated, 1);
    fs::write(&source, previous)?;
    let text = fs::read_to_string(&sheet)?;
    let modified = fs::metadata(&sheet)?.modified()?;
    fs::write(&sheet, text.replace("CD1", "CD2"))?;
    fs::OpenOptions::new()
        .write(true)
        .open(&sheet)?
        .set_modified(modified)?;
    retry(&f.profile, &c, id, &|| true)?;
    assert_eq!(c.status(id)?.outdated, 1);
    fs::write(&sheet, text)?;
    retry(&f.profile, &c, id, &|| true)?;
    assert_eq!(c.status(id)?.queued, 1);
    Ok(())
}

#[test]
fn membership_snapshot_releases_catalog_before_opening_sources() -> Result<()> {
    let mut f = fixture(2)?;
    let one = f.tracks[0];
    let mix = f
        .store
        .create_playlist("Working", &track_ids(&[one, one]))?;
    let (mut db, _) = catalog(&f.profile)?;
    snapshot(&mut db, Membership::Scope(&Scope::Playlist(mix)), &|| true)?;
    f.store
        .db
        .execute("DELETE FROM playlists WHERE id=?", [mix])?;
    // The catalog writer can checkpoint its WAL before the snapshot does any media I/O.
    let busy: i64 = f
        .store
        .db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    assert_eq!(busy, 0);
    let mut seen = Vec::new();
    resolve(
        &db,
        &Scope::Playlist(mix),
        Output::SpectralPreview,
        &|| true,
        |_| Ok(Vec::new()),
        |page| {
            for m in page {
                let ResolvedMember::Bound(m) = m else {
                    anyhow::bail!("Expected a bound snapshot member")
                };
                seen.push(m.recording);
            }
            Ok(())
        },
    )?;
    assert_eq!(seen, [one]);
    Ok(())
}

#[test]
fn regions_use_chapter_local_frames_and_reject_engine_limits_per_member() -> Result<()> {
    let mut f = fixture(2)?;
    let chapter = f
        .store
        .db
        .query_row("SELECT id FROM tracks WHERE part=2 LIMIT 1", [], |r| {
            r.get(0)
        })?;
    let scope = Scope::Region {
        recording: chapter,
        first: 3,
        end: 1003,
    };
    let (mut db, _) = catalog(&f.profile)?;
    snapshot(&mut db, Membership::Scope(&scope), &|| true)?;
    resolve(
        &db,
        &scope,
        Output::RegionalStems,
        &|| true,
        |_| Ok(Vec::new()),
        |members| {
            let [ResolvedMember::Bound(m)] = members else {
                anyhow::bail!("Expected the second chapter")
            };
            // INDEX 01 at 1/75 s maps to frame 427 at 32 kHz.
            assert_eq!(m.target.interval(), 430..1430);
            Ok(())
        },
    )?;
    let c = Coordinator::open(&f.profile, Default::default())?;
    c.set_pressure(true);
    let outside = Scope::Region {
        recording: chapter,
        first: 0,
        end: 64_000,
    };
    let id = submit(
        &f.profile,
        &c,
        "outside",
        outside,
        Output::RegionalStems,
        &|| true,
    )?;
    assert_eq!(c.status(id)?.failed, 1);
    let path = f.media.join("long.wav");
    audio::tests::fixture(
        &path,
        32000,
        analysis_core::MAX_REGIONAL_FRAMES as usize + 8,
    );
    index_root(&mut f.store, f.root, None, &|| true, &mut |_| {})?;
    let long = f.store.db.query_row(
        "SELECT t.id FROM tracks t JOIN files f ON f.id=t.source WHERE f.path_key=?",
        [super::super::path_key(&path)],
        |r| r.get(0),
    )?;
    let mixed = submit(
        &f.profile,
        &c,
        "mixed-regions",
        Scope::Selection(vec![long, chapter]),
        Output::RegionalStems,
        &|| true,
    )?;
    let status = c.status(mixed)?;
    assert_eq!((status.queued, status.failed), (1, 1));
    let short = Scope::Region {
        recording: long,
        first: 12_000,
        end: 44_000,
    };
    let id = submit(
        &f.profile,
        &c,
        "window",
        short,
        Output::RegionalStems,
        &|| true,
    )?;
    assert_eq!(c.status(id)?.queued, 1);
    Ok(())
}

#[test]
fn headless_commands_submit_drain_and_observe_the_active_profile() -> Result<()> {
    let f = fixture(2)?;
    let invoke = |command: &str| -> Result<Vec<serde_json::Value>> {
        let args = command
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut bytes = Vec::new();
        crate::analysis_cli::execute(&f.profile, &args, &mut bytes)?;
        String::from_utf8(bytes)?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    };
    let command = format!("submit inspect stems region {} 10 100", f.tracks[0]);
    let submitted = invoke(&command)?;
    assert_eq!(submitted.len(), 2);
    let id = submitted[0]["id"].as_i64().unwrap();
    assert_eq!(submitted[1]["sealed"], true);
    assert_eq!(invoke(&command)?[0]["id"], id);
    let executor = Coordinator::open(&f.profile, Default::default())?;
    assert_eq!(
        invoke(&format!("status {id}"))?[0]["request"]["token"],
        "inspect"
    );
    assert_eq!(
        invoke(&format!("activity {id}"))?[0][0]["recording"],
        f.tracks[0]
    );
    assert_eq!(invoke("list")?[0][0]["id"], id);
    assert!(invoke(&format!("pause {id}")).is_err());
    drop(executor);
    let drained = invoke(&format!("run {id}"))?;
    assert_eq!(drained[0]["fulfilled"], 1, "{drained:?}");
    assert!(invoke("submit invalid stems region 1 4 4").is_err());
    Ok(())
}

#[test]
fn incompatible_catalog_preserves_profile_on_headless_submit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("library.sqlite3");
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA user_version=1; CREATE TABLE marker(value TEXT)")?;
    drop(db);
    let before = fs::read(&path)?;
    let args = ["submit", "guard", "preview", "library"].map(str::to_owned);
    assert!(crate::analysis_cli::execute(dir.path(), &args, &mut Vec::new()).is_err());
    assert_eq!(fs::read(&path)?, before);
    assert!(!dir.path().join("analysis.sqlite3").exists());
    Ok(())
}

#[test]
fn interrupted_resolution_recovers_other_scopes_after_a_playlist_is_deleted() -> Result<()> {
    let empty = tempfile::tempdir()?;
    let idle = Coordinator::open(empty.path(), Default::default())?;
    recover_pending(empty.path(), &idle, &|| true)?;
    assert!(!empty.path().join("library.sqlite3").exists());
    let mut f = fixture(2)?;
    let mix = f.store.create_playlist("Working", &track_ids(&f.tracks))?;
    let catalog = catalog_instance(&f.profile)?;
    let c = Coordinator::open(&f.profile, Default::default())?;
    let deleted = c.begin_scope(
        "gone",
        catalog,
        Scope::Playlist(mix),
        Output::SpectralPreview,
    )?;
    let good = c.begin_scope("library", catalog, Scope::Library, Output::SpectralPreview)?;
    let cancel = c.begin_scope(
        "unsealed",
        catalog,
        Scope::Track(f.tracks[0]),
        Output::SpectralPreview,
    )?;
    c.control(cancel.id, Control::Cancel)?;
    drop(c);
    f.store
        .db
        .execute("DELETE FROM playlists WHERE id=?", [mix])?;
    let c = Coordinator::open(&f.profile, Default::default())?;
    c.set_pressure(true);
    assert!(recover_pending(&f.profile, &c, &|| true).is_err());
    assert!(c.request(deleted.id)?.resolution_error.is_some());
    assert!(c.request(good.id)?.sealed);
    assert_eq!(c.status(good.id)?.queued, 4);
    assert!(!c.request(cancel.id)?.sealed);
    retry(&f.profile, &c, cancel.id, &|| true)?;
    assert!(c.request(cancel.id)?.sealed);
    Ok(())
}

#[test]
fn retry_completed_member_under_current_producer_preserves_the_other_owner() -> Result<()> {
    verify_upgrade(Output::SpectralPreview)
}

#[test]
fn retry_completed_summary_after_its_prerequisite_producer_changes() -> Result<()> {
    verify_upgrade(Output::SpectralSummary)
}

fn verify_upgrade(output: Output) -> Result<()> {
    let f = fixture(2)?;
    let recording = f.tracks[0];
    let limits = analysis_core::Limits {
        cache_bytes: 0,
        ..Default::default()
    };
    let c = Coordinator::open(&f.profile, limits)?;
    let request = |token| {
        submit(
            &f.profile,
            &c,
            token,
            Scope::Track(recording),
            output,
            &|| true,
        )
    };
    let first = request("update this request")?;
    let other = request("keep this historical result")?;
    fn fulfilled(c: &Coordinator, id: RequestId) -> Result<()> {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let seq = c.sequence();
            let status = c.status(id)?;
            if status.fulfilled == 1 {
                return Ok(());
            }
            ensure!(
                status.outdated == 0 && status.failed == 0 && std::time::Instant::now() < until,
                "Retry did not fulfill the sealed member: {status:?}"
            );
            c.wait_for_change(seq, Duration::from_millis(100))?;
        }
    }
    fulfilled(&c, first)?;
    drop(c);

    let db = Connection::open(f.profile.join("analysis.sqlite3"))?;
    // Model a database written by a retired binary using a real completed payload.
    db.execute(
        "UPDATE jobs SET producer=CASE WHEN engine='spectral' THEN 'retired-spectral' ELSE producer END,
            key=randomblob(32), computation=randomblob(32)",
        [],
    )?;
    let old = || -> Result<(i64, String, Vec<u8>, Vec<u8>)> {
        Ok(db.query_row(
            "SELECT j.id,j.producer,a.digest,a.data FROM members m JOIN jobs j ON m.job=j.id
            JOIN artifacts a ON a.job=j.id WHERE m.request=? AND a.product=?",
            params![other.0, output as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?)
    };
    let historical = old()?;
    let c = Coordinator::open(&f.profile, limits)?;
    assert_eq!(c.status(first)?.outdated, 1);
    assert!(c.control(other, Control::Retry).is_err());
    retry(&f.profile, &c, first, &|| true)?;
    fulfilled(&c, first)?;
    let current = c.activity(first, None, 2)?;
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].recording, recording);
    assert_eq!(old()?, historical);
    assert_eq!(c.status(other)?.outdated, 1);
    assert!(c.activity(other, None, 1)?[0].available);
    c.release(other)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM artifacts WHERE job=?",
            [historical.0],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(c.status(first)?.fulfilled, 1);
    Ok(())
}

#[test]
fn retry_of_paused_dependent_finds_relocated_prerequisite_in_one_catalog_pass() -> Result<()> {
    let mut f = fixture(2)?;
    let dir = f.media.join("CD1");
    let source = dir.join("image.wav");
    let track = f.store.db.query_row(
        "SELECT t.id FROM tracks t JOIN files f ON f.id=t.source WHERE f.path_key=? AND t.part=1",
        [super::super::path_key(&source)],
        |r| r.get(0),
    )?;
    let c = Coordinator::open(&f.profile, Default::default())?;
    c.set_pressure(true);
    let id = submit(
        &f.profile,
        &c,
        "summary",
        Scope::Track(track),
        Output::SpectralSummary,
        &|| true,
    )?;
    let moved = f.media.join("Relocated CD1");
    fs::rename(&dir, &moved)?;
    c.set_pressure(false);
    let wait = |done: &dyn Fn(&analysis_core::Status) -> bool| -> Result<()> {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let seq = c.sequence();
            let status = c.status(id)?;
            if done(&status) {
                return Ok(());
            }
            ensure!(
                std::time::Instant::now() < until,
                "Unexpected summary status {status:?}"
            );
            c.wait_for_change(seq, Duration::from_millis(100))?;
        }
    };
    wait(&|s| s.unavailable == 1)?;
    c.control(id, Control::Pause)?;
    let member = c.activity(id, None, 1)?.remove(0);
    assert_eq!(member.state, "paused");
    assert!(member.needs_reconciliation);
    index_root(&mut f.store, f.root, None, &|| true, &mut |_| {})?;
    retry(&f.profile, &c, id, &|| true)?;
    wait(&|s| s.fulfilled == 1)?;
    assert_eq!(c.activity(id, None, 1)?[0].recording, track);
    Ok(())
}

#[test]
fn detached_owners_cannot_admit_or_recover_work_for_a_shared_recipe() -> Result<()> {
    use analysis_core::{Member, Target, TrackKey};
    let mut f = fixture(2)?;
    let external = f._temp.path().join("outside.wav");
    fs::copy(f.media.join("CD1/image.wav"), &external)?;
    let loose = std::sync::Arc::new(crate::library::Track::file(external.clone()));
    let detached = f.store.resolve(&[loose])?[0].get();
    let catalog = f.store.catalog_instance()?;
    let track = f.tracks[0];
    let row = f
        .store
        .rows(crate::store::Scope::Library(None), &[track])?
        .remove(0);
    let span = row.track.analysis_span();
    let target = Target::bind(&row.track.source, None, span)?;
    let external_target = Target::bind(&external, None, span)?;
    // Reproduce a sealed journal from the executor that allowed detached owners.
    let old = Coordinator::open_with_pressure(&f.profile, Default::default(), true)?;
    let make = |token, id, target| {
        old.submit(
            token,
            catalog,
            [Member {
                recording: id,
                target,
            }],
            Output::WaveformOverview,
        )
    };
    let retired = make("detached", detached, external_target.clone())?;
    let eligible = make("registered", track, target.clone())?;
    let stopped = make("cancel this", track, target.clone())?;
    old.control(stopped, Control::Cancel)?;
    drop(old);
    let c = executor(&f.profile, || Ok(Default::default()), true)?;
    assert_eq!(c.status(retired)?.unavailable, 1);
    let registered_key = TrackKey { catalog, track };
    assert!(
        c.playback_overview(registered_key, &external_target)
            .is_err()
    );
    assert!(
        c.playback_overview(
            TrackKey {
                catalog,
                track: detached
            },
            &external_target
        )
        .is_err()
    );
    assert!(
        c.playback_overview(
            registered_key,
            &Target::bind(&row.track.source, None, Default::default())?
        )
        .is_err()
    );
    let playback = c.playback_overview(registered_key, &target)?;
    let mix = f
        .store
        .create_playlist("Mixed", &track_ids(&[detached, track]))?;
    for (name, scope) in [
        ("single", Scope::Track(detached)),
        ("selection", Scope::Selection(vec![track, detached])),
        ("playlist", Scope::Playlist(mix)),
        (
            "region",
            Scope::Region {
                recording: detached,
                first: 1,
                end: 3,
            },
        ),
    ] {
        let id = submit(
            &f.profile,
            &c,
            name,
            scope,
            Output::WaveformOverview,
            &|| true,
        )?;
        assert_eq!(c.status(id)?.unavailable, 1);
    }
    let disk = Connection::open(f.profile.join("analysis.sqlite3"))?;
    let jobs = || -> Result<(i64, i64)> {
        Ok(
            disk.query_row("SELECT count(*),sum(attempt) FROM jobs", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?,
        )
    };
    assert_eq!(jobs()?, (1, 0));
    c.set_pressure(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while playback.poll_overview()?.is_none() {
        ensure!(
            std::time::Instant::now() < deadline,
            "The shared overview did not finish"
        );
        c.wait_for_change(c.sequence(), Duration::from_millis(25))?;
    }
    assert_eq!(jobs()?, (1, 1));
    assert_eq!(c.status(eligible)?.fulfilled, 1);
    assert_eq!(c.status(stopped)?.canceled, 1);
    drop(playback);
    // Remove membership after sealing a second product. Publication of the
    // earlier product still belongs to the original durable owner.
    c.set_pressure(true);
    let pending = submit(
        &f.profile,
        &c,
        "pending",
        Scope::Track(track),
        Output::SpectralSummary,
        &|| true,
    )?;
    f.store.unregister_folder(f.root, None)?;
    c.set_pressure(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while c.status(pending)?.unavailable == 0 {
        ensure!(
            std::time::Instant::now() < deadline,
            "The removed owner was not withdrawn"
        );
        c.wait_for_change(c.sequence(), Duration::from_millis(25))?;
    }
    assert_eq!(jobs()?.1, 1);
    assert_eq!(c.status(eligible)?.fulfilled, 1);
    let mut pin = None;
    let retained =
        crate::musical_analysis::PinnedStream::retained(&mut pin, &c, &row.track.source, &|| true)?
            .context("Detached audio should still match its retained stream")?;
    assert!(c.overview(&retained.track(&row.track)?)?.is_some());
    drop(pin);
    assert!(c.playback_overview(registered_key, &target).is_err());
    assert_eq!(jobs()?.1, 1);
    Ok(())
}

#[test]
fn recovery_withdraws_retired_cue_interval_but_keeps_current_owner_of_same_recipe() -> Result<()> {
    let mut f = fixture(2)?;
    let old_track = f.tracks[0];
    f.store
        .create_playlist("Keep historical chapter", &track_ids(&[old_track]))?;
    let c = executor(&f.profile, || Ok(Default::default()), true)?;
    let old = submit(
        &f.profile,
        &c,
        "first disc",
        Scope::Track(old_track),
        Output::WaveformOverview,
        &|| true,
    )?;
    let other = submit(
        &f.profile,
        &c,
        "unchanged disc",
        Scope::Track(f.tracks[2]),
        Output::WaveformOverview,
        &|| true,
    )?;
    drop(c);
    let sheet = f.media.join("CD1/disc.cue");
    let changed = fs::read_to_string(&sheet)?.replace("00:00:01", "00:00:02");
    fs::write(sheet, changed)?;
    index_root(&mut f.store, f.root, None, &|| true, &mut |_| {})?;
    let retired: bool = f.store.db.query_row(
        "SELECT root_id IS NOT NULL AND NOT present FROM tracks WHERE id=?",
        [old_track],
        |r| r.get(0),
    )?;
    assert!(retired);
    let recovered = executor(&f.profile, || Ok(Default::default()), true)?;
    assert_eq!(recovered.status(old)?.unavailable, 1);
    recovered.set_pressure(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while recovered.status(other)?.fulfilled == 0 {
        ensure!(
            std::time::Instant::now() < deadline,
            "Current CUE owner did not resume"
        );
        recovered.wait_for_change(recovered.sequence(), Duration::from_millis(20))?;
    }
    assert_eq!(recovered.status(old)?.unavailable, 1);
    let db = Connection::open(f.profile.join("analysis.sqlite3"))?;
    assert_eq!(
        db.query_row("SELECT sum(attempt) FROM jobs", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn revoked_playback_lease_cannot_run_a_globally_paused_durable_owner() -> Result<()> {
    let mut f = fixture(1)?;
    let alias = f._temp.path().join("Second collection");
    fs::create_dir(&alias)?;
    let copy = alias.join("same audio.wav");
    fs::copy(f.media.join("CD1/image.wav"), &copy)?;
    let second = f.store.add_root(&alias)?;
    index_root(&mut f.store, second, None, &|| true, &mut |_| {})?;
    let track = f
        .store
        .db
        .query_row("SELECT id FROM tracks WHERE root_id=?", [second], |r| {
            r.get(0)
        })?;
    let key = analysis_core::TrackKey {
        catalog: f.store.catalog_instance()?,
        track,
    };
    let c = executor(&f.profile, || Ok(Default::default()), true)?;
    let request = submit(
        &f.profile,
        &c,
        "durable",
        Scope::Track(f.tracks[0]),
        Output::WaveformOverview,
        &|| true,
    )?;
    let lease = c.playback_overview(
        key,
        &analysis_core::Target::bind(&copy, None, Default::default())?,
    )?;
    c.set_paused(true)?;
    f.store.unregister_folder(second, None)?;
    c.set_pressure(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while !lease.withdrawn()? {
        ensure!(
            std::time::Instant::now() < deadline,
            "Detached lease remained active"
        );
        c.wait_for_change(c.sequence(), Duration::from_millis(20))?;
    }
    let db = Connection::open(f.profile.join("analysis.sqlite3"))?;
    let attempts = || db.query_row("SELECT sum(attempt) FROM jobs", [], |r| r.get::<_, i64>(0));
    assert_eq!(
        attempts()?,
        0,
        "Dormant library interest cannot authorize an attempt during global pause"
    );
    c.set_paused(false)?;
    while c.status(request)?.fulfilled == 0 {
        ensure!(
            std::time::Instant::now() < deadline,
            "Registered owner did not resume"
        );
        c.wait_for_change(c.sequence(), Duration::from_millis(20))?;
    }
    assert_eq!(attempts()?, 1);
    Ok(())
}

#[test]
fn repeated_catalog_preparation_pins_verified_payloads_and_repairs_only_damage() -> Result<()> {
    let f = fixture(3)?;
    let invoke = |args: &[&str]| -> Result<serde_json::Value> {
        let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut bytes = Vec::new();
        crate::analysis_cli::execute(&f.profile, &args, &mut bytes)?;
        Ok(serde_json::from_str(
            std::str::from_utf8(&bytes)?.lines().next().unwrap(),
        )?)
    };
    let prepare = |token| -> Result<i64> {
        let id = invoke(&["submit", token, "all", "library"])?["id"]
            .as_i64()
            .unwrap();
        assert_eq!(invoke(&["run", &id.to_string()])?["fulfilled"], 6);
        Ok(id)
    };
    prepare("first")?;
    let db = Connection::open(f.profile.join("analysis.sqlite3"))?;
    let attempts = || -> rusqlite::Result<i64> {
        db.query_row("SELECT sum(attempt) FROM jobs", [], |r| r.get(0))
    };
    let original = attempts()?;
    let manifest = || -> rusqlite::Result<Vec<(i64, i64, Vec<u8>)>> {
        db.prepare("SELECT job,product,digest FROM artifacts ORDER BY job,product")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    };
    let evidence = manifest()?;
    let reused = prepare("again")?;
    assert_eq!(attempts()?, original);
    assert_eq!(
        db.query_row(
            "SELECT tracks FROM request_reuse WHERE request=?",
            [reused],
            |r| r.get::<_, i64>(0)
        )?,
        6
    );
    db.execute("UPDATE artifacts SET data=zeroblob(length(data)) WHERE id=(SELECT min(id) FROM artifacts WHERE product=2)",[])?;
    prepare("recover checksum")?;
    assert_eq!(attempts()?, original + 1);
    assert_eq!(manifest()?, evidence);
    Ok(())
}

/// Analysis recording keys of library Tracks, as the library names them.
fn track_ids(keys: &[i64]) -> Vec<crate::store::TrackId> {
    keys.iter()
        .copied()
        .map(crate::store::TrackId::from_key)
        .collect()
}
