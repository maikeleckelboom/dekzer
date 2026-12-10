use super::*;
use analysis_core::ArtifactState;

#[test]
fn shared_preview_fulfills_offline_summary_after_cancellation_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("summary.au");
    // Include a short final bin in the expected duration-weighted result.
    audio(&path, 17311, 42)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let profile = dir.path().join("profile");
    let limits = Limits {
        cache_bytes: 0,
        ..Default::default()
    };
    let c = Coordinator::open(&profile, limits)?;
    let preview = submit(&c, "prerequisite", 8, &target, Output::SpectralPreview)?;
    wait(&c, preview, |s| s.fulfilled == 1)?;
    let powers = c.preview_powers(&target)?.unwrap();
    c.set_pressure(true);
    let canceled = submit(&c, "first consumer", 8, &target, Output::SpectralSummary)?;
    let survivor = submit(&c, "second consumer", 8, &target, Output::SpectralSummary)?;
    c.control(canceled, Control::Cancel)?;
    c.control(survivor, Control::Pause)?;
    c.release(preview)?;
    assert!(c.preview(&target)?.is_some());
    drop(c);
    fs::remove_file(path)?;
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    db.execute(
        "UPDATE jobs SET state='running', attempt=1 WHERE engine='spectral-summary'",
        [],
    )?;
    let c = Coordinator::open(&profile, limits)?;
    assert_eq!(c.status(survivor)?.paused, 1);
    c.control(survivor, Control::Resume)?;
    wait(&c, survivor, |s| s.fulfilled == 1)?;
    assert_eq!(c.activity(survivor, None, 1)?[0].attempt, 2);
    assert_eq!(c.status(canceled)?.canceled, 1);
    let summary = c.spectral_summary(&target)?.unwrap();
    for (band, &actual) in summary.mean_powers.iter().enumerate() {
        let expected = powers
            .powers
            .chunks_exact(powers.bands_per_bin)
            .enumerate()
            .map(|(i, bin)| {
                let remaining = 17311 - i as u64 * powers.frames_per_bin;
                f64::from(bin[band]) * remaining.min(powers.frames_per_bin) as f64
            })
            .sum::<f64>()
            / 17311.;
        assert_eq!(actual, expected as f32);
    }
    drop(c);
    let c = Coordinator::open(&profile, limits)?;
    assert_eq!(c.spectral_summary(&target)?, Some(summary));
    assert!(c.preview(&target)?.is_none());
    let counts: (i64, i64, i64) = db.query_row(
        "SELECT count(*),sum(attempt),count(DISTINCT computation)
        FROM jobs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(counts, (2, 3, 2));
    Ok(())
}

#[test]
fn dependent_request_retries_an_unavailable_prerequisite() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("input.au");
    audio(&path, 9103, 41)?;
    let target = Target::bind(&path, None, CueSpan::default())?;
    let c = Coordinator::open(&dir.path().join("profile"), Default::default())?;
    fs::remove_file(&path)?;
    let request = submit(&c, "summary", 4, &target, Output::SpectralSummary)?;
    wait(&c, request, |s| s.unavailable == 1)?;
    assert!(
        c.activity(request, None, 1)?[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("Prerequisite")
    );
    audio(&path, 9103, 41)?;
    c.control(request, Control::Retry)?;
    wait(&c, request, |s| s.fulfilled == 1)?;
    Ok(())
}

