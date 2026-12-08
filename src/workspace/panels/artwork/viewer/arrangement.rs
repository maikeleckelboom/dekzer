//! An explicit draft of the complete booklet. Gallery indices are meaningful
//! only within the immutable edition that supplied them.
use super::{ArtworkViewer, Edition};
use crate::{
    artwork::{CoverThumbnail, edition::caption},
    ui::theme::{materials, size},
    workspace::panels::header,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use std::sync::Arc;

pub(super) struct Arrangement {
    edition: Arc<Edition>,
    pages: Vec<usize>,
    printed: bool,
    saving: bool,
}

#[derive(Clone)]
struct PageDrag {
    viewer: EntityId,
    edition: Arc<Edition>,
    asset: usize,
    caption: String,
}
impl Render for PageDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .bg(materials(cx).overlay)
            .child(self.caption.clone())
    }
}

impl ArtworkViewer {
    pub(super) fn begin_arrangement(
        &mut self,
        edition: &Arc<Edition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .edition
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(e, edition))
        {
            return;
        }
        self.examined(cx);
        self.slide_timer = None;
        self.release_stage(cx);
        self.arrangement = Some(Arrangement {
            pages: edition.gallery.booklet.clone(),
            edition: edition.clone(),
            printed: false,
            saving: false,
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_arrangement(&mut self, cx: &mut Context<Self>) {
        if self.arrangement.as_ref().is_some_and(|a| a.saving) {
            return;
        }
        self.arrangement = None;
        self.sync_slideshow(cx);
        cx.notify();
    }

    fn move_page(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(a) = &mut self.arrangement
            && !a.saving
            && from != to
            && from < a.pages.len()
            && to < a.pages.len()
        {
            let item = a.pages.remove(from);
            a.pages.insert(to, item);
            a.printed = false;
            cx.notify();
        }
    }

    fn save_arrangement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = &mut self.arrangement else {
            return;
        };
        if a.saving {
            return;
        }
        a.saving = true;
        let edition = a.edition.clone();
        let gallery = edition.gallery.clone();
        let pages = a.pages.clone();
        let printed = a.printed;
        cx.notify();
        let intent = crate::editing::begin(cx);
        let work = super::menu::write_artwork(cx, move || {
            gallery.arrange_booklet(&pages, printed, &|| true)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            intent.observe(&result);
            let result = result.map(|delta| Self::record_artwork(intent, delta, "Arrange Booklet"));
            let _ = this.update_in(cx, |v, w, cx| {
                let Some(a) = &mut v.arrangement else { return };
                if !Arc::ptr_eq(&a.edition, &edition) {
                    return;
                }
                a.saving = false;
                match result {
                    Ok(()) => {
                        v.cancel_arrangement(cx);
                        v.refresh(cx);
                    }
                    Err(e) => {
                        w.push_notification(format!("{e:#}"), cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn arrangement_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let a = self.arrangement.as_ref().expect("arrangement open");
        let m = *materials(cx);
        let saving = a.saving;
        let view = cx.entity();
        let controls = h_flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .py_1()
            .child(
                Button::new("printed-order")
                    .label("Printed Order")
                    .tooltip("Restore printed order")
                    .ghost()
                    .small()
                    .disabled(saving)
                    .on_click(cx.listener(|v, _, _, cx| {
                        if let Some(a) = &mut v.arrangement {
                            a.pages = a.edition.gallery.printed_booklet();
                            a.printed = true;
                            cx.notify();
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("cancel-arrangement")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .disabled(saving)
                    .on_click(cx.listener(|v, _, _, cx| v.cancel_arrangement(cx))),
            )
            .child(
                Button::new("save-arrangement")
                    .small()
                    .label("Save")
                    .disabled(saving || (!a.printed && a.pages == a.edition.gallery.booklet))
                    .on_click(cx.listener(|v, _, w, cx| v.save_arrangement(w, cx))),
            );
        let rows = uniform_list("booklet-arrangement", a.pages.len(), move |range, w, cx| {
            view.update(cx, |v, cx| {
                range.filter_map(|row| v.page_row(row, w, cx)).collect()
            })
        })
        .flex_1()
        .min_h_0();
        v_flex()
            .size_full()
            .child(header::panel_header().child(header::summary("Arrange Booklet", &m)))
            .child(rows)
            .child(controls)
            .into_any_element()
    }

    fn page_row(
        &self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let a = self.arrangement.as_ref()?;
        let &asset = a.pages.get(row)?;
        let page = &a.edition.gallery.assets[asset];
        let m = *materials(cx);
        let label = caption(page);
        let thumb = a
            .edition
            .position(&page.path)
            .and_then(|i| a.edition.items[i].thumbnail.as_ref())
            .and_then(|source| CoverThumbnail::get(source, 112., window, cx))
            .flatten();
        let drag = PageDrag {
            viewer: cx.entity_id(),
            edition: a.edition.clone(),
            asset,
            caption: label.clone(),
        };
        let row_view =
            h_flex()
                .id(("booklet-page", asset))
                .role(Role::ListItem)
                .aria_label(format!("{} of {}, {label}", row + 1, a.pages.len()))
                .h(px(64.))
                .px_2()
                .gap_2()
                .border_b_1()
                .border_color(m.line)
                .child(
                    Icon::new(IconName::GripVertical)
                        .size(px(size::ICON_SMALL))
                        .text_color(m.text_faint),
                )
                .child(div().w(px(66.)).h(px(55.)).children(
                    thumb.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
                ))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .when(!a.saving, |d| {
                    d.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                        .drag_over::<PageDrag>(move |d, _, _, _| d.bg(m.accent.opacity(0.12)))
                        .on_drop(cx.listener(move |v, drag: &PageDrag, _, cx| {
                            if cx.entity_id() == drag.viewer
                                && let Some(a) = &v.arrangement
                                && Arc::ptr_eq(&a.edition, &drag.edition)
                                && let Some(from) = a.pages.iter().position(|i| *i == drag.asset)
                            {
                                v.move_page(from, row, cx)
                            }
                        }))
                });
        Some(
            row_view
                .children(
                    [(true, IconName::ChevronUp), (false, IconName::ChevronDown)].map(
                        |(up, icon)| {
                            let name =
                                format!("Move {label} {}", if up { "earlier" } else { "later" });
                            Button::new((if up { "page-up" } else { "page-down" }, asset))
                                .ghost()
                                .small()
                                .icon(Icon::new(icon).size(px(size::ICON_SMALL)))
                                .accessibility_label(name.clone())
                                .tooltip(name)
                                .disabled(
                                    a.saving
                                        || if up {
                                            row == 0
                                        } else {
                                            row + 1 == a.pages.len()
                                        },
                                )
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.move_page(
                                        row,
                                        if up { row.saturating_sub(1) } else { row + 1 },
                                        cx,
                                    )
                                }))
                        },
                    ),
                )
                .into_any_element(),
        )
    }
}
