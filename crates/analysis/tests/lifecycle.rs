#[path = "lifecycle/center_residual_retention.rs"]
mod center_residual_retention;
#[path = "lifecycle/dependencies.rs"]
mod dependencies;
#[path = "lifecycle/golden_products.rs"]
mod golden_products;
#[path = "lifecycle/music.rs"]
mod music;
#[path = "lifecycle/preservation.rs"]
mod preservation;

use analysis_core::{
    ArtifactState, BoundSource, CatalogPreview, Control, Coordinator, CueSpan, Limits, Member,
    Output, RequestId, Scope, Status, TRACK_OBSERVATION_WINDOW, Target, TrackKey,
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const CATALOG: [u8; 16] = [1; 16];
fn audio(path: &Path, frames: u32, seed: u32) -> Result<()> {
    let mut f = std::io::BufWriter::new(File::create(path)?);
    f.write_all(b".snd")?;
    for field in [24, frames * 4, 3, 32000, 2] {
        f.write_all(&field.to_be_bytes())?;
    }
    for n in 0..frames {
        for stride in [23, 317] {
            let v = ((n.wrapping_mul(stride) + seed) % 32767) as i16;
            f.write_all(&v.to_be_bytes())?;
        }
    }
    f.flush()?;
    Ok(())
}
fn submit(c: &Coordinator, token: &str, r: i64, t: &Target, o: Output) -> Result<RequestId> {
    c.submit(
        token,
        CATALOG,
        [Member {
            track: r,
            target: t.clone(),
        }],
        o,
    )
}
fn wait(c: &Coordinator, id: RequestId, test: impl Fn(&Status) -> bool) -> Result<Status> {
    let start = Instant::now();
    loop {
        let s = c.status(id)?;
        if test(&s) {
            return Ok(s);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "Timed out: {s:?}, {:?}",
            c.activity(id, None, 8)?
        );
        thread::sleep(Duration::from_millis(8));
    }
}
#[test]
fn severe_memory_pressure_preserves_committed_overviews_and_defers_new_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chapters.au");
    audio(&path, 96000, 1)?;
    let source = BoundSource::open(&path, None)?;
    let first = source.frames(0, 48000)?;
    let second = source.frames(48000, 96000)?;
    drop(source);
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, Limits::default())?;
    let id = submit(&c, "first", 1, &first, Output::WaveformOverview)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    let page = c.overview(&first)?.unwrap();
    drop(c);

    let c = Coordinator::open(&profile, Limits::default())?;
    c.simulate_available_memory(Some(128 << 20));
    assert_eq!(c.worker_budget(), 0);
    assert!(c.try_reserve_waveform(32 << 20)?.is_none());
    let pending = submit(&c, "second", 2, &second, Output::WaveformOverview)?;
    let offline = dir.path().join("offline.au");
    fs::rename(&path, &offline)?;
    assert_eq!(c.overview(&first)?, Some(page.clone()));
    assert!(c.overview(&second)?.is_none());
    assert_eq!(c.status(pending)?.fulfilled, 0);
    fs::rename(offline, path)?;
    c.simulate_available_memory(None);
    wait(&c, pending, |s| s.fulfilled == 1)?;
    assert_eq!(c.overview(&first)?, Some(page));
    assert!(c.overview(&second)?.is_some());
    Ok(())
}

#[test]
fn older_work_remains_visible_and_pause_survives_pressure_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("track.au");
    audio(&path, 96000, 1)?;
    let source = media_core::VerifiedSource::open(&path)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let revision = CatalogPreview::new(
        source.audio_revision().scheme(),
        *source.audio_revision().as_bytes(),
        CueSpan::default(),
    );
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    c.pause_background()?;
    let old = submit(&c, "earlier", 7, &target, Output::SpectralSummary)?;
    let lease = c.playback_overview(
        TrackKey {
            catalog: CATALOG,
            track: 7,
        },
        &target,
    )?;
    let newer = submit(&c, "newer", 7, &target, Output::WaveformOverview)?;
    wait(&c, newer, |s| s.fulfilled == 1)?;
    drop(lease);
    let preview = submit(&c, "older-preview", 7, &target, Output::SpectralPreview)?;
    for i in 0..5 {
        submit(
            &c,
            &format!("new-overview-{i}"),
            7,
            &target,
            Output::WaveformOverview,
        )?;
    }
    let observed = c.observe_tracks(CATALOG, &[7], None, 4)?.data.remove(0);
    assert!(
        observed
            .requests
            .iter()
            .all(|r| r.output == Output::WaveformOverview)
    );
    assert!(observed.products.iter().any(|r| r.request == old));
    assert!(observed.products.iter().any(|r| r.request == preview));
    c.release(preview)?;
    c.set_pressure(true);
    c.set_pressure(false);
    let inspect = |c: &Coordinator| -> Result<_> {
        Ok(c.observe_summary(CATALOG, &[(7, Some(revision.clone()))])?
            .data
            .remove(0))
    };
    let row = inspect(&c)?;
    assert!(row.paused);
    assert_eq!(row.lead.unwrap().request, old);
    assert!(row.retained.contains(&Output::WaveformOverview));
    assert_eq!(c.activity(old, None, 1)?[0].attempt, 0);
    c.set_parallel(true)?;
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    assert!(c.paused() && c.observe_global(None)?.data.parallel);
    c.release(newer)?;
    assert!(inspect(&c)?.retained.contains(&Output::WaveformOverview));
    c.set_paused(false)?;
    wait(&c, old, |s| s.fulfilled == 1)?;
    assert!(inspect(&c)?.retained.contains(&Output::SpectralSummary));
    Ok(())
}

#[test]
fn promoted_request_admits_its_missing_input_before_ordinary_backlog() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let c = Coordinator::open(
        dir.path(),
        Limits {
            chapter_window: 1,
            ..Default::default()
        },
    )?;
    c.set_pressure(true);
    let mut ids = Vec::new();
    for i in 1..=6 {
        let path = dir.path().join(format!("{i}.au"));
        audio(&path, 16000, i)?;
        let target = Target::bind(&path, None, CueSpan::default())?;
        let output = if i == 6 {
            Output::SpectralSummary
        } else {
            Output::SpectralPreview
        };
        ids.push(submit(
            &c,
            &format!("track-{i}"),
            i.into(),
            &target,
            output,
        )?);
    }
    let next = ids[5];
    c.prioritize(next)?;
    c.set_pressure(false);
    for id in ids {
        wait(&c, id, |s| s.fulfilled == 1)?;
    }
    let db = Connection::open(dir.path().join(analysis_core::schema::FILE_NAME))?;
    let first: i64 = db.query_row("SELECT job FROM artifacts ORDER BY id LIMIT 1", [], |r| {
        r.get(0)
    })?;
    let prerequisite:i64=db.query_row("SELECT d.prerequisite FROM members m JOIN job_dependencies d ON d.job=m.job WHERE m.request=?",[next.0],|r|r.get(0))?;
    assert_eq!(first, prerequisite);
    assert_eq!(
        db.query_row("SELECT next_request FROM execution_policy", [], |r| r
            .get::<_, Option<i64>>(0))?,
        None
    );
    Ok(())
}