#[test]
fn summary_computation_binds_both_prerequisite_identity_and_content() -> Result<()> {
    use sha2::{Digest, Sha256};
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.au");
    audio(&path, 8000, 29)?;
    let t = Target::bind(&path, None, CueSpan::default())?;
    let seed = d.path().join("seed");
    let c = Coordinator::open(&seed, Default::default())?;
    let preview = submit(&c, "evidence", 4, &t, Output::SpectralPreview)?;
    wait(&c, preview, |s| s.fulfilled == 1)?;
    drop(c);
    // Compare independent databases with the same target and a real committed
    // preview. Vary one field of the input manifest at a time before claiming.
    let key =
        |name: &str, change_identity: bool, change_content: bool| -> Result<([u8; 32], [u8; 32])> {
            let profile = d.path().join(name);
            fs::create_dir(&profile)?;
            let file = profile.join(analysis_core::schema::FILE_NAME);
            fs::copy(seed.join(analysis_core::schema::FILE_NAME), &file)?;
            let db = Connection::open(file)?;
            if change_identity {
                db.execute("UPDATE jobs SET computation=zeroblob(32)", [])?;
            }
            if change_content {
                let mut data: Vec<u8> =
                    db.query_row("SELECT data FROM artifacts", [], |row| row.get(0))?;
                let start = data.len() - 4;
                let power = f32::from_le_bytes(data[start..].try_into()?);
                data[start..].copy_from_slice(&(power + 1.).to_le_bytes());
                let digest: [u8; 32] = Sha256::digest(&data).into();
                db.execute(
                    "UPDATE artifacts SET digest=?,data=?",
                    rusqlite::params![digest, data],
                )?;
            }
            let c = Coordinator::open(&profile, Default::default())?;
            let req = submit(&c, "derive", 4, &t, Output::SpectralSummary)?;
            wait(&c, req, |s| s.fulfilled == 1)?;
            Ok(db.query_row(
                "SELECT key,computation FROM jobs WHERE engine='spectral-summary'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        };
    let (recipe, original) = key("original", false, false)?;
    for (name, identity, content) in [
        ("changed producer computation", true, false),
        ("changed bytes", false, true),
    ] {
        let (plan, concrete) = key(name, identity, content)?;
        assert_eq!(plan, recipe);
        assert_ne!(concrete, original);
    }
    Ok(())
}

#[test]
fn reactivated_summary_completes_its_missing_input_and_preserves_a_shared_output() -> Result<()> {
    for control in [Control::Resume, Control::Retry] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.au");
        let interrupt = matches!(control, Control::Resume);
        audio(&path, if interrupt { 3_000_000 } else { 17311 }, 28)?;
        let target = Target::bind(&path, None, CueSpan::default())?;
        let c = Coordinator::open(&dir.path().join("profile"), Default::default())?;
        c.set_pressure(!interrupt);
        let summary = submit(&c, "summary", 7, &target, Output::SpectralSummary)?;
        let input = || c.availability(&target, Output::SpectralPreview);
        let wait_for_input_state = |state: &str| -> Result<()> {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let seq = c.sequence();
                let evidence = input()?;
                ensure!(
                    evidence.artifact == ArtifactState::Absent,
                    "Prerequisite already finished"
                );
                if evidence.work_state.as_deref() == Some(state) {
                    return Ok(());
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                ensure!(!remaining.is_zero(), "Expected {state}, got {evidence:?}");
                c.wait_for_change(seq, remaining)?;
            }
        };
        if interrupt {
            wait_for_input_state("running")?;
        }
        c.control(summary, Control::Pause)?;
        wait_for_input_state("queued")?;
        assert_eq!(c.status(summary)?.paused, 1);

        let overview = submit(
            &c,
            "independent overview",
            7,
            &target,
            Output::WaveformOverview,
        )?;
        c.set_pressure(false);
        wait(&c, overview, |s| s.fulfilled == 1)?;
        let original = c.overview(&target)?.unwrap();
        assert_eq!(input()?.artifact, ArtifactState::Absent);
        assert_eq!(input()?.work_state.as_deref(), Some("ready"));
        c.set_pressure(true);
        c.control(summary, control)?;
        assert_eq!(
            input()?.work_state.as_deref(),
            Some("queued"),
            "{control:?}"
        );
        assert_eq!(c.status(overview)?.fulfilled, 1);
        c.set_pressure(false);
        wait(&c, summary, |s| s.fulfilled == 1)?;
        assert!(c.spectral_summary(&target)?.is_some());
        assert_eq!(c.status(overview)?.fulfilled, 1);
        assert_eq!(c.overview(&target)?.unwrap(), original);
    }
    Ok(())
}
