//! Explicit artist organization. Search suggestions are read-only until the
//! listener chooses a destination and applies the change.
use crate::{catalog::Catalog, ui::theme::materials};
use gpui_kit::{
    component::{
        Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use library_core::store::{
    ArtistId, Handle, Scope, Ticket, TrackId,
    artist_credits::{ArtistCreditId, CreditedArtist},
    edits::Domain,
    search::{Hit, Kind, Target},
};

#[derive(Clone)]
enum Edit {
    Group {
        source: ArtistId,
        name: String,
        linked: Vec<(ArtistId, String)>,
    },
    Credit {
        selected: Vec<TrackId>,
        all: Vec<TrackId>,
        expected: ArtistCreditId,
        members: Vec<CreditedArtist>,
    },
}
#[derive(Clone)]
enum Choice {
    Existing(ArtistId, String),
    New(String),
    Split(String),
}

struct Editor {
    catalog: Entity<Catalog>,
    reader: Handle,
    edit: Option<Edit>,
    input: Entity<InputState>,
    ticket: Ticket,
    hits: Vec<Hit>,
    choice: Option<Choice>,
    member: usize,
    all: bool,
    status: String,
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.ticket.next();
    }
}

pub fn organize(catalog: Entity<Catalog>, source: ArtistId, w: &mut Window, cx: &mut App) {
    Editor::open(
        catalog,
        "Organize artist",
        move |s| {
            let (source, name) = s.resolved_artist(source)?;
            Ok(Edit::Group {
                source,
                name,
                linked: s.linked_names(source)?,
            })
        },
        w,
        cx,
    );
}
pub fn correct(
    catalog: Entity<Catalog>,
    scope: Scope,
    keys: Vec<i64>,
    w: &mut Window,
    cx: &mut App,
) {
    Editor::open(
        catalog,
        "Correct artist credit",
        move |s| {
            let mut selected = s.track_ids(scope, &keys)?;
            selected.sort();
            selected.dedup();
            let first = selected
                .first()
                .ok_or_else(|| anyhow::anyhow!("Select a registered Track."))?;
            let expected = s
                .performer_credit(*first)?
                .ok_or_else(|| anyhow::anyhow!("This Track has no performer credit."))?;
            let all = s.tracks_with_credit(expected)?;
            anyhow::ensure!(
                selected.iter().all(|id| all.binary_search(id).is_ok()),
                "Select Tracks with the same artist credit."
            );
            Ok(Edit::Credit {
                selected,
                all,
                expected,
                members: s.credit_members(expected)?,
            })
        },
        w,
        cx,
    );
}

impl Editor {
    fn open(
        catalog: Entity<Catalog>,
        title: &'static str,
        load: impl FnOnce(&library_core::store::Store) -> anyhow::Result<Edit> + Send + 'static,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(reader) = catalog.read(cx).handle().map(|h| h.independent()) else {
            return;
        };
        let editor = cx.new(|cx| {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder("Find an artist"));
            cx.subscribe(&input, |s: &mut Editor, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    s.search(cx)
                }
            })
            .detach();
            let ticket = Ticket::default();
            let work = reader.query(&ticket, ticket.current(), load);
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |s, cx| {
                    match result {
                        Ok(edit) => s.edit = Some(edit),
                        Err(e) => s.status = e.to_string(),
                    }
                    cx.notify();
                });
            })
            .detach();
            Self {
                catalog,
                reader,
                edit: None,
                input,
                ticket: Ticket::default(),
                hits: Vec::new(),
                choice: None,
                member: 0,
                all: false,
                status: String::new(),
            }
        });
        w.open_dialog(cx, move |d, _, _| {
            d.w(px(480.)).title(title).child(editor.clone())
        });
    }
    fn search(&mut self, cx: &mut Context<Self>) {
        let generation = self.ticket.next();
        self.choice = None;
        self.hits.clear();
        self.status.clear();
        let query = self.input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            cx.notify();
            return;
        }
        let ticket = self.ticket.clone();
        let lookup = self.reader.query(&ticket, generation, move |s| {
            s.search_page(&query, 6, 0, Some(Kind::Artist), true)
        });
        cx.spawn(async move |this, cx| {
            let result = lookup.await;
            let _ = this.update(cx, |s, cx| {
                if !ticket.is_current(generation) {
                    return;
                }
                match result {
                    Ok(rows) => s.hits = rows.hits,
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn apply(&self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(edit), Some(choice)) = (self.edit.clone(), self.choice.clone()) else {
            return;
        };
        let (member, apply_all) = (self.member, self.all);
        self.catalog.update(cx, |c, cx| {
            c.edit_artist(
                Domain::ArtistOrganization,
                "Organize Artist",
                move |s| {
                    let target = match &choice {
                        Choice::Existing(id, _) => Some(*id),
                        Choice::New(name) => Some(s.create_artist(name, &[])?),
                        Choice::Split(_) => None,
                    };
                    match edit {
                        Edit::Group { source, .. } => s.set_artist_link(source, None, target)?,
                        Edit::Credit {
                            expected,
                            selected,
                            all,
                            mut members,
                        } => {
                            if let Choice::Split(separator) = choice {
                                let parts = s.split_credit_member(&members[member], &separator)?;
                                members.splice(member..=member, parts);
                            } else if let Some(target) = target {
                                members[member].artist = target;
                            }
                            s.assign_performer_credits(
                                if apply_all { &all } else { &selected },
                                expected,
                                &members,
                            )?;
                        }
                    }
                    Ok(())
                },
                cx,
            )
        });
        w.close_dialog(cx);
    }
}
impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex().gap(px(8.));
        let m = *materials(cx);
        if let Some(edit) = &self.edit {
            match edit {
                Edit::Group {
                    source,
                    name,
                    linked,
                } => {
                    let can_link = linked.is_empty();
                    body = body
                        .child(format!("Credited as {name}"))
                        .children(linked.iter().map(|(id, name)| {
                            let (id, source) = (*id, *source);
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(name.clone())
                                .child(
                                    Button::new(("unlink", id.0 as usize))
                                        .small()
                                        .ghost()
                                        .label("Separate")
                                        .accessibility_label(format!("Separate {name}"))
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.catalog.update(cx, |c, cx| {
                                                c.edit_artist(
                                                    Domain::ArtistOrganization,
                                                    "Separate Credited Name",
                                                    move |s| {
                                                        s.set_artist_link(id, Some(source), None)
                                                    },
                                                    cx,
                                                )
                                            });
                                            w.close_dialog(cx);
                                        })),
                                )
                        }));
                    if !can_link {
                        return body.into_any_element();
                    }
                    body = body.child(
                        div()
                            .text_color(m.text_muted)
                            .child("Group every use of this credited name under an artist."),
                    );
                }
                Edit::Credit {
                    members,
                    selected,
                    all,
                    ..
                } => {
                    let text = members
                        .iter()
                        .map(|c| format!("{}{}", c.name, c.join_phrase))
                        .collect::<String>();
                    body = body.child(text);
                    if members.len() > 1 {
                        body = body.child(h_flex().flex_wrap().children(
                            members.iter().enumerate().map(|(i, c)| {
                                Button::new(("credit-member", i))
                                    .small()
                                    .ghost()
                                    .label(c.name.clone())
                                    .toggled(self.member == i)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.member = i;
                                        s.choice = None;
                                        cx.notify();
                                    }))
                            }),
                        ));
                    }
                    if let Some(join) = [
                        " & ", " vs. ", " Vs. ", " and ", " / ", " + ", "; ", ", ", "/", "&",
                    ]
                    .into_iter()
                    .find(|j| {
                        members[self.member].name.split(j).count() > 1
                            && members[self.member]
                                .name
                                .split(j)
                                .all(|n| !n.trim().is_empty())
                    }) {
                        let names = members[self.member]
                            .name
                            .split(join)
                            .collect::<Vec<_>>()
                            .join(" · ");
                        body = body.child(
                            Button::new("split-credit")
                                .small()
                                .ghost()
                                .label(format!("Split into {names}"))
                                .toggled(matches!(self.choice, Some(Choice::Split(_))))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.choice = Some(Choice::Split(join.into()));
                                    cx.notify();
                                })),
                        );
                    }
                    if selected.len() != all.len() {
                        body = body.child(
                            h_flex().gap(px(4.)).children(
                                [
                                    (false, format!("Selected ({})", selected.len())),
                                    (true, format!("All with this credit ({})", all.len())),
                                ]
                                .into_iter()
                                .map(|(all, label)| {
                                    Button::new(("credit-scope", usize::from(all)))
                                        .small()
                                        .ghost()
                                        .toggled(self.all == all)
                                        .label(label)
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.all = all;
                                            cx.notify();
                                        }))
                                }),
                            ),
                        );
                    }
                }
            }
            body = body.child(
                Input::new(&self.input)
                    .aria_label("Find an artist")
                    .cleanable(true),
            );
            for h in &self.hits {
                let Target::Artist(id) = h.target else {
                    continue;
                };
                if matches!(edit,Edit::Group{source,..} if *source==id) {
                    continue;
                }
                let name = h.title.clone();
                let selected =
                    matches!(&self.choice,Some(Choice::Existing(chosen,_)) if *chosen==id);
                body = body.child(
                    Button::new(("artist-choice", id.0 as usize))
                        .ghost()
                        .toggled(selected)
                        .label(if h.context.is_empty() {
                            name.clone()
                        } else {
                            format!("{} · {}", name, h.context.join(" · "))
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.choice = Some(Choice::Existing(id, name.clone()));
                            cx.notify();
                        })),
                );
            }
            let name = self.input.read(cx).value().trim().to_owned();
            if !name.is_empty() {
                body = body.child(
                    Button::new("new-artist")
                        .small()
                        .ghost()
                        .label(format!("Create separate artist “{name}”"))
                        .toggled(matches!(self.choice, Some(Choice::New(_))))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.choice = Some(Choice::New(name.clone()));
                            cx.notify();
                        })),
                );
            }
            let label = match &self.choice {
                Some(Choice::Existing(_, name) | Choice::New(name)) => format!("Apply to {name}"),
                Some(Choice::Split(_)) => "Split credit".into(),
                None => "Apply".into(),
            };
            body = body.child(
                h_flex().justify_end().child(
                    Button::new("apply-artist")
                        .primary()
                        .label(label)
                        .disabled(self.choice.is_none())
                        .on_click(cx.listener(|s, _, w, cx| s.apply(w, cx))),
                ),
            );
        }
        body.when(!self.status.is_empty(), |d| d.child(self.status.clone()))
            .into_any_element()
    }
}
