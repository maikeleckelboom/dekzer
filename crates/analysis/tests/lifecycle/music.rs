use super::*;

#[test]
fn explicit_music_survives_restart_and_chapters_are_distinct() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("shared.au");
    audio(&path, 32000 * 7, 42)?;
    let source = BoundSource::open(&path, None)?;
    let first = source.frames(0, 96001)?;
    let second = source.frames(96001, 224000)?;
    let profile = dir.path().join("profile");
    let coordinator = Coordinator::open(&profile, Default::default())?;
    assert!(!analysis_core::TRACK_PRODUCTS.contains(&Output::Music));
    assert!(coordinator.music(&first)?.is_none());
    coordinator.set_paused(true)?;
    let a = submit(&coordinator, "a", 1, &first, Output::Music)?;
    let b = submit(&coordinator, "b", 2, &second, Output::Music)?;
    coordinator.set_paused(false)?;
    for request in [a, b] {
        wait(&coordinator, request, |s| s.fulfilled == 1)?;
    }
    let product = coordinator.music(&first)?.unwrap();
    assert_eq!(product.range.end.0, 96001);
    assert_eq!(coordinator.music(&second)?.unwrap().range.start.0, 96001);
    assert!(coordinator.music(&source.frames(0, 224000)?)?.is_none());
    drop(coordinator);
    let reopened = Coordinator::open(&profile, Default::default())?;
    assert_eq!(reopened.music(&first)?.unwrap(), product);
    let reused = submit(&reopened, "reuse", 3, &first, Output::Music)?;
    wait(&reopened, reused, |s| s.fulfilled == 1)?;
    audio(&path, 32000 * 7, 43)?;
    let changed = BoundSource::open(&path, None)?.frames(0, 96001)?;
    assert!(reopened.music(&changed)?.is_none());
    Ok(())
}

#[test]
fn budgets_replay_and_music_summary_recover_from_corrupt_evidence() -> Result<()> {
    use analysis_core::Performance;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("physical.au");
    audio(&path, 32000 * 5, 11)?;
    let source = media_core::VerifiedSource::open(&path)?;
    let rev = source.audio_revision();
    let catalog = CatalogPreview::new(rev.scheme(), *rev.as_bytes(), CueSpan::default());
    let target = Target::bind(&path, None, CueSpan::default())?;
    let profile = dir.path().join("journal");
    let limits = Limits {
        cpu_lanes: 6,
        io_lanes: 3,
        ..Default::default()
    };
    let c = Coordinator::open(&profile, limits)?;
    assert_eq!(c.worker_budget(), 1);
    assert_eq!(
        c.change_performance(Some(Performance::Quiet), Performance::Maximum)?,
        Performance::Quiet
    );
    assert!((1..=3).contains(&c.worker_budget()));
    assert!(
        c.change_performance(Some(Performance::Balanced), Performance::Quiet)
            .is_err()
    );
    let request = submit(&c, "music", 1, &target, Output::Music)?;
    wait(&c, request, |s| s.fulfilled == 1)?;
    let inspect = |c: &Coordinator| -> Result<_> {
        Ok(c.observe_summary(CATALOG, &[(1, Some(catalog.clone()))])?
            .data
            .remove(0)
            .music)
    };
    assert_eq!(inspect(&c)?.unwrap().binding, target.music_identity()?);
    let before = c.music(&target)?.unwrap();
    drop(c);
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    db.execute(
        "UPDATE artifacts SET data=zeroblob(length(data)) WHERE product=5",
        [],
    )?;
    drop(db);
    let c = Coordinator::open_with_pressure(&profile, limits, true)?;
    assert_eq!(
        c.change_performance(Some(Performance::Maximum), Performance::Quiet)?,
        Performance::Maximum
    );
    assert_eq!(c.worker_budget(), 1);
    assert!(c.music(&target).is_err());
    c.set_pressure(false);
    wait(&c, request, |s| s.fulfilled == 1)?;
    assert_eq!(c.music(&target)?.unwrap(), before);
    assert!(inspect(&c)?.is_some());
    Ok(())
}
