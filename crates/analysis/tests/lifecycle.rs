use analysis_core::{
    BoundSource, Control, Coordinator, CueSpan, Limits, Member, Output, RequestId, Status, Target,
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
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
            recording: r,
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
        [7, 7, 9].map(|recording| Member {
            recording,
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
    let transient = c.lease(&target, Output::SpectralPreview)?;
    drop(transient);
    assert_eq!(c.status(batch)?.queued, 2);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    wait(&c, batch, |s| s.fulfilled == 2)?;
    assert_eq!(c.status(id)?.canceled, 1);
    let preview = c.preview(&target)?.unwrap();
    assert!(preview.columns(64)?.all(|c| c.rgb.is_some()));
    let bands = c.preview_powers(&target)?.unwrap();
    assert!(!bands.powers.is_empty());
    assert!(bands.powers.iter().all(|v| v.is_finite() && *v >= 0.));
    assert!(c.overview(&target)?.is_none());
    assert_eq!(c.activity(batch, None, 1)?[0].attempt, 1);
    c.release(batch)?;
    fs::remove_file(&media)?;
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
        recording: i as i64,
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
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(id, Control::Retry)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    drop(c);
    let db = Connection::open(profile.join("analysis.sqlite3"))?;
    db.execute("UPDATE artifacts SET data=zeroblob(length(data))", [])?;
    drop(db);
    let c = Coordinator::open(&profile, Default::default())?;
    assert!(c.preview(&target).is_err());
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert!(c.preview(&target)?.is_some());
    Ok(())
}

#[test]
fn regional_model_exposes_committed_chunks_and_resumes_after_partial_storage_failure() -> Result<()>
{
    let d = tempfile::tempdir()?;
    let path = d.path().join("stems.au");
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
    let id = submit(&c, "region", 3, &target, Output::RegionalStems)?;
    wait(&c, id, |s| s.failed == 1)?;
    assert_eq!(c.stem_coverage(&target)?, Some(16000..16384));
    let before = c.stem_chunk(&target, 16000)?.unwrap().samples;
    assert!(c.stem_chunk(&target, 16384)?.is_none());
    assert!(c.activity(id, None, 1)?[0].completed > 1);
    drop(c);
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(id, Control::Retry)?;
    wait(&c, id, |s| s.fulfilled == 1)?;
    assert_eq!(c.stem_coverage(&target)?, Some(target.interval()));
    assert_eq!(before, c.stem_chunk(&target, 16000)?.unwrap().samples);
    let mut at = 16000;
    while let Some(chunk) = c.stem_chunk(&target, at)? {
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
fn short_visible_work_finishes_while_a_longer_decode_keeps_its_attempt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let long_path = dir.path().join("mix.au");
    let short_path = dir.path().join("single.au");
    audio(&long_path, 3_000_000, 1)?;
    audio(&short_path, 8000, 3)?;
    let long = Target::bind(&long_path, None, CueSpan::default())?;
    let short = Target::bind(&short_path, None, CueSpan::default())?;
    let c = Coordinator::open(&dir.path().join("profile"), Default::default())?;
    let request = submit(&c, "long mix", 3, &long, Output::SpectralPreview)?;
    wait(&c, request, |s| s.running == 1)?;
    let lease = c.lease(&short, Output::SpectralPreview)?;
    let _ = lease.wait_preview(&|| true)?;
    let long_status = c.status(request)?;
    assert_eq!(long_status.running, 1, "{long_status:?}");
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
    let db = Connection::open(profile.join("analysis.sqlite3"))?;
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
    Connection::open(profile.join("analysis.sqlite3"))?
        .execute_batch("DROP TRIGGER fail_second")?;
    let c = Coordinator::open(&profile, Default::default())?;
    c.control(full, Control::Retry)?;
    wait(&c, full, |s| s.fulfilled == 1)?;
    assert_eq!(c.status(compact)?.fulfilled, 1);
    Ok(())
}
