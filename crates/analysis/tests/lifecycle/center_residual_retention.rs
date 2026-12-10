use super::{audio, submit, wait};
use analysis_core::{ArtifactState, BoundSource, Control, Coordinator, Limits, Output, Target};
use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;

const CENTER_RESIDUAL: Output = Output::CenterResidual;
const CHUNK_BYTES: u64 = 4096 * 12;

fn limits(storage_bytes: u64) -> Limits {
    Limits {
        cache_bytes: 0,
        storage_bytes,
        ..Limits::default()
    }
}

fn payload_bytes(profile: &Path) -> Result<u64> {
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    let bytes: i64 = db.query_row(
        "SELECT coalesce((SELECT sum(length(data)) FROM center_residual_chunks),0)
              + coalesce((SELECT sum(length(data)) FROM artifacts),0)",
        [],
        |r| r.get(0),
    )?;
    Ok(bytes.try_into()?)
}

fn assert_evicted(c: &Coordinator, target: &Target, profile: &Path) -> Result<()> {
    assert_eq!(
        c.availability(target, CENTER_RESIDUAL)?.artifact,
        ArtifactState::Absent
    );
    assert!(c.center_residual_coverage(target)?.is_none());
    assert!(
        c.center_residual_chunk(target, target.interval().start)?
            .is_none()
    );
    assert_eq!(payload_bytes(profile)?, 0);
    Ok(())
}

#[test]
fn canceled_partial_region_reclaims_its_checkpoint_and_retries_from_the_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disc.au");
    audio(&path, 16000, 13)?;
    let source = BoundSource::open(&path, None)?;
    let target = source.frames(0, 8192)?;
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, limits(CHUNK_BYTES))?;
    let a = submit(&c, "A", 7, &target, CENTER_RESIDUAL)?;
    wait(&c, a, |s| s.failed == 1)?;
    let first = c.center_residual_chunk(&target, 0)?.unwrap().samples;
    assert_eq!(c.center_residual_coverage(&target)?, Some(0..4096));
    assert_eq!(payload_bytes(&profile)?, CHUNK_BYTES);
    c.control(a, Control::Pause)?;
    drop(c);

    let c = Coordinator::open(&profile, limits(CHUNK_BYTES * 2 + 64))?;
    assert_eq!(c.status(a)?.paused, 1);
    assert_eq!(c.center_residual_coverage(&target)?, Some(0..4096));
    c.control(a, Control::Cancel)?;
    assert_evicted(&c, &target, &profile)?;
    assert_eq!(c.status(a)?.canceled, 1);
    // The limit fits one finished region, so a stale charge also breaks retry.
    c.control(a, Control::Retry)?;
    wait(&c, a, |s| s.fulfilled == 1)?;
    assert_eq!(c.center_residual_chunk(&target, 0)?.unwrap().samples, first);
    assert_eq!(
        c.center_residual_coverage(&target)?,
        Some(target.interval())
    );
    Ok(())
}

#[test]
fn canceled_shared_member_keeps_history_while_the_last_owner_releases_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disc.au");
    audio(&path, 16000, 7)?;
    let target = BoundSource::open(&path, None)?.frames(0, 4096)?;
    let profile = dir.path().join("profile");
    let policies = limits(CHUNK_BYTES + 64);
    let c = Coordinator::open(&profile, policies)?;
    c.set_pressure(true);
    let a = submit(&c, "A", 7, &target, CENTER_RESIDUAL)?;
    let b = submit(&c, "B", 8, &target, CENTER_RESIDUAL)?;
    c.control(a, Control::Cancel)?;
    c.set_pressure(false);
    wait(&c, b, |s| s.fulfilled == 1)?;
    assert_eq!(c.status(a)?.canceled, 1);
    assert!(payload_bytes(&profile)? > CHUNK_BYTES);
    c.release(b)?;
    assert_evicted(&c, &target, &profile)?;
    drop(c);

    let c = Coordinator::open(&profile, policies)?;
    assert_eq!(c.status(a)?.canceled, 1);
    assert_evicted(&c, &target, &profile)?;
    c.control(a, Control::Retry)?;
    wait(&c, a, |s| s.fulfilled == 1)?;
    let lease = c.lease(&target, CENTER_RESIDUAL)?;
    c.release(a)?;
    assert_eq!(
        c.center_residual_coverage(&target)?,
        Some(target.interval())
    );
    assert_eq!(
        c.availability(&target, CENTER_RESIDUAL)?.artifact,
        ArtifactState::Committed
    );
    drop(lease);
    assert_evicted(&c, &target, &profile)?;
    Ok(())
}