#[test]
fn shared_requests_leases_and_catalog_generations_survive_restart() -> Result<()> {
    let d = tempfile::tempdir()?;
    let media = d.path().join("disc.au");
    audio(&media, 96000, 1)?;
    let target = Target::bind(&media, None, CueSpan::default())?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    assert!(Coordinator::open(&profile, Default::default()).is_err());
    c.set_pressure(true);
    let id = submit(&c, "playlist-1", 7, &target, Output::SpectralPreview)?;
    let members = || {
        [7, 7, 9].map(|track| Member {
            track,
            target: target.clone(),
        })
    };
    let batch = c.submit("selection", CATALOG, members(), Output::SpectralPreview)?;
    assert_eq!(
        batch,
        c.submit("selection", CATALOG, members(), Output::SpectralPreview)?
    );
    assert!(submit(&c, "selection", 11, &target, Output::SpectralPreview).is_err());
    let other = c.submit("selection", [2; 16], members(), Output::SpectralPreview)?;
    assert_ne!(other, batch);
    c.control(id, Control::Cancel)?;
    let transient = c.lease(&target, Output::WaveformOverview)?;
    let lease_only = c.lease(&target, Output::SpectralSummary)?;
    let sequence = c.sequence();
    let global = c.observe_global(None)?;
    assert_eq!(global.sequence, sequence);
    assert_eq!(global.data.presentation_leases, 2);
    assert_eq!(global.data.requests.len(), 3);
    assert_eq!(
        global
            .data
            .member_counts
            .iter()
            .map(|c| c.members)
            .sum::<u64>(),
        5
    );
    assert_eq!(
        global.data.work_counts.iter().map(|c| c.jobs).sum::<u64>(),
        2
    );
    assert_eq!(
        global
            .data
            .work_counts
            .iter()
            .map(|c| c.needed_jobs)
            .sum::<u64>(),
        2
    );

    let tracks = c.observe_tracks(CATALOG, &[7, 9, 99], None, 1)?.data;
    assert_eq!(tracks[0].requests[0].request, batch);
    assert_eq!(tracks[0].next_before, Some(batch));
    assert_eq!(tracks[1].next_before, None);
    assert!(tracks[2].requests.is_empty());
    let job = |observed: &analysis_core::TrackObservation| {
        observed.requests[0]
            .member
            .as_ref()
            .unwrap()
            .work
            .as_ref()
            .unwrap()
            .job
    };
    assert_eq!(job(&tracks[0]), job(&tracks[1]));
    let older = &c.observe_tracks(CATALOG, &[7], Some(batch), 1)?.data[0];
    assert_eq!(older.requests[0].request, id);
    assert_eq!(
        older.requests[0].member.as_ref().unwrap().activity.state,
        "canceled"
    );
    let foreign = &c.observe_tracks([2; 16], &[7], None, 1)?.data[0];
    assert_eq!(foreign.requests[0].request, other);
    assert_eq!(job(foreign), job(&tracks[0]));
    assert!(c.observe_request(CATALOG, other, None).is_err());
    assert!(
        c.observe_tracks(CATALOG, &[7; TRACK_OBSERVATION_WINDOW + 1], None, 1)
            .is_err()
    );
    assert_eq!(
        c.sequence(),
        sequence,
        "metadata reads disclose no new demand"
    );

    drop(transient);
    drop(lease_only);
    let work = c.observe_global(None)?.data;
    assert_eq!(work.presentation_leases, 0);
    assert_eq!(work.work_counts.iter().map(|c| c.jobs).sum::<u64>(), 1);
    let pending = c.begin_scope(
        "pending",
        CATALOG,
        Scope::Track(17),
        Output::SpectralPreview,
    )?;
    c.resolution_error(pending, "The collection is unavailable")?;
    let missing = &c.observe_tracks(CATALOG, &[17], None, 1)?.data[0].requests[0];
    assert_eq!(missing.request, pending.id);
    assert!(missing.member.is_none());
    assert!(missing.resolution_error.is_some());
    c.release(pending.id)?;
    let replacement = c.begin_scope(
        "replacement",
        CATALOG,
        Scope::Track(17),
        Output::SpectralPreview,
    )?;
    assert_ne!(replacement.id, pending.id);
    assert_eq!(
        c.observe_tracks(CATALOG, &[17], None, 1)?.data[0].requests[0].request,
        replacement.id
    );
    assert_eq!(c.status(batch)?.queued, 2);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    wait(&c, batch, |s| s.fulfilled == 2)?;
    assert_eq!(c.status(id)?.canceled, 1);
    let request = c.observe_request(CATALOG, batch, None)?.data;
    assert_eq!(request.status.fulfilled, 2);
    assert_eq!(request.members.len(), 2);
    assert!(
        request
            .members
            .iter()
            .all(|m| m.artifact == ArtifactState::Committed)
    );
    assert!(
        request
            .members
            .iter()
            .all(|m| m.work.as_ref().unwrap().progress_unit
                == Some(Output::SpectralPreview.engine().progress_unit))
    );
    assert_eq!(
        c.observe_tracks(CATALOG, &[17], None, 1)?.data[0].requests[0].request,
        replacement.id
    );
    let preview = c.preview(&target)?.unwrap();
    assert!(preview.columns(64)?.all(|c| c.rgb.is_some()));
    let bands = c.preview_powers(&target)?.unwrap();
    assert!(!bands.powers.is_empty());
    assert!(bands.powers.iter().all(|v| v.is_finite() && *v >= 0.));
    assert!(c.overview(&target)?.is_none());
    assert_eq!(c.activity(batch, None, 1)?[0].attempt, 1);
    c.release(batch)?;
    // Publication precedes the worker's next claim, which releases its
    // verification pin. Windows denies deletion while that pin is live.
    // Require the file to actually go away without restarting the executor.
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Err(error) = fs::remove_file(&media) {
        if !cfg!(windows) || error.raw_os_error() != Some(32) || Instant::now() >= deadline {
            return Err(error.into());
        }
        thread::sleep(Duration::from_millis(8));
    }
    let warm = submit(&c, "offline retained", 20, &target, Output::SpectralPreview)?;
    assert_eq!(c.status(warm)?.fulfilled, 1);
    assert_eq!(c.status(other)?.fulfilled, 2);
    assert_eq!(c.activity(warm, None, 1)?[0].attempt, 1);
    Ok(())
}

#[test]
fn same_stamp_replacement_is_outdated_and_unavailable_can_retry() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("disc.au");
    audio(&path, 8000, 1)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    let modified = fs::metadata(&path)?.modified()?;
    let c = Coordinator::open(&d.path().join("profile"), Default::default())?;
    c.set_pressure(true);
    let old = submit(&c, "before edit", 1, &t, Output::SpectralPreview)?;
    audio(&path, 8000, 19)?;
    File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    c.set_pressure(false);
    wait(&c, old, |s| s.outdated == 1)?;
    assert!(c.preview(&t)?.is_none());
    let fresh = Target::bind(&path, None, CueSpan::default())?;
    c.set_pressure(true);
    let id = submit(&c, "after edit", 1, &fresh, Output::SpectralPreview)?;
    let moved = d.path().join("moved.au");
    fs::rename(&path, &moved)?;
    c.set_pressure(false);
    wait(&c, id, |s| s.unavailable == 1)?;
    let relocated = Target::bind(&moved, None, CueSpan::default())?;
    let lease = c.lease(&relocated, Output::SpectralPreview)?;
    let _ = lease.wait_preview(&|| true)?;
    assert_eq!(wait(&c, id, |s| s.fulfilled == 1)?.failed, 0);
    Ok(())
}

