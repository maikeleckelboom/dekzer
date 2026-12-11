use super::*;

/// How the Track's artwork, title, credits and actions are arranged.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum IdentityLayout {
    /// The bar's: the artwork, the title with its actions beside it and the
    /// credits beneath. A `tall` bar's title may take a second line.
    Bar { compact: bool, tall: bool },
    /// Beneath artwork the stack shows above it: the title and credits on
    /// the column's leading edge, the actions on its trailing edge.
    Lead { title_lines: usize },
    /// A stack without large artwork: the small artwork leads the row and
    /// the actions close it.
    Inline,
}

impl Player {
    pub(super) fn identity(
        &self,
        geometry: &PlayerGeometry,
        layout: IdentityLayout,
        art: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let art = (!matches!(layout, IdentityLayout::Lead { .. })).then(|| self.artwork(art, cx));
        self.identity_with(art, geometry, layout, window, cx)
    }

    /// The playing artwork `size` square, with its own menu and the way to
    /// the artwork panel.
    pub(super) fn artwork(&self, size: f32, cx: &Context<Self>) -> AnyElement {
        let s = &self.status;
        let active = s.track.is_some();
        let m = *materials(cx);
        let art_size = size;
        let art = match &self.cover {
            Some(cover) => div()
                .size(px(art_size))
                .flex_shrink_0()
                .overflow_hidden()
                .rounded(px(crate::ui::theme::size::radius()))
                .child(img(cover.clone()).size_full().object_fit(ObjectFit::Cover)),
            None => crate::artwork::absent_cover(art_size, crate::ui::theme::size::radius(), cx),
        };

        use crate::playback::player::Destination;
        let disc_context = self
            .playing_entry()
            .map_or_default(|entry| entry.disc_context);
        let occurrence = self
            .playing_entry()
            .and_then(|entry| entry.playlist_occurrence);
        let playing_destination = Destination::Current(occurrence);
        let art = art
            .overflow_hidden()
            .id("playing-artwork")
            .group("playing-artwork")
            .relative()
            .when(active, |art| {
                let label = "Show playing artwork in panel";
                art.role(Role::Button)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(black().opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_center()
                            .invisible()
                            .group_hover("playing-artwork", |d| d.visible())
                            .child(
                                Icon::new(IconName::Images)
                                    .size(px(18.))
                                    .text_color(white()),
                            ),
                    )
                    .aria_label(label)
                    .tab_index(0)
                    .key_context("PanelIconButton")
                    .focus_visible(|d| d.border_1().border_color(m.accent))
                    .cursor_pointer()
                    .tooltip(crate::ui::tooltips::text(label))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PlayerEvent::ShowArtwork { full_window: false });
                    }))
            });
        // The artwork's own menu: the way back to the Track, and ways to
        // look at the release's artwork.
        match s.track.clone() {
            Some(track) => {
                let player = cx.entity();
                art.context_menu(move |menu, _, _| {
                    let locate = player.clone();
                    let track = track.clone();
                    let menu = menu
                        .item(PopupMenuItem::new("Go to Playing Track").on_click(
                            move |_, _, cx| {
                                locate.update(cx, |_, cx| {
                                    cx.emit(PlayerEvent::Locate(
                                        track.clone(),
                                        disc_context,
                                        playing_destination,
                                    ))
                                });
                            },
                        ))
                        .separator();
                    artwork_items(menu, &player)
                })
                .into_any_element()
            }
            None => art.into_any_element(),
        }
    }

    fn identity_with(
        &self,
        art: Option<AnyElement>,
        geometry: &PlayerGeometry,
        layout: IdentityLayout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let s = &self.status;
        let active = s.track.is_some();
        let m = *materials(cx);
        use crate::playback::player::Destination;
        let disc_context = self
            .playing_entry()
            .map_or_default(|entry| entry.disc_context);
        let occurrence = self
            .playing_entry()
            .and_then(|entry| entry.playlist_occurrence);
        let playing_destination = Destination::Current(occurrence);
        let now = self.now_playing();
        let release = self
            .catalog
            .upgrade()
            .and_then(|catalog| {
                let disc = catalog.read(cx).playing_disc(s.track.as_deref()?)?;
                Some(
                    disc.release
                        .as_ref()
                        .map_or_else(|| disc.title.clone(), |r| r.title.clone()),
                )
            })
            .or_else(|| now.as_ref().map(|n| n.album.clone()))
            .filter(|name| !name.trim().is_empty());
        let has_release = release.is_some();
        let reveal_menu = s.track.clone().map(|track| {
            let player = cx.entity();
            let source = self.queue.source.clone();
            let entry = self
                .playing_entry()
                .filter(|entry| entry.disc_context.allows(&entry.track))
                .cloned();
            Button::new("now-playing-menu")
                .key_context("PanelIconButton")
                .ghost()
                .xsmall()
                .size(px(IDENTITY_ACTION))
                .icon(
                    Icon::new(IconName::Ellipsis)
                        .size(px(16.))
                        .text_color(m.text_faint),
                )
                .accessibility_label("Now Playing actions")
                .tooltip("Now Playing actions")
                .dropdown_menu(move |menu, _, cx| {
                    let menu = Player::marker_menu(&player, menu, None, cx);
                    let menu = menu.when_some(source.as_ref(), |menu, label| {
                        menu.item(PopupMenuItem::label(format!("Started from {label}")))
                            .separator()
                    });
                    let menu = reveal_items(menu, &player, &track, disc_context, occurrence)
                        .when(has_release, |menu| {
                            let (player, track) = (player.clone(), track.clone());
                            menu.item(PopupMenuItem::new("Go to Release").on_click(
                                move |_, _, cx| {
                                    player.update(cx, |_, cx| {
                                        cx.emit(PlayerEvent::Locate(
                                            track.clone(),
                                            disc_context,
                                            Destination::Release,
                                        ))
                                    });
                                },
                            ))
                        })
                        .when_some(entry.clone(), |menu, entry| {
                            let player = player.clone();
                            menu.item(PopupMenuItem::new("Continue This Disc").on_click(
                                move |_, _, cx| {
                                    player.update(cx, |_, cx| {
                                        cx.emit(PlayerEvent::ContinueDisc(entry.clone()))
                                    });
                                },
                            ))
                        });
                    artwork_items(menu.separator(), &player)
                })
        });

        let title = now
            .as_ref()
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Nothing playing".into());
        let (text, fit) = crate::ui::tooltips::fitted(title.clone());
        // Beneath large artwork the title can use the lines the column fits.
        let lead = matches!(layout, IdentityLayout::Lead { .. });
        let wrap = lead || matches!(layout, IdentityLayout::Bar { tall: true, .. });
        let title = div()
            .id("now-playing-title")
            .min_w_0()
            .mr(px(4.))
            .map(|d| {
                if wrap {
                    d.overflow_hidden()
                        .text_ellipsis()
                        .line_clamp(match layout {
                            IdentityLayout::Lead { title_lines } => title_lines,
                            _ => 2,
                        })
                } else {
                    d.truncate()
                }
            })
            .text_size(px(crate::ui::theme::size::title()))
            .line_height(relative(1.25))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(m.text)
            .when_some(s.track.clone(), |d, track| {
                d.role(Role::Link)
                    .aria_label("Go to Playing Track")
                    .aria_description(title.clone())
                    .key_context("PanelIconButton")
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .focus_visible(|d| d.underline().text_color(m.accent))
                    .tooltip(crate::ui::tooltips::command_on(fit, "Go to Playing Track"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PlayerEvent::Locate(
                            track.clone(),
                            disc_context,
                            playing_destination,
                        ))
                    }))
            })
            .child(text);
        let waiting = s.playing
            && !s.output_advancing
            && matches!(
                s.output.phase,
                audio_core::OutputPhase::Unavailable | audio_core::OutputPhase::Failed
            );
        let note = s.error.as_deref().or(if waiting {
            Some("Waiting for audio output · Settings → Audio")
        } else if s.scrub.is_some() {
            Some("Scrubbing")
        } else if !active {
            Some("Double-click a track to start listening")
        } else {
            None
        });
        // The artist and the release it belongs to are parted by a
        // separator, and the release, a link, by its quieter tone.
        let subtitle = h_flex()
            .min_w_0()
            .items_center()
            .text_size(px(crate::ui::theme::size::text_small()))
            .line_height(px(geometry.clock_line))
            .text_color(if s.error.is_some() {
                m.danger
            } else {
                m.text_muted
            });
        let subtitle = if let Some(note) = note {
            subtitle
                .w_full()
                .child(div().min_w_0().truncate().child(note.to_owned()))
                .into_any_element()
        } else {
            let artist = now
                .as_ref()
                .map(|n| n.artist.clone())
                .filter(|name| !name.is_empty());
            let format = (artist.is_none() && release.is_none())
                .then(|| s.track.as_ref().map(|t| t.format()))
                .flatten();
            let text_size = px(crate::ui::theme::size::text_small());
            let credit = artist.or(format).map(|name| {
                let width = crate::ui::theme::label_width(name.clone().into(), text_size, window);
                let (text, fit) = crate::ui::tooltips::fitted(name);
                let credit = div()
                    .id("playing-credit")
                    .min_w_0()
                    .truncate()
                    .child(text)
                    .tooltip(crate::ui::tooltips::when_truncated(fit));
                (credit, width)
            });
            let link = release.clone().zip(s.track.clone()).map(|(name, track)| {
                let width = crate::ui::theme::label_width(name.clone().into(), text_size, window);
                let (text, fit) = crate::ui::tooltips::fitted(name.clone());
                let link = div()
                    .id("playing-release")
                    .role(Role::Link)
                    .aria_label(format!("Go to release {name}"))
                    .tab_index(0)
                    .key_context("PanelIconButton")
                    .min_w_0()
                    .truncate()
                    .text_color(m.text_faint)
                    .cursor_pointer()
                    .hover(|d| d.underline().text_color(m.text_muted))
                    .focus_visible(|d| d.underline().text_color(m.accent))
                    .tooltip(crate::ui::tooltips::command_on(fit, "Go to Release"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PlayerEvent::Locate(
                            track.clone(),
                            disc_context,
                            Destination::Release,
                        ))
                    }))
                    .child(text);
                (link, width)
            });
            // The artist is read first. Under compression the release yields:
            // it truncates while a recognizable part of it still fits beside
            // the whole artist, and otherwise steps aside for the Now Playing
            // menu's Go to Release, rather than leaving two fragments. The
            // separator leads the release and steps aside with it.
            let separated = credit.is_some();
            let gap = px(crate::ui::facts::separator_width(
                crate::ui::theme::size::text_small(),
            ));
            let floor = text_size * 6.;
            // Beneath large artwork the credit and the release each have a
            // line of their own.
            if lead {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .text_size(text_size)
                    .line_height(px(geometry.clock_line))
                    .text_color(m.text_muted)
                    .gap(px(METADATA_LINE_GAP))
                    .when_some(credit, |col, (credit, _)| col.child(credit))
                    .when_some(link, |col, (link, _)| col.child(link))
                    .into_any_element()
            } else {
                container_query(move |size, _, _| {
                    let room = size.width;
                    let (credit_width, link_width) = (
                        credit.as_ref().map_or(px(0.), |(_, w)| *w),
                        link.as_ref().map_or(px(0.), |(_, w)| *w),
                    );
                    let beside = room - credit_width - if credit.is_some() { gap } else { px(0.) };
                    let show_link = credit.is_none() || beside >= link_width.min(floor);
                    subtitle
                        .size_full()
                        .when_some(credit, |row, (credit, _)| {
                            row.child(
                                credit.when(show_link && link.is_some(), |d| d.flex_shrink_0()),
                            )
                        })
                        .when_some(link.filter(|_| show_link), |row, (link, _)| {
                            row.when(separated, |row| {
                                row.child(crate::ui::facts::separator(
                                    crate::ui::theme::size::text_small(),
                                ))
                            })
                            .child(link)
                        })
                })
                .w_full()
                .h(px(geometry.clock_line))
                .into_any_element()
            }
        };

        let favorite = s.track.clone().map(|track| {
            let liked = self.favorite;
            let label = if liked {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            };
            Button::new("now-playing-favorite")
                .key_context("PanelIconButton")
                .ghost()
                .xsmall()
                .size(px(IDENTITY_ACTION))
                .icon(if liked {
                    Icon::default()
                        .path(crate::ui::assets::HEART_FILL)
                        .size(px(16.))
                        .text_color(m.accent)
                } else {
                    Icon::new(IconName::Heart)
                        .size(px(16.))
                        .text_color(m.text_faint)
                })
                .accessibility_label(label)
                .toggled(liked)
                .tooltip(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(PlayerEvent::ToggleFavorite(track.clone()))
                }))
        });

        let actions = h_flex()
            .flex_shrink_0()
            .gap(px(2.))
            .items_center()
            .children(favorite)
            .children(reveal_menu);
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(METADATA_LINE_GAP))
            // A little trailing leading centers the painted text beside the
            // cover.
            .pb(px(METADATA_LINE_GAP));
        match layout {
            // The Track: artwork, title with its Favorite and actions, and
            // where it comes from.
            IdentityLayout::Bar { compact, .. } => h_flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w_0()
                .gap(px(if compact { 6. } else { 14. }))
                .items_center()
                .children(art)
                .child(
                    text.child(
                        h_flex()
                            .min_w_0()
                            .max_w_full()
                            .gap(px(2.))
                            .map(|row| {
                                if wrap {
                                    row.items_start()
                                } else {
                                    row.items_center()
                                }
                            })
                            .child(title)
                            .child(actions),
                    )
                    .child(subtitle),
                ),
            // Stacked, the actions keep to the column's trailing edge so the
            // title and credits share one leading edge with everything else.
            IdentityLayout::Lead { .. } | IdentityLayout::Inline => h_flex()
                .w_full()
                .min_w_0()
                .gap(px(12.))
                // Beneath artwork the actions keep to the title's first line.
                .map(|row| {
                    if lead {
                        row.items_start()
                    } else {
                        row.items_center()
                    }
                })
                .children(art)
                .child(text.child(h_flex().min_w_0().child(title)).child(subtitle))
                .child(actions),
        }
    }
}
