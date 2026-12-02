//! The Artwork panel: a release's artwork beside other work. It follows the
//! playing release, changing only when playback reaches another release so
//! a booklet being read stays put, or keeps a release the listener chose.
pub(crate) mod viewer;

use super::{Home, Instances, PaneContent, PanelType, Services};
use crate::{
    artwork::subject::{self, Request},
    player::{Player, PlayerEvent},
};
use gpui_kit::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::rc::Rc;
pub(crate) use viewer::{ArtworkViewer, Chrome, Pin, Start, ViewerEvent};

pub static TYPE: PanelType = PanelType {
    key: "dekzer.artwork",
    title: "Artwork",
    instances: Instances::Multiple,
    home: Home::Trailing,
    minimum_content: size(200., 160.),
    build: |services, record, window, cx| {
        Rc::new(cx.new(|cx| ArtworkPanel::new(services, record.state(), window, cx)))
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// A release kept instead of following playback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<Pin>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    slideshow: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    interval: Option<u64>,
}

pub(crate) struct ArtworkPanel {
    player: Entity<Player>,
    pub(crate) viewer: Entity<ArtworkViewer>,
    /// Kept instead of the playing release.
    pinned: bool,
    _subscriptions: Vec<Subscription>,
}

impl ArtworkPanel {
    fn new(
        services: &Services,
        settings: Settings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let viewer = cx.new(|cx| {
            let mut viewer = ArtworkViewer::new(Chrome::Panel, &services.catalog, cx);
            if let Some(interval) = settings.interval.filter(|s| viewer::INTERVALS.contains(s)) {
                viewer.interval = interval;
            }
            viewer
        });
        let subscriptions = vec![
            cx.subscribe(&services.player, |panel: &mut Self, _, e, cx| {
                if matches!(e, PlayerEvent::TrackChanged | PlayerEvent::StateChanged) {
                    panel.follow_playback(cx);
                }
            }),
            cx.subscribe(
                &viewer,
                |panel: &mut Self, _, e: &ViewerEvent, cx| match e {
                    ViewerEvent::Follow(follow) => panel.set_following(*follow, cx),
                    ViewerEvent::Changed => cx.notify(),
                    ViewerEvent::Close | ViewerEvent::ShowInPanel(_) => {}
                },
            ),
        ];
        let mut panel = Self {
            player: services.player.clone(),
            viewer,
            pinned: false,
            _subscriptions: subscriptions,
        };
        match settings.pinned {
            Some(pin) => panel.pin(pin, cx),
            None => panel.set_following(true, cx),
        }
        if settings.slideshow {
            panel.viewer.update(cx, |v, cx| v.set_slideshow(true, cx));
        }
        panel
    }

    /// Keep a release the listener chose, starting at an image.
    pub(crate) fn pin(&mut self, pin: Pin, cx: &mut Context<Self>) {
        self.pinned = true;
        self.viewer.update(cx, |v, cx| {
            v.set_follow(Some(false), cx);
            let start = pin.path.clone().map_or(Start::Front, Start::Path);
            v.open(Request::Subject(pin.subject), pin.title, start, cx);
        });
        cx.notify();
    }

    fn set_following(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.pinned = !follow;
        self.viewer
            .update(cx, |v, cx| v.set_follow(Some(follow), cx));
        if follow {
            self.follow_playback(cx);
        }
        cx.notify();
    }

    /// Show the playing release. Another track of the same release keeps the
    /// image shown, so reading the booklet survives the next track.
    fn follow_playback(&mut self, cx: &mut Context<Self>) {
        if self.pinned {
            return;
        }
        let track = self.player.read(cx).status.track.clone();
        self.viewer.update(cx, |v, cx| {
            let Some(track) = track else {
                if v.has_release() || v.title().is_empty() {
                    v.clear("Play a release to see its artwork.", cx);
                }
                return;
            };
            if subject::anchor(&track).is_some_and(|folder| v.holds(folder)) {
                return;
            }
            let title = if track.album.is_empty() {
                track.title.clone()
            } else {
                track.album.clone()
            };
            v.open(
                Request::Track { track, scope: None },
                title,
                Start::Front,
                cx,
            );
        });
    }

    fn settings(&self, cx: &App) -> Settings {
        let viewer = self.viewer.read(cx);
        Settings {
            pinned: self.pinned.then(|| viewer.pin()).flatten(),
            slideshow: viewer.slideshow(),
            interval: Some(viewer.interval).filter(|i| *i != viewer::DEFAULT_INTERVAL),
        }
    }
}

impl Render for ArtworkPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.viewer.clone())
    }
}

impl PaneContent for Entity<ArtworkPanel> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).viewer.read(cx).focus_handle()
    }
    fn title(&self, _: &App) -> SharedString {
        TYPE.title.into()
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        serde_json::to_value(self.read(cx).settings(cx)).unwrap_or_default()
    }
    fn set_presented(&self, presented: bool, cx: &mut App) {
        let viewer = self.read(cx).viewer.clone();
        viewer.update(cx, |v, cx| v.set_presented(presented, cx));
    }
    fn watch(&self, cx: &mut Context<super::Pane>) -> Vec<Subscription> {
        let viewer = self.read(cx).viewer.clone();
        vec![cx.subscribe(&viewer, |_, _, e: &ViewerEvent, cx| {
            if matches!(e, ViewerEvent::Changed | ViewerEvent::Follow(_)) {
                cx.emit(super::PaneEvent::Changed);
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::subject::Subject;

    #[test]
    fn a_kept_release_and_slideshow_round_trip_and_defaults_stay_unwritten() {
        let fresh = Settings::default();
        assert_eq!(serde_json::to_value(&fresh).unwrap(), serde_json::json!({}));
        let kept = Settings {
            pinned: Some(Pin {
                subject: Subject::Catalog(7),
                title: "Thunderdome VI".into(),
                path: Some("Covers/Inlay page 3-4.jpg".into()),
            }),
            slideshow: true,
            interval: Some(20),
        };
        let value = serde_json::to_value(&kept).unwrap();
        assert_eq!(serde_json::from_value::<Settings>(value).unwrap(), kept);
        // Damaged state falls back to following playback.
        assert_eq!(
            serde_json::from_value::<Settings>(serde_json::json!({"pinned": 3}))
                .unwrap_or_default(),
            fresh
        );
    }
}