#[test]
fn chapter_shared_decode_matches_independent_stereo_measurement() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("cue.au");
    audio(&path, 96000, 122)?;
    let bound = BoundSource::open(&path, None)?;
    let intervals = [(0, 79), (79, 171), (171, 225)];
    let targets = intervals.map(|(start, end)| {
        bound
            .target(CueSpan {
                start,
                end: Some(end),
            })
            .unwrap()
    });
    let c = Coordinator::open(&d.path().join("profile"), Limits::default())?;
    c.set_pressure(true);
    let members = targets.iter().enumerate().map(|(i, target)| Member {
        track: i as i64,
        target: target.clone(),
    });
    let id = c.submit("release", CATALOG, members, Output::WaveformOverview)?;
    c.set_pressure(false);
    wait(&c, id, |s| s.fulfilled == 3)?;
    for (i, t) in targets.iter().enumerate() {
        let a = c.overview(t)?.unwrap();
        let other = Coordinator::open(&d.path().join(i.to_string()), Default::default())?;
        let one = submit(&other, "chapter", 1, t, Output::WaveformOverview)?;
        wait(&other, one, |s| s.fulfilled == 1)?;
        assert_eq!(a, other.overview(t)?.unwrap());
    }
    fs::remove_file(path)?;
    let lease = c.lease(&targets[1], Output::SpectralPreview)?;
    let _ = lease.wait_preview(&|| true)?; // Derive from the full measurement while offline.
    Ok(())
}

#[test]
fn committed_catalog_previews_share_a_copy_and_survive_an_offline_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cue.au");
    let profile = dir.path().join("profile");
    audio(&path, 32000, 18)?;
    let span = CueSpan {
        start: 5,
        end: Some(31),
    };
    let binding = BoundSource::open(&path, None)?;
    let explicit = Target::bind(&path, Some(binding.stream_id()), span)?;
    let default = binding.target(span)?;
    let revision = media_core::VerifiedSource::open(&path)?.audio_revision();
    let key = CatalogPreview::new(revision.scheme(), *revision.as_bytes(), span);
    let altered_span = CatalogPreview::new(
        revision.scheme(),
        *revision.as_bytes(),
        CueSpan { start: 6, ..span },
    );
    let coordinator = Coordinator::open(&profile, Limits::default())?;
    let request = submit(
        &coordinator,
        "explicit",
        1,
        &explicit,
        Output::SpectralPreview,
    )?;
    wait(&coordinator, request, |s| s.fulfilled == 1)?;
    assert!(
        coordinator
            .catalog_previews(std::slice::from_ref(&key), &|| true)?
            .0[0]
            .is_none()
    );
    let lease = coordinator.lease(&default, Output::SpectralPreview)?;
    let expected = lease.wait_preview(&|| true)?.encode();
    drop(lease);
    drop(coordinator);
    let modified = fs::metadata(&path)?.modified()?;
    audio(&path, 32000, 193)?;
    File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    let replacement = media_core::VerifiedSource::open(&path)?.audio_revision();
    let changed = CatalogPreview::new(replacement.scheme(), *replacement.as_bytes(), span);
    fs::remove_file(path)?;

    let budget = Limits {
        cache_bytes: 0,
        ..Limits::default()
    };
    let coordinator = Coordinator::open(&profile, budget)?;
    let keys = [key.clone(), key.clone(), altered_span, changed];
    let (previews, reads) = coordinator.catalog_previews(&keys, &|| true)?;
    assert_eq!(reads.products, 1);
    assert_eq!(reads.resident_hits, 1);
    let first = previews[0].as_ref().unwrap();
    assert_eq!(first.encode(), expected);
    assert!(std::sync::Arc::ptr_eq(first, previews[1].as_ref().unwrap()));
    assert!(previews[2..].iter().all(Option::is_none));
    assert!(std::sync::Arc::ptr_eq(
        first,
        &coordinator.resident_preview(&key).unwrap()
    ));
    assert_eq!(coordinator.activity(request, None, 1)?[0].attempt, 1);
    coordinator.release(request)?;
    assert!(coordinator.preview(&default)?.is_none());
    assert!(std::sync::Arc::ptr_eq(
        first,
        &coordinator.resident_preview(&key).unwrap()
    ));
    drop(coordinator);
    let reopened = Coordinator::open(&profile, budget)?;
    assert!(reopened.catalog_previews(&[key], &|| true)?.0[0].is_none());
    Ok(())
}

#[test]
fn rejected_publication_preserves_requests_and_corrupt_payload_is_withdrawn() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("short.au");
    audio(&path, 14000, 1)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(
        &profile,
        Limits {
            storage_bytes: 2,
            cache_bytes: 0,
            ..Limits::default()
        },
    )?;
    let id = submit(&c, "retained", 1, &target, Output::SpectralPreview)?;
    wait(&c, id, |s| s.failed == 1)?;
    assert!(c.preview(&target)?.is_none());
    let other_path = d.path().join("waiting.au");
    audio(&other_path, 12000, 42)?;
    let other = Target::bind(&other_path, None, CueSpan::default())?;
    let waiting = submit(&c, "waiting", 2, &other, Output::SpectralPreview)?;
    assert!(c.observe_workloads()?.data.storage_blocked);
    drop(c);
    // Capacity pressure and queued demand survive a process restart.
    let c = Coordinator::open(
        &profile,
        Limits {
            storage_bytes: 2,
            cache_bytes: 0,
            ..Default::default()
        },
    )?;
    assert!(c.observe_workloads()?.data.storage_blocked);
    assert_eq!(c.activity(waiting, None, 1)?[0].attempt, 0);
    c.set_storage_budget(2 << 20)?;
    wait(&c, waiting, |s| s.fulfilled == 1)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert!(!c.observe_workloads()?.data.storage_blocked);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(id, Control::Retry)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    drop(c);
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    db.execute("UPDATE artifacts SET data=zeroblob(length(data))", [])?;
    drop(db);
    let c = Coordinator::open(&profile, Default::default())?;
    c.set_pressure(true);
    assert_eq!(
        c.observe_request(CATALOG, id, None)?.data.members[0].artifact,
        ArtifactState::Committed,
        "status projects committed metadata before a payload verification"
    );
    let audio = media_core::VerifiedSource::open(&path)?.audio_revision();
    let key = CatalogPreview::new(audio.scheme(), *audio.as_bytes(), CueSpan::default());
    assert!(c.catalog_previews(&[key], &|| true)?.0[0].is_none());
    assert_eq!(
        c.observe_request(CATALOG, id, None)?.data.members[0].artifact,
        ArtifactState::Absent
    );
    c.set_pressure(false);
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert!(c.preview(&target)?.is_some());
    Ok(())
}

#[test]
fn center_residual_exposes_committed_chunks_and_resumes_after_partial_storage_failure() -> Result<()>
{
    let d = tempfile::tempdir()?;
    let path = d.path().join("center_residual.au");
    audio(&path, 65000, 1)?;
    let target = BoundSource::open(&path, None)?.frames(16000, 38221)?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(
        &profile,
        Limits {
            storage_bytes: 20000,
            cache_bytes: 0,
            ..Limits::default()
        },
    )?;
    let id = submit(&c, "region", 3, &target, Output::CenterResidual)?;
    wait(&c, id, |s| s.failed == 1)?;
    let observed = c.observe_request(CATALOG, id, None)?;
    assert_eq!(observed.data.members[0].artifact, ArtifactState::Partial);
    assert_eq!(observed.data.members[0].activity.state, "failed");
    assert!(!observed.data.members[0].activity.available);
    assert_eq!(c.center_residual_coverage(&target)?, Some(16000..16384));
    let before = c.center_residual_chunk(&target, 16000)?.unwrap().samples;
    assert!(c.center_residual_chunk(&target, 16384)?.is_none());
    assert!(c.activity(id, None, 1)?[0].completed > 1);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(id, Control::Retry)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert_eq!(
        c.center_residual_coverage(&target)?,
        Some(target.interval())
    );
    assert_eq!(
        before,
        c.center_residual_chunk(&target, 16000)?.unwrap().samples
    );
    let mut at = 16000;
    while let Some(chunk) = c.center_residual_chunk(&target, at)? {
        assert_eq!(chunk.frames.start, at);
        for (frame, [center, l, r]) in chunk.frames.clone().zip(chunk.samples) {
            for (stride, residual) in [(23, l), (317, r)] {
                let input = (((frame * stride + 1) % 32767) as f32) / 32768.;
                assert!((center + residual - input).abs() < 2e-6);
            }
        }
        at = chunk.frames.end;
    }
    assert_eq!(at, target.interval().end);
    Ok(())
}

