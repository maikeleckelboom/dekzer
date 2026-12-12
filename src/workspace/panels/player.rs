//! The player as a workspace panel. It presents the one player the window
//! owns, wherever the listener places the panel: a split, a tab or a dock.
//! While the panel is shown, the window's foot gives the player up; closed,
//! hidden behind another tab or folded away with its dock, the player
//! returns to the foot. Playback, the queue and the master output belong to
//! the player, so moving or closing its presentation never touches them.
use super::{Content, Instances, Panel, PanelContent, PanelSpec};
use crate::playback::player::Player;
use gpui_kit::{prelude::*, *};

pub(super) static SPEC: PanelSpec = PanelSpec {
    key: "dekzer.player",
    // The stacked player's artwork, timeline, transport and master output,
    // or a bar with every essential control.
    minimum_content: |_| Player::panel_minimum(),
    title: "Player",
    instances: Instances::Single,
    comfortable_width: None,
    build: |services, _, _, cx| {
        Content::Player(cx.new(|cx| PlayerPanel::new(&services.player, cx)))
    },
};

pub struct PlayerPanel {
    player: Entity<Player>,
    focus: FocusHandle,
    _player: Subscription,
}

impl PlayerPanel {
    fn new(player: &Entity<Player>, cx: &mut Context<Self>) -> Self {
        Self {
            player: player.clone(),
            focus: cx.focus_handle(),
            _player: cx.observe(player, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for PlayerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The workspace hands the player to one presentation at a time.
        div()
            .id("player-panel")
            .track_focus(&self.focus)
            .size_full()
            .when(self.player.read(cx).docked(), |d| {
                d.child(self.player.clone())
            })
    }
}

impl PanelContent for Entity<PlayerPanel> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus.clone()
    }
    fn title(&self, _: &App) -> SharedString {
        SPEC.title.into()
    }
    fn watch(&self, _: &mut Context<Panel>) -> Vec<Subscription> {
        Vec::new()
    }
}
