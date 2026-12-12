//! Analysis wording and scoped commands shared by track rows, menus and the
//! Analysis panel. Listeners see tracks and the music they chose, never
//! request numbers or storage diagnostics.
use super::observation;
use analysis_core::{Output, RequestInfo, Scope, TrackRequest, TrackSummary};
use gpui::prelude::FluentBuilder;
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
        Output::Music => "Beats and key",
        Output::CenterResidual => "Center / residual",
    }
}

pub(crate) fn individual(scope: &Scope) -> Option<i64> {
    match scope {
        Scope::Track(id) | Scope::Region { track: id, .. } => Some(*id),
        Scope::Selection(ids) if ids.len() == 1 => Some(ids[0]),
        _ => None,
    }
}

/// What a workload covers when the listener did not give it a name.
pub(crate) fn scope_noun(scope: &Scope) -> String {
    match scope {
        Scope::Track(_) | Scope::Region { .. } => "Track".into(),
        Scope::Selection(ids) if ids.len() == 1 => "Track".into(),
        Scope::Selection(ids) => format!("{} tracks", ids.len()),
        Scope::Disc(_) => "Disc".into(),
        Scope::Release(_) => "Release".into(),
        Scope::Playlist(_) => "Playlist".into(),
        Scope::Collection(_) => "Collection".into(),
        Scope::Library => "Library".into(),
        Scope::BoundMembers => "Tracks".into(),
    }
}

pub(crate) fn workload_name(request: &RequestInfo, label: Option<&str>) -> String {
    let name = label.map_or_else(|| scope_noun(&request.scope), str::to_owned);
    if request.batch.is_none() {
        format!("{name} · {}", product(request.output))
    } else {
        name
    }
}

/// A short reason a listener can act on. The stored diagnostic stays
/// available as the accessible description and tooltip.
pub(crate) fn problem(state: &str, detail: Option<&str>) -> &'static str {
    let detail = detail.unwrap_or_default();
    match state {
        _ if detail.contains(analysis_core::DRIVE_SPACE_LOW) => "Low disk space",
        _ if detail.contains(analysis_core::STORAGE_EXHAUSTED) => "Storage limit reached",
        "unavailable" => "File unavailable",
        "outdated" => "File changed",
        "canceled" => "Canceled",
        _ => "Could not be analyzed",
    }
}

/// The per-track state shown in the Analysis column and its inspector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TrackState {
    /// No product is retained and nothing is pending.
    NotAnalyzed,
    /// Some products are retained and nothing is pending.
    Partial,
    Analyzed,
    Waiting,
    Paused,
    /// The fraction of the current product, when its producer reports one.
    Analyzing(Option<f32>),
    Problem(&'static str),
}

impl TrackState {
    pub(crate) fn of(summary: &TrackSummary) -> Self {
        let complete = analysis_core::TRACK_PRODUCTS
            .iter()
            .all(|p| summary.retained.contains(p));
        if let Some(lead) = &summary.lead {
            match request_state(lead) {
                "running" if summary.paused => return Self::Paused,
                "running" => return Self::Analyzing(fraction(lead)),
                "queued" | "resolving" if summary.paused => return Self::Paused,
                "queued" | "resolving" => return Self::Waiting,
                "paused" => return Self::Paused,
                "unavailable" | "failed" | "outdated" if !complete => {
                    let detail = lead
                        .resolution_error
                        .as_deref()
                        .or_else(|| lead.member.as_ref()?.activity.detail.as_deref());
                    return Self::Problem(problem(request_state(lead), detail));
                }
                _ => {}
            }
        }
        if complete {
            Self::Analyzed
        } else if summary.retained.is_empty() {
            Self::NotAnalyzed
        } else {
            Self::Partial
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            Self::NotAnalyzed => "Not analyzed".into(),
            Self::Partial => "Partly analyzed".into(),
            Self::Analyzed => "Analyzed".into(),
            Self::Waiting => "Waiting".into(),
            Self::Paused => "Paused".into(),
            Self::Analyzing(Some(f)) => format!("Analyzing {}%", (f * 100.).floor() as u32),
            Self::Analyzing(None) => "Analyzing".into(),
            Self::Problem(reason) => reason.into(),
        }
    }

    /// Whether analyzing this track now would prepare anything.
    pub(crate) fn can_analyze(self) -> bool {
        matches!(self, Self::NotAnalyzed | Self::Partial | Self::Problem(_))
    }
}

/// A request's state for one track, before the global pause is applied.
pub(crate) fn request_state(request: &TrackRequest) -> &str {
    match (&request.member, request.sealed, request.control.as_str()) {
        (_, false, "canceled") => "canceled",
        (_, false, "paused") => "paused",
        (_, false, _) if request.resolution_error.is_some() => "failed",
        (_, false, _) => "resolving",
        (Some(m), _, _) => m.activity.state.as_str(),
        _ => "queued",
    }
}