#[test]
fn active_shared_pass_releases_revoked_interval_and_finishes_its_sibling() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Membership(AtomicBool);
    impl analysis_core::LibraryMembership for Membership {
        fn contains(&self, key: TrackKey) -> Result<bool> {
            Ok(key.track != 1 || self.0.load(Ordering::Acquire))
        }
        fn admits(
            &self,
            key: TrackKey,
            _: &Target,
            _: Option<std::ops::Range<u64>>,
        ) -> Result<bool> {
            self.contains(key)
        }
        fn includes_source(&self, _: &Path) -> Result<bool> {
            Ok(true)
        }
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("shared.au");
    let end = 12_000_000;
    audio(&path, end, 2)?;
    let source = BoundSource::open(&path, None)?;
    let policy = Arc::new(Membership(AtomicBool::new(true)));
    let c = Coordinator::open_with_membership(
        dir.path(),
        || Ok(Default::default()),
        true,
        policy.clone(),
    )?;
    let long = submit(
        &c,
        "first chapter",
        1,
        &source.frames(0, u64::from(end) - 8000)?,
        Output::WaveformOverview,
    )?;
    let short = submit(
        &c,
        "last chapter",
        2,
        &source.frames(u64::from(end) - 8000, u64::from(end))?,
        Output::WaveformOverview,
    )?;
    let db = Connection::open(dir.path().join(analysis_core::schema::FILE_NAME))?;
    let first_job: i64 =
        db.query_row("SELECT job FROM members WHERE request=?", [long.0], |r| {
            r.get(0)
        })?;
    // Reclamation may delete the revoked job before the independent reader
    // sees the sibling finish. Keep its final counters in this fixture.
    db.execute_batch(
        "CREATE TABLE reclaimed_jobs(id INTEGER PRIMARY KEY, completed INTEGER, attempt INTEGER);
         CREATE TRIGGER observe_reclaimed_job BEFORE DELETE ON jobs BEGIN
            INSERT INTO reclaimed_jobs VALUES(OLD.id, OLD.completed, OLD.attempt);
         END;",
    )?;
    c.set_pressure(false);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let seq = c.sequence();
        let started = db.query_row(
            "SELECT state='running' AND completed>0 FROM jobs WHERE id=?",
            [first_job],
            |r| r.get::<_, bool>(0),
        )?;
        if started {
            break;
        }
        ensure!(Instant::now() < deadline, "Shared decoder never advanced");
        c.wait_for_change(seq, Duration::from_millis(20))?;
    }
    policy.0.store(false, Ordering::Release);
    wait(&c, long, |s| s.unavailable == 1)?;
    wait(&c, short, |s| s.fulfilled == 1)?;
    let (processed, attempts, artifacts): (i64, i64, i64) = db.query_row(
        "WITH observed AS (SELECT id,completed,attempt FROM jobs UNION ALL SELECT * FROM reclaimed_jobs)
         SELECT completed, (SELECT sum(attempt) FROM observed), (SELECT count(*) FROM artifacts)
         FROM observed WHERE id=?",
        [first_job],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert!(
        processed < i64::from(end) - 8000,
        "Revoked chapter ran to completion"
    );
    assert_eq!((attempts, artifacts), (2, 1));
    Ok(())
}

#[test]
fn short_visible_work_finishes_while_a_longer_decode_keeps_its_attempt() -> Result<()> {
    // Publication order is durable even if the long job finishes before the
    // observer wakes. Only the short lease and the requested long job exist.
    fn short_first(profile: &Path, long: RequestId) -> Result<bool> {
        let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
        Ok(db.query_row(
            "SELECT job <> (SELECT job FROM members WHERE request=?) FROM artifacts ORDER BY id LIMIT 1",
            [long.0], |row| row.get(0),
        )?)
    }

    let dir = tempfile::tempdir()?;
    let long_path = dir.path().join("mix.au");
    let short_path = dir.path().join("single.au");
    // Cross multiple 150 ms progress boundaries in an optimized build.
    audio(&long_path, 12_000_000, 1)?;
    audio(&short_path, 8000, 3)?;
    let long = Target::bind(&long_path, None, CueSpan::default())?;
    let short = Target::bind(&short_path, None, CueSpan::default())?;
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    let request = submit(&c, "long mix", 3, &long, Output::SpectralPreview)?;
    wait(&c, request, |s| s.running == 1)?;
    let lease = c.lease(&short, Output::SpectralPreview)?;
    let _ = lease.wait_preview(&|| true)?;
    assert!(short_first(&profile, request)?);
    assert_eq!(c.activity(request, None, 1)?[0].attempt, 1);
    c.control(request, Control::Cancel)?;
    let sibling = BoundSource::open(&long_path, None)?.frames(0, 8000)?;
    let profile = dir.path().join("shared cue profile");
    let c = Coordinator::open(&profile, Default::default())?;
    c.set_pressure(true);
    let request = submit(&c, "whole disc", 3, &long, Output::SpectralPreview)?;
    let lease = c.lease(&sibling, Output::SpectralPreview)?;
    c.set_pressure(false);
    let _ = lease.wait_preview(&|| true)?;
    assert!(short_first(&profile, request)?);
    wait(&c, request, |s| s.running + s.fulfilled == 1)?;
    assert_eq!(c.activity(request, None, 1)?[0].attempt, 1);
    c.control(request, Control::Cancel)?;

    Ok(())
}

#[test]
fn interrupted_attempt_recovers_and_mid_commit_failure_publishes_neither_product() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("single.au");
    audio(&path, 8000, 55)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    c.set_pressure(true);
    let compact = submit(&c, "compact", 1, &target, Output::SpectralPreview)?;
    let full = submit(&c, "full", 1, &target, Output::WaveformOverview)?;
    drop(c);
    // Simulate process death after claiming and a fault in the second insert.
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    db.execute(
        "UPDATE jobs SET state='running',attempt=4,completed=177",
        [],
    )?;
    db.execute_batch(
        "CREATE TRIGGER fail_second BEFORE INSERT ON artifacts WHEN new.product=2
        BEGIN SELECT RAISE(ABORT,'Injected disk failure'); END;",
    )?;
    drop(db);
    let c = Coordinator::open(&profile, Default::default())?;
    wait(&c, full, |s| s.failed == 1)?;
    assert_eq!(c.activity(full, None, 1)?[0].attempt, 5);
    assert_eq!(c.status(compact)?.failed, 1);
    assert!(c.preview(&target)?.is_none() && c.overview(&target)?.is_none());
    drop(c);
    Connection::open(profile.join(analysis_core::schema::FILE_NAME))?
        .execute_batch("DROP TRIGGER fail_second")?;
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(full, Control::Retry)?;
    wait(&c, full, |s| s.fulfilled == 1)?;
    assert_eq!(c.status(compact)?.fulfilled, 1);
    Ok(())
}

