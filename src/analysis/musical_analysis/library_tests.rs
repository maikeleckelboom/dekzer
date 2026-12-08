//! Retained streams for owners that leave the library.

use analysis_core::{Control, Coordinator, Output, Scope};
use anyhow::{Context, Result, ensure};
use library_core::{
    store::analysis_requests::{executor, submit},
    testing::{analysis::fixture, rusqlite::Connection},
};
use std::{fs, time::Duration};

#[test]
fn detached_owners_cannot_admit_or_recover_work_for_a_shared_recipe() -> Result<()> {
    use analysis_core::{Member, Target, TrackKey};
    let mut f = fixture(2)?;
    let external = f.temp.path().join("outside.wav");
    fs::copy(f.media.join("CD1/image.wav"), &external)?;
    let loose = std::sync::Arc::new(library_core::library::Track::file(external.clone()));
    let detached = f.store.resolve(&[loose])?[0].get();
    let catalog = f.store.catalog_instance()?;
    let track = f.tracks[0];
    let row = f
        .store
        .rows(library_core::store::Scope::Library(None), &[track])?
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
    let mix = f.store.create_playlist(
        "Mixed",
        &library_core::store::TrackId::from_keys(&[detached, track]),
    )?;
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
    let disk = Connection::open(f.profile.join(analysis_core::schema::FILE_NAME))?;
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
    let retained = crate::analysis::musical_analysis::PinnedStream::retained(
        &mut pin,
        &c,
        &row.track.source,
        &|| true,
    )?
    .context("Detached audio should still match its retained stream")?;
    assert!(c.overview(&retained.track(&row.track)?)?.is_some());
    drop(pin);
    assert!(c.playback_overview(registered_key, &target).is_err());
    assert_eq!(jobs()?.1, 1);
    Ok(())
}