pub(crate) fn fraction(r: &TrackRequest) -> Option<f32> {
    let member = r.member.as_ref()?;
    member.work.as_ref()?.progress_unit?;
    let total = member.activity.total.filter(|&n| n > 0)?;
    Some(member.activity.completed.min(total) as f32 / total as f32)
}

#[derive(Clone)]
pub(crate) enum TargetScope {
    Catalog(Scope),
    Album { album: i64, release: bool },
}

/// Music the listener asked to analyze: a track, a selection, a disc or
/// release, a playlist, a collection or the whole library.
#[derive(Clone)]
pub(crate) struct Preparation {
    pub catalog: [u8; 16],
    pub target: TargetScope,
    /// What notifications and the Analysis panel call it.
    pub name: String,
    /// What menu items call it, such as "Disc" or "12 Tracks".
    pub noun: String,
}

impl Preparation {
    pub fn program(
        catalog: Option<[u8; 16]>,
        page: &crate::catalog::Page,
        name: String,
    ) -> Option<Self> {
        use crate::catalog::Page;
        use library_core::library::DiscRef;
        let (album, release, noun) = match page {
            Page::Disc(DiscRef::Library(id)) => (*id, false, "Disc"),
            Page::Release(DiscRef::Library(id)) => (*id, true, "Release"),
            _ => return None,
        };
        Some(Self {
            catalog: catalog?,
            target: TargetScope::Album { album, release },
            name,
            noun: noun.into(),
        })
    }

    pub fn catalog(catalog: [u8; 16], scope: Scope, name: String, noun: &str) -> Self {
        Self {
            catalog,
            target: TargetScope::Catalog(scope),
            name,
            noun: noun.into(),
        }
    }

    /// Prepare every missing product and reuse retained results. Next moves
    /// this music ahead of other background analysis without stopping it.
    pub fn analyze(&self, next: bool, w: &mut Window, cx: &mut App) {
        self.prepare(None, next, w, cx);
    }

    pub(crate) fn prepare(&self, output: Option<Output>, next: bool, w: &mut Window, cx: &mut App) {
        let task = observation::admit(self.clone(), output, next, cx);
        let name = self.name.clone();
        w.spawn(cx, async move |cx| {
            let notice = match task.await {
                Ok(_) => Notification::new()
                    .id::<Preparation>()
                    .message(if next {
                        format!("Queued {name} next.")
                    } else {
                        format!("Queued {name}.")
                    })
                    .placement(Anchor::BottomLeft)
                    .autohide(true),
                Err(error) => Notification::error(format!("Could not analyze {name}. {error:#}")),
            };
            let _ = cx.update(|w, cx| w.push_notification(notice, cx));
        })
        .detach();
    }

    pub fn analyze_label(&self) -> String {
        format!("Analyze {}", self.noun)
    }

    /// The two analysis commands at the end of a menu's group.
    pub fn items(&self, menu: PopupMenu, window: &mut Window, cx: &mut App) -> PopupMenu {
        let (now, next) = (self.clone(), self.clone());
        let menu = menu
            .item(
                PopupMenuItem::new(self.analyze_label())
                    .on_click(move |_, w, cx| now.analyze(false, w, cx)),
            )
            .when(
                !matches!(self.target, TargetScope::Catalog(Scope::Library)),
                |menu| {
                    menu.item(
                        PopupMenuItem::new(format!("Analyze {} Next", self.noun))
                            .on_click(move |_, w, cx| next.analyze(true, w, cx)),
                    )
                },
            );
        let target = self.clone();
        let products = PopupMenu::build(window, cx, move |mut menu, _, _| {
            for output in analysis_core::track_products() {
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::new(product(output))
                        .on_click(move |_, w, cx| target.prepare(Some(output), false, w, cx)),
                );
            }
            menu
        });
        menu.item(PopupMenuItem::submenu(
            format!("Choose Product for {}", self.noun),
            products,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Scope, TrackState, problem, scope_noun};

    #[test]
    fn problems_read_as_actions_and_names_hide_storage_identities() {
        assert_eq!(
            problem("failed", Some(analysis_core::STORAGE_EXHAUSTED)),
            "Storage limit reached"
        );
        assert_eq!(
            problem("unavailable", Some("Disconnected volume")),
            "File unavailable"
        );
        assert_eq!(
            problem("failed", Some("os error 32")),
            "Could not be analyzed"
        );
        assert_eq!(scope_noun(&Scope::Disc(17)), "Disc");
        assert_eq!(scope_noun(&Scope::Selection(vec![1, 2, 3])), "3 tracks");
        assert_eq!(TrackState::Analyzing(Some(0.426)).label(), "Analyzing 42%");
    }
}
