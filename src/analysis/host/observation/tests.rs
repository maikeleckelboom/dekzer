use super::*;
use analysis_core::{ResolvedMember, TrackKey};
use gpui::AsyncApp;
use std::{cell::Cell, rc::Rc, time::Instant};

#[test]
fn passive_music_yields_without_publishing_a_partial_chapter_or_breaking_retries() {
    let profile = tempfile::tempdir().unwrap();
    let c = Coordinator::open(profile.path(), Default::default()).unwrap();
    let ticket = Ticket::default();
    let generation = ticket.next();
    c.set_pressure(true);
    let deferred = passive_music_read::<()>(&c, &ticket, generation, |_| panic!("started a read"));
    assert_eq!(deferred.unwrap(), None);
    c.set_pressure(false);
    let interrupted = passive_music_read(&c, &ticket, generation, |valid| {
        assert!(valid());
        c.set_pressure(true);
        assert!(!valid());
        c.set_pressure(false);
        assert!(!valid());
        Ok(1)
    });
    assert_eq!(interrupted.unwrap(), None);
    assert_eq!(
        passive_music_read(&c, &ticket, generation, |_| Ok(2)).unwrap(),
        Some(2)
    );
    assert!(
        passive_music_read::<()>(&c, &ticket, generation, |_| anyhow::bail!("read failed"))
            .is_err()
    );
    ticket.next();
    assert_eq!(
        passive_music_read::<()>(&c, &ticket, generation, |_| panic!("stale read")).unwrap(),
        None
    );
}

async fn ready(
    observer: &Entity<Observer>,
    cx: &mut AsyncApp,
    accept: impl Fn(&TrackObservation) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let observed = observer.update(cx, |observer, _| match observer.state() {
            State::Ready(snapshot) => match &snapshot.data {
                Snapshot::Tracks(tracks) => accept(&tracks[0]),
                _ => panic!("Expected track observation"),
            },
            State::Unavailable(reason) => panic!("{reason}"),
            _ => false,
        });
        if observed {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Track observation did not update"
        );
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    }
}

#[test]
#[ignore = "requires a private Windows desktop"]
fn track_observer_replacement_close_and_request_control_keep_their_owners() {
    audio_core::qualify_silently();
    let profile = tempfile::tempdir().unwrap();
    let store =
        library_core::store::Store::open(&profile.path().join(library_core::schema::FILE_NAME))
            .unwrap();
    let catalog = store.catalog_instance().unwrap();
    drop(store);
    let host = AnalysisHost::new(profile.path().to_owned());
    let coordinator = host.coordinator().unwrap().clone();
    let output = Output::SpectralPreview;
    let bulk = coordinator
        .begin_scope("bulk", catalog, Scope::Selection(vec![7, 9]), output)
        .unwrap();
    let members = [7, 9].map(|track| ResolvedMember::Unavailable {
        track,
        detail: "No available media".into(),
    });
    coordinator.append_page(bulk, &members).unwrap();
    coordinator.seal(bulk).unwrap();
    let foreign = coordinator
        .begin_scope("foreign", [0; 16], Scope::Track(9), output)
        .unwrap();
    let finished = Rc::new(Cell::new(false));
    let verified = finished.clone();
    gpui_kit::application().run(move |app| {
        app.set_global(host);
        let query = move |track| Query::Tracks {
            catalog,
            tracks: vec![track],
            before: None,
            page_size: 2,
        };
        let observer = Observer::open(query(7), app);
        observer.update(app, |observer, cx| observer.replace(query(9), cx));
        app.spawn(async move |cx| {
            ready(&observer, cx, |track| {
                assert_eq!(
                    track.key.track, 9,
                    "A recycled observer published the previous track"
                );
                assert_eq!(track.requests.len(), 1);
                track.requests[0].request == bulk.id
            })
            .await;

            let key = TrackKey { catalog, track: 9 };
            let task = cx.update(|app| submit_track(key, "from cell".into(), output, app));
            let single = task.await.unwrap();
            ready(&observer, cx, |track| track.requests[0].request == single).await;
            assert_eq!(coordinator.request(single).unwrap().scope, Scope::Track(9));
            assert_eq!(coordinator.request(bulk.id).unwrap().control, "active");

            observer.update(cx, |observer, cx| {
                observer.replace(query(7), cx);
                observer.stop(cx);
            });
            let info = coordinator.request(single).unwrap();
            let other = coordinator.request(foreign.id).unwrap();
            let pause =
                cx.update(|app| control_request(info.catalog, info.id, RequestAction::Pause, app));
            pause.await.unwrap();
            let wrong_catalog = cx
                .update(|app| control_request(info.catalog, other.id, RequestAction::Cancel, app));
            assert!(wrong_catalog.await.is_err());
            assert_eq!(coordinator.request(foreign.id).unwrap().control, "active");
            assert_eq!(coordinator.request(bulk.id).unwrap().control, "active");
            assert_eq!(coordinator.request(single).unwrap().control, "paused");
            observer.update(cx, |observer, _| {
                assert!(matches!(observer.state(), State::Idle))
            });
            let weak = observer.downgrade();
            cx.update(|cx| {
                drop(observer);
                assert!(weak.upgrade().is_none());
                verified.set(true);
                cx.quit();
            });
        })
        .detach();
    });
    assert!(finished.get());
}