#[test]
fn lossy_chapters_use_sequential_pcm_across_batches_gaps_and_center_residual_resume() -> Result<()>
{
    use media_core::{MediaSource, StereoMix};
    use waveform_core::{
        Analyzer, FrameRange, SampleRate, Segment, SourceInfo, SourceKey,
        analysis::ChannelPower,
        thumbnail::{Appearance, ThumbnailKey},
    };
    let dir = tempfile::tempdir()?;
    let path = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run by cargo test"))
        .join("../media_core/tests/fixtures/edit.m4a")
        .canonicalize()?;
    let source = BoundSource::open(&path, None)?;
    let intervals = [1701..5932, 15667..20101, 19117..33000];
    let targets = intervals
        .clone()
        .map(|r| source.frames(r.start, r.end).unwrap());
    let mut reference = MediaSource::open(&path)?.reconstruct_while(None, 0, &|| true)?;
    let mut pcm = Vec::new();
    let mut mix = StereoMix::default();
    while let Some(block) = reference.next_block()? {
        mix.visit(block.layout, block.samples, |pair| pcm.push(pair))?;
    }
    let c = Coordinator::open(&dir.path().join("joined"), Default::default())?;
    c.set_pressure(true);
    let id = c.submit(
        "cue",
        CATALOG,
        targets.iter().enumerate().map(|(i, target)| Member {
            track: i as i64,
            target: target.clone(),
        }),
        Output::WaveformOverview,
    )?;
    c.set_pressure(false);
    wait(&c, id, |s| s.fulfilled == 3)?;
    for (range, target) in intervals.into_iter().zip(&targets) {
        let rate = SampleRate::new(source.sample_rate())?;
        let segment = Segment::new(
            SourceKey::new(1, 1),
            SourceInfo::new(rate, pcm.len() as u64)?,
            FrameRange::new(range.start, range.end)?,
        )?;
        let key = ThumbnailKey::new(segment, Appearance::Spectral(ChannelPower::Stereo))?;
        let mut analyzer = Analyzer::new(rate, &key.measurement())?;
        analyzer.push(&pcm[range.start as usize..range.end as usize])?;
        assert_eq!(c.overview(target)?.unwrap(), analyzer.finish()?);
        let one = Coordinator::open(
            &dir.path().join(range.start.to_string()),
            Default::default(),
        )?;
        let r = submit(&one, "solo", 1, target, Output::WaveformOverview)?;
        wait(&one, r, |s| s.fulfilled == 1)?;
        assert_eq!(one.overview(target)?.unwrap(), c.overview(target)?.unwrap());
    }
    let region = source.frames(16000, 35000)?;
    let profile = dir.path().join("center residual region");
    let limited = Coordinator::open(
        &profile,
        Limits {
            storage_bytes: 20000,
            cache_bytes: 0,
            ..Default::default()
        },
    )?;
    let id = submit(
        &limited,
        "center-residual",
        1,
        &region,
        Output::CenterResidual,
    )?;
    wait(&limited, id, |s| s.failed == 1)?;
    drop(limited);
    let resumed = Coordinator::open(&profile, Limits::default())?;
    resumed.control(id, Control::Retry)?;
    wait(&resumed, id, |s| s.fulfilled == 1)?;
    let mut pos = region.interval().start;
    while let Some(chunk) = resumed.center_residual_chunk(&region, pos)? {
        for (frame, [center, l, r]) in chunk.frames.clone().zip(chunk.samples) {
            let expected = pcm[frame as usize];
            assert!(
                (center + l - expected[0]).abs() < 2e-6 && (center + r - expected[1]).abs() < 2e-6
            );
        }
        pos = chunk.frames.end;
    }
    assert_eq!(pos, region.interval().end);
    Ok(())
}

#[test]
fn missing_or_damaged_middle_center_residual_chunk_withdraws_coverage_and_repairs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disc.au");
    audio(&path, 40000, 5)?;
    let target = BoundSource::open(&path, None)?.frames(16000, 34000)?;
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    let id = submit(&c, "center_residual", 1, &target, Output::CenterResidual)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    drop(c);
    for fault in [
        "DELETE FROM center_residual_chunks WHERE first=20480",
        "UPDATE center_residual_chunks SET data=zeroblob(length(data)) WHERE first=20480",
    ] {
        let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
        db.execute(fault, [])?;
        drop(db);
        let c = Coordinator::open(&profile, Default::default())?;
        c.set_pressure(true);
        assert_eq!(c.center_residual_coverage(&target)?, Some(16000..20480));
        assert!(c.center_residual_chunk(&target, 24576)?.is_none());
        assert_eq!(c.status(id)?.fulfilled, 0);
        c.set_pressure(false);
        wait(&c, id, |s| s.fulfilled == 1)?;
        assert_eq!(
            c.center_residual_coverage(&target)?,
            Some(target.interval())
        );
    }
    Ok(())
}

#[test]
fn incomplete_scope_is_fenced_across_restart_and_sealed_membership_is_immutable() -> Result<()> {
    use analysis_core::{ResolvedMember as M, Scope};
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.au");
    audio(&path, 8000, 7)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    let scope = Scope::Selection(vec![3, 1, 1, 2]);
    let first = c.begin_scope(
        "my selection",
        CATALOG,
        scope.clone(),
        Output::SpectralPreview,
    )?;
    let member = |track| {
        M::Bound(Member {
            track,
            target: t.clone(),
        })
    };
    c.append_page(first, &[member(1)])?;
    assert_eq!(c.status(first.id)?.resolving, 1);
    assert_eq!(c.activity(first.id, None, 1)?[0].attempt, 0);
    assert!(c.seal(first).is_err());
    c.resolution_error(first, "Catalog snapshot expired")?;
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    let known = c.requests(None, 10)?;
    assert_eq!(known.len(), 1);
    assert!(!known[0].sealed);
    assert_eq!(
        known[0].resolution_error.as_deref(),
        Some("Catalog snapshot expired")
    );
    assert_eq!(c.status(first.id)?.total, 0);
    assert!(c.append_page(first, &[member(1)]).is_err());
    let fresh = c.begin_scope(
        "my selection",
        CATALOG,
        scope.clone(),
        Output::SpectralPreview,
    )?;
    c.append_page(
        fresh,
        &[
            member(1),
            M::Unavailable {
                track: 2,
                detail: "Disconnected volume".into(),
            },
            M::Outdated {
                track: 3,
                detail: "Sheet changed".into(),
            },
        ],
    )?;
    assert!(c.append_page(fresh, &[member(4)]).is_err());
    c.seal(fresh)?;
    let s = wait(&c, fresh.id, |s| s.fulfilled == 1)?;
    assert!(s.sealed);
    assert_eq!((s.total, s.unavailable, s.outdated), (3, 1, 1));
    let missing = c.activity(fresh.id, Some(1), 1)?;
    assert!(!missing[0].bound && missing[0].work_state.is_none());
    assert_eq!(missing[0].state, "unavailable");
    assert!(
        c.begin_scope("my selection", CATALOG, scope, Output::SpectralPreview)?
            .sealed
    );
    assert!(c.append_page(fresh, &[member(4)]).is_err());
    assert!(c.reconcile_page(fresh.id, [5; 16], &[member(2)]).is_err());
    assert!(
        c.reconcile_page(fresh.id, CATALOG, &[member(2), member(4)])
            .is_err()
    );
    assert_eq!(c.status(fresh.id)?.unavailable, 1);
    let before_pause = c.request(fresh.id)?.generation;
    c.control(fresh.id, Control::Pause)?;
    assert!(
        c.reconcile_if_current(fresh.id, CATALOG, &[member(2)], before_pause)
            .is_err()
    );
    assert!(c.finish_retry(fresh.id, before_pause).is_err());
    assert_eq!(c.request(fresh.id)?.control, "paused");
    c.control(fresh.id, Control::Resume)?;
    c.reconcile_page(fresh.id, CATALOG, &[member(2), member(3)])?;
    assert_eq!(c.status(fresh.id)?.fulfilled, 3);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    assert_eq!(c.status(fresh.id)?.fulfilled, 3);
    assert_eq!(c.request(fresh.id)?.scope, Scope::Selection(vec![1, 2, 3]));
    Ok(())
}

