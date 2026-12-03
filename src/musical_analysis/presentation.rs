//! Product wording and scoped commands shared by the table and request panel.
use super::observation;
use analysis_core::{Output, Scope, TrackRequest};
use gpui_kit::{
    component::{
        WindowExt,
        menu::{PopupMenu, PopupMenuItem},
        notification::Notification,
    },
    *,
};

pub(crate) fn product(output: Output) -> &'static str {
    match output {
        Output::SpectralPreview => "Waveform preview",
        Output::WaveformOverview => "Waveform overview",
        Output::SpectralSummary => "Spectral summary",
        Output::RegionalStems => "Regional center / residual",
    }
}

pub(crate) fn scope_name(scope: &Scope) -> String {
    match scope {
        Scope::Track(id) => format!("Track {id}"),
        Scope::Region {
            recording,
            first,
            end,
        } => format!("Track {recording} · frames {first}–{end}"),
        Scope::Selection(ids) => format!("{} selected tracks", ids.len()),
        Scope::Disc(id) => format!("CD {id}"),
        Scope::Release(id) => format!("Release {id}"),
        Scope::Playlist(id) => format!("Playlist {id}"),
        Scope::Collection(id) => format!("Collection {id}"),
        Scope::Library => "Entire library".into(),
        Scope::BoundMembers => "Submitted tracks".into(),
    }
}

pub(crate) fn state_name(state: &str) -> &'static str {
    match state {
        "resolving" => "Resolving",
        "queued" => "Queued",
        "paused" => "Paused",
        "running" => "Preparing",
        "fulfilled" => "Completed",
        "outdated" => "Outdated",
        "unavailable" => "Unavailable",
        "failed" => "Failed",
        "canceled" => "Canceled",
        _ => "Waiting",
    }
}

pub(crate) fn state(request: &TrackRequest, paused: bool) -> &str {
    let state = match (&request.member, request.sealed, request.control.as_str()) {
        (_, false, "canceled") => "canceled",
        (_, false, "paused") => "paused",
        (_, false, _) if request.resolution_error.is_some() => "failed",
        (_, false, _) => "resolving",
        (Some(m), _, _) => m.activity.state.as_str(),
        _ => "waiting",
    };
    if paused && matches!(state, "resolving" | "queued" | "running") {
        "paused"
    } else {
        state
    }
}

pub(crate) fn progress(r: &TrackRequest, paused: bool) -> Option<(u64, u64, &'static str)> {
    if state(r, paused) != "running" {
        return None;
    }
    let member = r.member.as_ref()?;
    let unit = member.work.as_ref()?.progress_unit?;
    let total = member.activity.total.filter(|&n| n > 0)?;
    Some((member.activity.completed.min(total), total, unit))
}

#[derive(Clone)]
pub(crate) enum TargetScope {
    Catalog(Scope),
    Album { album: i64, release: bool },
}

#[derive(Clone)]
pub(crate) struct Preparation {
    pub catalog: [u8; 16],
    pub target: TargetScope,
    pub name: String,
}

impl Preparation {
    pub fn program(
        catalog: Option<[u8; 16]>,
        page: &crate::collection::Page,
        name: String,
    ) -> Option<(Self, &'static str)> {
        use crate::collection::{DiscId, Page};
        let (album, release, label) = match page {
            Page::Disc(DiscId::Library(id)) => (*id, false, "Prepare Entire CD"),
            Page::Release(DiscId::Library(id)) => (*id, true, "Prepare Entire Release"),
            _ => return None,
        };
        Some((
            Self {
                catalog: catalog?,
                target: TargetScope::Album { album, release },
                name,
            },
            label,
        ))
    }
    pub fn submit(&self, output: Output, next: bool, w: &mut Window, cx: &mut App) {
        self.request(Some(output), next, w, cx);
    }

    pub fn analyze_all(&self, w: &mut Window, cx: &mut App) {
        self.request(None, false, w, cx);
    }

    fn request(&self, output: Option<Output>, next: bool, w: &mut Window, cx: &mut App) {
        let task = observation::admit(self.clone(), output, next, cx);
        let name = self.name.clone();
        w.spawn(cx, async move |cx| {
            let notice = match task.await {
                Ok(_) => Notification::new()
                    .id::<Preparation>()
                    .message(format!(
                        "Requested {} for {name}.",
                        output
                            .map_or("all analysis products", product)
                            .to_lowercase()
                    ))
                    .placement(Anchor::BottomLeft)
                    .autohide(true),
                Err(error) => Notification::error(format!("Could not prepare {name}. {error:#}")),
            };
            let _ = cx.update(|w, cx| w.push_notification(notice, cx));
        })
        .detach();
    }

    pub fn menu(&self, menu: PopupMenu, title: String, w: &mut Window, cx: &mut App) -> PopupMenu {
        let choices = self.clone();
        let submenu = PopupMenu::build(w, cx, move |mut menu, _, _| {
            let all = choices.clone();
            menu = menu
                .item(
                    PopupMenuItem::new("Analyze All")
                        .on_click(move |_, w, cx| all.analyze_all(w, cx)),
                )
                .separator();
            for output in analysis_core::TRACK_PRODUCTS {
                let target = choices.clone();
                menu = menu.item(
                    PopupMenuItem::new(product(output))
                        .on_click(move |_, w, cx| target.submit(output, false, w, cx)),
                );
            }
            menu.separator().item(
                PopupMenuItem::new("Prepare Preview Next")
                    .on_click(move |_, w, cx| choices.submit(Output::SpectralPreview, true, w, cx)),
            )
        });
        menu.item(PopupMenuItem::submenu(title, submenu))
    }
}
