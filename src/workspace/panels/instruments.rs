use super::{Content, Instances, Panel, PanelContent, PanelRequest, PanelSpec, Services};
use crate::{
    instruments::spectral_history as spec,
    instruments::spectrum::{Mode, Range, RefreshRate},
    instruments::spectrum_worker::Subscription as Feed,
    instruments::stereo_field as field,
    playback::player::{Player, PlayerEvent},
    ui::theme::materials,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon,
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
mod plot;
use plot::Plot;

pub(super) static SPECTROGRAM: PanelSpec = PanelSpec {
    key: "dekzer.spectrogram",
    minimum_content: |_| size(208., 128.),
    title: "Spectrogram",
    instances: Instances::Multiple,
    comfortable_width: None,
    build: |s, r, w, cx| {
        Content::Instrument(cx.new(|cx| Instrument::new(s, Config::Spectral(r.state()), w, cx)))
    },
};
pub(super) static STEREO_FIELD: PanelSpec = PanelSpec {
    key: "dekzer.stereo-field",
    minimum_content: |_| size(176., 128.),
    title: "Stereo Field",
    instances: Instances::Multiple,
    comfortable_width: None,
    build: |s, r, w, cx| {
        Content::Instrument(cx.new(|cx| Instrument::new(s, Config::Field(r.state()), w, cx)))
    },
};
#[derive(Clone, Copy, PartialEq)]
enum Config {
    Spectral(spec::Settings),
    Field(field::Settings),
}
/// What the worker computes for a configuration. Panels whose analyses
/// are equal share one stream; everything else is presentation.
#[derive(Clone, Copy, PartialEq)]
enum Analysis {
    Spectral(spec::AnalysisConfig),
    Field(field::Signal),
}
impl Config {
    fn analysis(self) -> Analysis {
        match self {
            Self::Spectral(s) => Analysis::Spectral(s.analysis),
            Self::Field(s) => Analysis::Field(s.signal()),
        }
    }
    fn defaults(self) -> Self {
        match self {
            Self::Spectral(_) => Self::Spectral(Default::default()),
            Self::Field(_) => Self::Field(Default::default()),
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Spectral(_) => SPECTROGRAM.title,
            Self::Field(_) => STEREO_FIELD.title,
        }
    }
}
struct Changed;
pub(crate) struct Instrument {
    player: Entity<Player>,
    plot: Entity<Plot>,
    focus: FocusHandle,
    config: Config,
    presented: bool,
    visible: bool,
    frozen: bool,
    stream: Option<(Feed, Option<Task<()>>)>,
}
impl EventEmitter<Changed> for Instrument {}
impl Instrument {
    fn new(s: &Services, config: Config, w: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_visibility(w, |s: &mut Self, v, _, cx| {
            s.visible = v == WindowVisibility::Visible;
            s.sync(cx);
        })
        .detach();
        cx.subscribe(&s.player, |s: &mut Self, _, e, cx| {
            if matches!(e, PlayerEvent::StateChanged | PlayerEvent::TrackChanged) {
                s.sync(cx);
            }
        })
        .detach();
        let motion = s.wave_motion.clone();
        let plot = cx.new(|cx| Plot::new(config, motion, cx));
        Self {
            player: s.player.clone(),
            plot,
            focus: cx.focus_handle(),
            config,
            presented: false,
            visible: w.visibility() == WindowVisibility::Visible,
            frozen: false,
            stream: None,
        }
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        let p = self.player.read(cx);
        let shown = self.presented && self.visible;
        let active = shown && p.status.output_advancing && !self.frozen;
        if active == self.stream.is_some() {
            return;
        }
        if !active {
            self.stream = None;
            self.plot.update(cx, |plot, cx| {
                if !shown {
                    // Off screen nothing is drawn, so nothing is held.
                    plot.clear(cx);
                } else if !self.frozen {
                    match plot.config {
                        // Deposited light fades at its own persistence.
                        Config::Field(_) => plot.feed(None, cx),
                        Config::Spectral(_) => plot.clear(cx),
                    }
                }
            });
            return;
        }
        if let Config::Field(settings) = self.config {
            let Ok((sub, feed)) = p.spectra.field(settings.signal()) else {
                self.plot.update(cx, |plot, cx| {
                    plot.failed = true;
                    cx.notify();
                });
                return;
            };
            self.plot.update(cx, |plot, cx| plot.feed(Some(feed), cx));
            self.stream = Some((sub, None));
            return;
        }
        let Config::Spectral(settings) = self.config else {
            return;
        };
        let capture = p.spectra.capture.clone();
        let Ok((sub, rx)) = p
            .spectra
            .visualize(settings.analysis, settings.refresh_rate)
        else {
            self.plot.update(cx, |plot, cx| {
                plot.failed = true;
                cx.notify();
            });
            return;
        };
        let boundary = (capture.epoch(), capture.position());
        let plot = self.plot.downgrade();
        self.plot.update(cx, |plot, cx| {
            plot.clear(cx);
            plot.boundary = boundary;
        });
        let task = cx.spawn(async move |_, cx| {
            while let Ok(frame) = rx.recv().await {
                if plot
                    .update(cx, |p, cx| {
                        p.frame = frame.filter(|f| f.epoch == capture.epoch());
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.stream = Some((sub, Some(task)));
    }
    fn configure(&mut self, config: Config, cx: &mut Context<Self>) {
        let before = self.config;
        if before == config {
            return;
        }
        let panel = cx.weak_entity();
        crate::editing::record(cx, "Configure Analyzer", move |dir, _, cx| {
            let (_, to) = dir.values(&before, &config);
            panel.update(cx, |p, cx| p.apply_config(*to, cx))?;
            Ok(())
        });
        self.apply_config(config, cx);
    }
    fn apply_config(&mut self, config: Config, cx: &mut Context<Self>) {
        if self.config == config {
            return;
        }
        let changed = self.config.analysis() != config.analysis();
        let old = changed.then(|| self.stream.take());
        self.config = config;
        if changed {
            self.frozen = false;
        }
        self.plot.update(cx, |p, cx| {
            p.config = config;
            if changed {
                p.clear(cx);
            }
            cx.notify();
        });
        if let (Some((sub, _)), Config::Spectral(s)) = (&self.stream, config) {
            sub.set_delivery(s.refresh_rate);
        }
        self.sync(cx);
        drop(old);
        cx.emit(Changed);
        cx.notify();
    }
    fn options(
        this: WeakEntity<Self>,
        config: Config,
        mut menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        macro_rules! setting {
            ($variant:ident,$s:ident,$ty:path,$label:literal,$($field:ident).+) => {{
                let entity=this.clone();
                menu=menu.submenu($label,w,cx,move |mut list,_,_|{
                    for &value in <$ty>::ALL {
                        let entity=entity.clone();
                        list=list.item(PopupMenuItem::new(value.label()).checked($s.$($field).+ == value).on_click(move |_,_,cx|{
                            let _=entity.update(cx,|panel,cx|{if let Config::$variant(mut s)=panel.config {
                                s.$($field).+ = value; panel.configure(Config::$variant(s),cx);
                            }});
                        }));
                    }
                    list
                });
            }};
        }
        match config {
            Config::Spectral(s) => {
                setting!(Spectral, s, spec::View, "Presentation", view);
                setting!(Spectral, s, Mode, "Channels", analysis.mode);
                setting!(
                    Spectral,
                    s,
                    spec::WindowLength,
                    "Analysis window",
                    analysis.resolution
                );
                setting!(Spectral, s, spec::Span, "History", span);
                setting!(Spectral, s, Range, "Frequency range", analysis.range);
                setting!(
                    Spectral,
                    s,
                    spec::Mapping,
                    "Frequency scale",
                    analysis.mapping
                );
                setting!(Spectral, s, spec::Floor, "Intensity floor", floor);
                setting!(Spectral, s, spec::Ceiling, "Intensity ceiling", ceiling);
                setting!(Spectral, s, spec::Palette, "Color", palette);
                setting!(Spectral, s, RefreshRate, "Refresh rate", refresh_rate);
            }
            Config::Field(s) => {
                setting!(Field, s, field::Axes, "Representation", axes);
                if s.axes != field::Axes::Polar {
                    setting!(Field, s, field::Ink, "Drawing", ink);
                }
                setting!(Field, s, field::Color, "Color", color);
                if s.color == field::Color::Bands {
                    setting!(Field, s, field::Levels, "Band levels", levels);
                }
                setting!(Field, s, field::Persistence, "Persistence", persistence);
                if s.axes == field::Axes::Polar {
                    setting!(Field, s, field::Range, "Level range", range);
                } else {
                    setting!(Field, s, field::Gain, "Display gain", gain);
                }
                setting!(Field, s, field::Glow, "Glow", glow);
                setting!(Field, s, field::FrameRate, "Frame rate", frame_rate);
                let entity = this.clone();
                menu = menu.item(PopupMenuItem::new("Measures").checked(s.measures).on_click(
                    move |_, _, cx| {
                        let _ = entity.update(cx, |panel, cx| {
                            if let Config::Field(mut s) = panel.config {
                                s.measures = !s.measures;
                                panel.configure(Config::Field(s), cx);
                            }
                        });
                    },
                ));
            }
        }
        let entity = this.clone();
        menu = menu.separator().item(
            PopupMenuItem::new("Restore Defaults")
                .disabled(config == config.defaults())
                .on_click(move |_, _, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        panel.configure(panel.config.defaults(), cx);
                    });
                }),
        );
        menu
    }
}
impl PanelContent for Entity<Instrument> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).config.title().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn set_presented(&self, v: bool, cx: &mut App) {
        self.update(cx, |s, cx| {
            s.presented = v;
            s.plot.update(cx, |plot, _| plot.presented = v);
            s.sync(cx);
        });
    }
    fn save(&self, cx: &App) -> serde_json::Value {
        match self.read(cx).config {
            Config::Spectral(s) => serde_json::to_value(s),
            Config::Field(s) => serde_json::to_value(s),
        }
        .unwrap_or_default()
    }
    fn preference(&self, cx: &App) -> Option<serde_json::Value> {
        Some(self.save(cx))
    }
    fn tab_actions(&self, cx: &App) -> usize {
        if matches!(self.read(cx).config, Config::Spectral(_)) {
            2
        } else {
            1
        }
    }
    fn header(
        &self,
        header: crate::ui::header::HeaderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        Some(self.update(cx, |s, cx| s.header(header, cx).into_any_element()))
    }
    fn watch(&self, cx: &mut Context<Panel>) -> Vec<gpui_kit::Subscription> {
        vec![cx.subscribe(self, |_, _, _: &Changed, cx| cx.emit(PanelRequest::Changed))]
    }
}
impl Instrument {
    fn header(&self, header: crate::ui::header::HeaderContext, cx: &mut Context<Self>) -> Div {
        let config = self.config;
        let label = format!("{} settings", config.title());
        let this = cx.weak_entity();
        let button = crate::ui::header::tab_action("instrument-settings")
            .icon(Icon::new(IconName::SlidersHorizontal))
            .accessibility_label(label.clone())
            .tooltip(label)
            .dropdown_menu(move |menu, w, cx| Self::options(this.clone(), config, menu, w, cx));
        let freeze = if self.frozen {
            "Resume live history"
        } else {
            "Freeze history"
        };
        crate::ui::header::tab_controls()
            .child(header.space())
            .when(matches!(config, Config::Spectral(_)), |row| {
                row.child(
                    crate::ui::header::tab_action("history-freeze")
                        .icon(Icon::new(if self.frozen {
                            IconName::Play
                        } else {
                            IconName::Pause
                        }))
                        .tooltip(freeze)
                        .accessibility_label(freeze)
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.frozen = !p.frozen;
                            if !p.frozen {
                                p.plot.update(cx, |plot, cx| plot.clear(cx));
                            }
                            p.sync(cx);
                            cx.notify();
                        })),
                )
            })
            .child(button)
    }
}

impl Render for Instrument {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = *materials(cx);
        v_flex()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .bg(m.canvas)
            .child(div().flex_1().min_h_0().child(if w.is_a11y_active() {
                self.plot.clone().into_any_element()
            } else {
                self.plot
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }))
    }
}