#[test]
fn large_snapshot_pages_are_inert_until_sealed_and_counts_do_not_double_book_work() -> Result<()> {
    use analysis_core::{MEMBER_PAGE, ResolvedMember as M, Scope};
    let d = tempfile::tempdir()?;
    let path = d.path().join("disc.au");
    audio(&path, 9000, 7)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    let c = Coordinator::open(&d.path().join("profile"), Default::default())?;
    let library = c.begin_scope(
        "whole library",
        CATALOG,
        Scope::Library,
        Output::SpectralPreview,
    )?;
    for page in 0..8 {
        let entries = (0..MEMBER_PAGE)
            .map(|row| {
                let track = (page * MEMBER_PAGE + row) as i64;
                if row % 2 == 0 {
                    M::Bound(Member {
                        track,
                        target: t.clone(),
                    })
                } else {
                    M::Unavailable {
                        track,
                        detail: "Offline".into(),
                    }
                }
            })
            .collect::<Vec<_>>();
        c.append_page(library, &entries)?;
    }
    assert_eq!(c.status(library.id)?.resolving, (8 * MEMBER_PAGE) as u64);
    assert!(c.preview(&t)?.is_none());
    c.seal(library)?;
    let s = wait(&c, library.id, |s| s.fulfilled == (4 * MEMBER_PAGE) as u64)?;
    assert_eq!(s.unavailable, s.fulfilled);
    assert_eq!(c.activity(library.id, None, 1)?[0].attempt, 1);
    Ok(())
}

#[test]
fn separate_readers_observe_the_executor_and_limits_have_strict_profile_defaults() -> Result<()> {
    use analysis_core::AnalysisReader;
    let d = tempfile::tempdir()?;
    let profile = d.path().join("profile");
    assert!(AnalysisReader::open(&profile).is_err());
    assert!(!profile.exists());
    let limits: Limits = serde_json::from_str(r#"{"chapter_window":2}"#)?;
    assert_eq!(limits.chapter_window, 2);
    assert_eq!(limits.cache_bytes, Limits::default().cache_bytes);
    assert!(serde_json::from_str::<Limits>(r#"{"unknown_limit":1}"#).is_err());
    let c = Coordinator::open(&profile, limits)?;
    let reader = AnalysisReader::open(&profile)?;
    assert!(reader.requests(None, 10)?.is_empty());
    let path = d.path().join("disc.au");
    audio(&path, 8000, 7)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    c.set_pressure(true);
    let seq = c.sequence();
    let id = submit(&c, "explicit", 1, &t, Output::SpectralPreview)?;
    assert_ne!(seq, c.wait_for_change(seq, Duration::ZERO)?);
    assert_eq!(reader.status(id)?.queued, 1);
    assert_eq!(reader.request(id)?.token, "explicit");
    c.set_pressure(false);
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert!(reader.activity(id, None, 1)?[0].available);
    assert_eq!(
        reader.availability(&t, Output::SpectralPreview)?.artifact,
        analysis_core::ArtifactState::Committed
    );
    assert_eq!(
        c.availability(&t, Output::WaveformOverview)?.artifact,
        analysis_core::ArtifactState::Absent
    );
    drop(c);
    assert_eq!(reader.status(id)?.fulfilled, 1);
    Ok(())
}

#[test]
fn workload_counters_follow_binding_execution_reuse_and_release() -> Result<()> {
    use analysis_core::{ResolvedMember as M, Scope, WorkloadProgress};
    let d = tempfile::tempdir()?;
    let paths = (0..3)
        .map(|n| {
            let path = d.path().join(format!("track-{n}.au"));
            audio(&path, 6000, n)?;
            Target::bind(&path, None, CueSpan::default())
        })
        .collect::<Result<Vec<_>>>()?;
    let profile = d.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    let page = |library| -> Result<()> {
        let mut members = paths
            .iter()
            .enumerate()
            .map(|(n, t)| {
                M::Bound(Member {
                    track: n as i64 + 1,
                    target: t.clone(),
                })
            })
            .collect::<Vec<_>>();
        members.push(M::Unavailable {
            track: 9,
            detail: "Disconnected volume".into(),
        });
        c.append_page(library, &members)
    };
    let progress = |id: RequestId| -> Result<Option<WorkloadProgress>> {
        let o = c.observe_workloads()?.data;
        Ok(o.open
            .iter()
            .chain(&o.attention)
            .find(|w| w.request.id == id)
            .map(|w| w.progress))
    };
    c.set_paused(true)?;
    let library = c.admit_preparation("first", CATALOG, Scope::Library, None)?;
    // Repeating Analyze Library while it is underway names the same workload.
    assert_eq!(
        c.admit_preparation("again", CATALOG, Scope::Library, None)?
            .id,
        library.id
    );
    c.note_discovered(library, 4)?;
    assert_eq!(progress(library.id)?.unwrap().discovered, Some(4));
    assert_eq!(progress(library.id)?.unwrap().bound, 0);
    page(library)?;
    let bound = progress(library.id)?.unwrap();
    assert_eq!(bound.bound, 4);
    assert_eq!(
        (bound.tracks, bound.waiting, bound.results_total),
        (4, 4, 12)
    );
    c.seal(library)?;
    let sealed = progress(library.id)?.unwrap();
    assert_eq!(sealed.discovered, None);
    assert_eq!((sealed.waiting, sealed.attention, sealed.reused), (3, 1, 0));
    c.set_paused(false)?;
    let start = Instant::now();
    let done = loop {
        let o = c.observe_workloads()?.data;
        if o.open.is_empty() {
            break o;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(60),
            "Timed out: {o:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };
    let settled = &done.attention[0];
    assert_eq!(settled.request.id, library.id);
    // Each product is ready for the three available tracks of four.
    assert_eq!(
        settled
            .products
            .iter()
            .map(|p| (p.output, p.ready, p.total))
            .collect::<Vec<_>>(),
        analysis_core::TRACK_PRODUCTS
            .iter()
            .map(|&o| (o, 3, 4))
            .collect::<Vec<_>>()
    );
    let p = settled.progress;
    assert_eq!((p.tracks, p.complete, p.attention), (4, 3, 1));
    assert_eq!((p.results, p.results_total), (9, 12));
    let (problems, next) = c.observe_problems(library.id, None)?.data;
    assert_eq!(next, None);
    assert_eq!(problems.len(), 1);
    assert_eq!(
        (problems[0].key.track, problems[0].state.as_str()),
        (9, "unavailable")
    );

    // A later Analyze Library reuses every retained track.
    let second = c.admit_preparation("second", CATALOG, Scope::Library, None)?;
    assert_ne!(second.id, library.id);
    page(second)?;
    page(second)?; // A redelivered binding page is idempotent.
    c.seal(second)?;
    let reused = progress(second.id)?.unwrap();
    assert_eq!(
        (reused.reused, reused.complete, reused.attention),
        (3, 3, 1)
    );
    // A later catalog snapshot has independent ownership of its problems.
    let attention = c.observe_workloads()?.data.attention;
    assert_eq!(attention.len(), 2);
    assert_eq!(attention[0].request.id, second.id);
    // Dismissing problems cancels only missing products and keeps results.
    c.control(second.id, Control::Cancel)?;
    assert!(progress(second.id)?.is_none());
    assert_eq!(c.status(second.id)?.fulfilled, 3);

    // Restarting an unsealed workload discards its partial counts.
    let third = c.begin_all("third", CATALOG, Scope::Collection(4))?;
    page(third)?;
    assert_eq!(progress(third.id)?.unwrap().tracks, 4);
    let restarted = c.restart_resolution(&c.request(third.id)?)?;
    let empty = progress(third.id)?.unwrap();
    assert_eq!((empty.tracks, empty.results_total), (0, 0));
    page(restarted)?;
    c.release(third.id)?;
    assert!(progress(third.id)?.is_none());
    drop(c);

    // The counters are rebuilt from durable membership after a restart.
    let c = Coordinator::open(&profile, Default::default())?;
    // Dismissal leaves the independent unresolved workload discoverable.
    let o = c.observe_workloads()?.data;
    assert!(o.open.is_empty());
    assert_eq!(o.attention.len(), 1);
    assert_eq!(o.attention[0].request.id, library.id);
    assert_eq!(c.status(second.id)?.fulfilled, 3);
    Ok(())
}

#[test]
fn workload_pages_keep_totals_and_follow_the_inspected_request() -> Result<()> {
    use analysis_core::{
        FocusedWorkload, Scope, WORKLOAD_OBSERVATION_LIMIT as LIMIT, WorkloadQuery,
    };

    let d = tempfile::tempdir()?;
    let c = Coordinator::open(d.path(), Default::default())?;
    let mut open = Vec::new();
    let mut failures = Vec::new();
    for n in 0..=LIMIT {
        let scope = Scope::Playlist(n as i64);
        open.push(c.begin_all(&format!("open-{n}"), CATALOG, scope.clone())?);
        let failure = c.begin_all(&format!("failed-{n}"), CATALOG, scope)?;
        c.resolution_error(failure, "Playlist is unavailable")?;
        failures.push(failure.id);
    }
    let library = c.begin_all("library", CATALOG, Scope::Library)?;
    let inspected = open[LIMIT - 1];
    c.control(open[LIMIT].id, Control::Pause)?;
    let mut query = WorkloadQuery {
        focused: Some((CATALOG, inspected.id)),
        ..Default::default()
    };
    let first = c.observe_workload_page(query)?.data;
    assert_eq!((first.open_page.total, first.paused_total), (LIMIT + 2, 1));
    assert_eq!(first.attention_page.total, LIMIT + 1);
    assert_eq!((first.open.len(), first.attention.len()), (LIMIT, LIMIT));
    assert_eq!(first.library.unwrap().request.id, library.id);
    assert_eq!(first.open.last().unwrap().request.id, inspected.id);

    c.prioritize(library.id)?;
    let moved = c.observe_workload_page(query)?.data;
    assert_eq!(moved.open[0].request.id, library.id);
    assert!(moved.open.iter().all(|w| w.request.id != inspected.id));
    assert!(
        matches!(moved.focused, Some(FocusedWorkload::Open(w)) if w.request.id == inspected.id)
    );

    query.open_page = usize::MAX;
    query.attention_page = 1;
    let last = c.observe_workload_page(query)?.data;
    assert_eq!(last.open_page.index, 1);
    assert_eq!(
        last.open.iter().map(|w| w.request.id).collect::<Vec<_>>(),
        [inspected.id, open[LIMIT].id]
    );
    assert_eq!(last.attention.len(), 1);
    assert_eq!(last.attention[0].request.id, failures[0]);

    c.seal(inspected)?;
    assert!(matches!(
        c.observe_workload_page(query)?.data.focused,
        Some(FocusedWorkload::Settled)
    ));
    query.attention_page = 0;
    query.focused = Some((CATALOG, failures[0]));
    let failed = c.observe_workload_page(query)?.data;
    assert!(failed.attention.iter().all(|w| w.request.id != failures[0]));
    assert!(matches!(failed.focused, Some(FocusedWorkload::Attention(w))
        if w.request.resolution_error.as_deref() == Some("Playlist is unavailable")));
    query.focused = Some(([255; 16], failures[0]));
    assert!(c.observe_workload_page(query)?.data.focused.is_none());
    Ok(())
}

#[test]
fn parallel_preference_replay_checks_the_committed_value() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let c = Coordinator::open(dir.path(), Limits::default())?;
    let db = rusqlite::Connection::open(dir.path().join(analysis_core::schema::FILE_NAME))?;
    db.execute("UPDATE execution_policy SET parallel=1", [])?;
    assert!(c.change_parallel(Some(false), false).is_err());
    assert!(c.change_parallel(Some(true), false)?);
    assert!(
        !db.query_row("SELECT parallel FROM execution_policy", [], |r| r
            .get::<_, bool>(0))?
    );
    Ok(())
}

#[test]
fn storage_budget_changes_apply_to_later_reservations() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.au");
    audio(&path, 8000, 3)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    let limits = Limits::default();
    let c = Coordinator::open(&d.path().join("profile"), limits)?;
    assert_eq!(c.storage_budget(), limits.storage_bytes);
    assert!(c.set_storage_budget(limits.cache_bytes - 1).is_err());
    assert!(
        c.change_storage_budget(Some(0), limits.cache_bytes, |_| panic!(
            "conflict reached persistence"
        ))
        .is_err()
    );
    assert!(
        c.change_storage_budget(
            Some(limits.storage_bytes),
            limits.cache_bytes,
            |_| anyhow::bail!("disk full")
        )
        .is_err()
    );
    assert_eq!(c.storage_budget(), limits.storage_bytes);
    c.set_storage_budget(limits.cache_bytes)?;
    assert_eq!(c.storage_budget(), limits.cache_bytes);
    assert_eq!(limits.storage_bytes, analysis_core::UNLIMITED_STORAGE);
    c.set_storage_budget(analysis_core::UNLIMITED_STORAGE)?;
    let id = submit(&c, "one", 1, &t, Output::SpectralPreview)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert_eq!(
        c.observe_workloads()?.data.storage_budget,
        analysis_core::UNLIMITED_STORAGE
    );
    Ok(())
}

#[test]
fn disk_reserve_holds_before_decode_and_restart_recovers_without_a_payload_cap() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profile = dir.path().join("profile");
    let path = dir.path().join("track.au");
    audio(&path, 8000, 3)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let held = Coordinator::open(
        &profile,
        Limits {
            free_space_reserve_bytes: u64::MAX,
            ..Limits::default()
        },
    )?;
    let id = submit(&held, "held", 1, &target, Output::SpectralPreview)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !held.observe_workloads()?.data.drive_space_low {
        ensure!(
            Instant::now() < deadline,
            "Expected physical admission to hold"
        );
        thread::sleep(Duration::from_millis(8));
    }
    assert_eq!(held.status(id)?.queued, 1);
    assert_eq!(held.activity(id, None, 1)?[0].attempt, 0);
    drop(held);
    let recovered = Coordinator::open(&profile, Limits::default())?;
    wait(&recovered, id, |s| s.fulfilled == 1)?;
    assert_eq!(recovered.activity(id, None, 1)?[0].attempt, 1);
    assert!(!recovered.observe_workloads()?.data.drive_space_low);
    Ok(())
}

/// Run with `--release --ignored` to measure observation at library scale.
#[test]
#[ignore = "scale measurement"]
fn workload_observation_stays_cheap_for_a_fifty_thousand_track_library() -> Result<()> {
    use analysis_core::{MEMBER_PAGE, ResolvedMember as M, Scope};
    let tracks: usize = std::env::var("DEKZER_SCALE_TRACKS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(50_000);
    let d = tempfile::tempdir()?;
    let path = d.path().join("disc.au");
    audio(&path, tracks as u32 + 100, 7)?;
    // Every track gets its own interval, so each has its own jobs as in a
    // real library.
    let source = BoundSource::open(&path, None)?;
    let c = Coordinator::open(&d.path().join("profile"), Default::default())?;
    c.set_paused(true)?;
    let library = c.begin_all("library", CATALOG, Scope::Library)?;
    let start = Instant::now();
    let pages = tracks / MEMBER_PAGE + 1;
    for page in 0..pages {
        if page % (pages / 10).max(1) == 0 {
            eprintln!("page {page} of {pages}: {:?}", start.elapsed());
        }
        let entries = (page * MEMBER_PAGE..((page + 1) * MEMBER_PAGE).min(tracks))
            .map(|n| {
                Ok(if n % 10 == 0 {
                    M::Unavailable {
                        track: n as i64,
                        detail: "Offline".into(),
                    }
                } else {
                    M::Bound(Member {
                        track: n as i64,
                        target: source.frames(n as u64, n as u64 + 100)?,
                    })
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if !entries.is_empty() {
            c.append_page(library, &entries)?;
        }
    }
    let binding = start.elapsed();
    c.seal(library)?;
    let mut slowest = Duration::ZERO;
    for _ in 0..20 {
        let start = Instant::now();
        let o = c.observe_workloads()?.data;
        slowest = slowest.max(start.elapsed());
        let p = o.open[0].progress;
        assert_eq!(p.tracks, tracks as u64);
        assert_eq!(p.attention, tracks as u64 / 10);
    }
    let start = Instant::now();
    let problems = c.observe_problems(library.id, None)?.data.0;
    let problem_page = start.elapsed();
    assert_eq!(problems.len(), analysis_core::REQUEST_OBSERVATION_PAGE);
    drop(c);
    // Reopening recovers interrupted work and installs the observation
    // objects before the first request can be shown. The fastest of three
    // reopens is the least disturbed by other work on the machine.
    let mut reopen = Duration::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        let reopened = Coordinator::open(&d.path().join("profile"), Default::default())?;
        reopen = reopen.min(start.elapsed());
        drop(reopened);
    }
    let bytes = std::fs::metadata(
        d.path()
            .join("profile")
            .join(analysis_core::schema::FILE_NAME),
    )?
    .len();
    eprintln!(
        "binding {tracks} tracks: {binding:?}; slowest workload observation: {slowest:?}; problem page: {problem_page:?}; reopen: {reopen:?}; store {:.1} MiB",
        bytes as f64 / 1048576.
    );
    ensure!(slowest < Duration::from_millis(50), "{slowest:?}");
    Ok(())
}

#[test]
fn qualification_requires_every_current_member_binding_and_exact_product() -> Result<()> {
    use analysis_core::{AnalysisReader, ExpectedWorkload, ResolvedMember, TRACK_PRODUCTS};
    let temp = tempfile::tempdir()?;
    let profile = temp.path();
    let path = profile.join("source.au");
    audio(&path, 64000, 13)?;
    let source = BoundSource::open(&path, None)?;
    let members = || -> Result<Vec<Member>> {
        Ok(vec![
            Member {
                track: 1,
                target: source.frames(0, 32000)?,
            },
            Member {
                track: 2,
                target: source.frames(0, 32000)?,
            },
            Member {
                track: 3,
                target: source.frames(32000, 64000)?,
            },
        ])
    };
    let scope = Scope::Playlist(42);
    let c = Coordinator::open(profile, Default::default())?;
    let batch = c.begin_all("playlist", CATALOG, scope.clone())?;
    c.append_page(
        batch,
        &members()?
            .into_iter()
            .map(ResolvedMember::Bound)
            .collect::<Vec<_>>(),
    )?;
    c.seal(batch)?;
    for request in c.workload_requests(batch.id)? {
        wait(&c, request, |s| s.fulfilled == 3)?;
    }
    // A second, valid workload must never mask damage to the first.
    submit(
        &c,
        "extra",
        1,
        &members()?[0].target,
        Output::SpectralPreview,
    )?;
    let summary = submit(
        &c,
        "summary",
        1,
        &members()?[0].target,
        Output::SpectralSummary,
    )?;
    drop(c);
    let verify_summary = || {
        AnalysisReader::open(profile)?.verify_workload(
            summary,
            ExpectedWorkload {
                catalog: CATALOG,
                scope: &Scope::BoundMembers,
                products: &[Output::SpectralSummary],
                members: &members()?[..1],
                missing: None,
                dismissed: false,
            },
        )
    };
    let verify = |dismissed| {
        AnalysisReader::open(profile)?.verify_workload(
            batch.id,
            ExpectedWorkload {
                catalog: CATALOG,
                scope: &scope,
                products: &TRACK_PRODUCTS,
                members: &members()?,
                missing: None,
                dismissed,
            },
        )
    };
    let db = Connection::open(analysis_core::schema::database(profile))?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM artifacts", [], |r| r.get::<_, i64>(0))?,
        6
    );
    verify(false)?;
    assert!(verify(true).is_err());
    verify_summary()?;
    // Each destructive probe is committed for the separate read-only verifier.
    // Restore the pristine fixture after each one.
    drop(db);
    let original = fs::read(analysis_core::schema::database(profile))?;
    for change in [
        "DELETE FROM members WHERE request=1 AND track=1",
        "UPDATE members SET canceled=1 WHERE request=1 AND track=1",
        "UPDATE members SET job=(SELECT job FROM members WHERE request=1 AND track=3) WHERE request=1 AND track=1",
        "UPDATE requests SET catalog=zeroblob(16) WHERE id=2",
        "UPDATE requests SET sealed=0 WHERE id=2",
        "UPDATE requests SET generation=generation+1 WHERE id=2",
        "UPDATE requests SET product=3 WHERE id=2",
        "UPDATE requests SET control='canceled' WHERE id=2",
        "DELETE FROM request_batches WHERE request=2",
        "UPDATE jobs SET obsolete=1",
        "UPDATE jobs SET producer='retired'",
        "UPDATE jobs SET state='outdated'",
        "UPDATE jobs SET spec='{}'",
        "UPDATE jobs SET computation=zeroblob(32)",
        "UPDATE job_dependencies SET digest=zeroblob(32)",
        "UPDATE artifacts SET data=zeroblob(length(data)) WHERE product=1",
        "DELETE FROM artifacts WHERE product=2",
        "UPDATE artifacts SET digest=zeroblob(32) WHERE product=4",
        "UPDATE artifacts SET (data,digest)=(SELECT data,digest FROM artifacts WHERE product=4 ORDER BY id LIMIT 1) WHERE product=4",
    ] {
        let path = analysis_core::schema::database(profile);
        let db = Connection::open(&path)?;
        assert!(db.execute(change, [])? > 0);
        drop(db);
        assert!(verify(false).is_err(), "Accepted {change}");
        if change.contains("SET data=zeroblob") {
            assert!(verify_summary().is_err(), "Accepted corrupt summary input");
        }
        fs::write(path, &original)?;
        verify(false)?;
    }
    Ok(())
}
