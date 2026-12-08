//! What a playlist or collection looks like wherever it is listed.
//!
//! A subject's identity is its own artwork by default: the covers of its
//! first distinct releases, in the order the listener owns. The listener may
//! choose a symbol with an optional tint, or an image of their own, and reset
//! to the default at any time. Collections are folders on disk, so they keep
//! a folder symbol until the listener chooses otherwise.
//!
//! - [`library_core::identities`]: identities, the listener's choices, and
//!   the durable store of choices and authored images.
//! - [`compose`]: which covers automatic artwork shows.
//! - [`tile`]: drawing an identity at any size.
//! - [`editor`]: the dialog that changes one.
//!
//! [`Identities`] is the one authority every surface reads. It publishes the latest
//! confirmed choice after the store has reconciled outstanding edits.
mod compose;
mod editor;
mod publication;
mod tile;

pub use editor::{Editor, bind_keys};
pub use library_core::identities::{
    Choices, Identity, Symbol, Tint, default_identity, fallback_symbol, store,
};
pub use tile::{browsing_tile, placeholder, radius, symbol_icon, tile, tint_color, unavailable};

use crate::{
    artwork::ThumbnailSource,
    catalog::{Catalog, CatalogEvent},
};
use gpui_kit::{prelude::*, *};
use library_core::{
    identities::store::Prepared,
    store::{PlaylistId, Subject},
};
use std::{collections::HashMap, path::Path, sync::Arc};

use publication::Edit;

type Update = Box<dyn FnOnce(&mut Identities, &mut Context<Identities>) + Send>;

/// Edge of an authored image, in pixels: enough for a large header at 200 %
/// without keeping the original's full resolution.
pub const STORED_EDGE: u32 = 512;

/// Reads and bounds an image the listener chose. The original is only read.
/// The caller holds a permit of the shared decoder budget.
pub fn prepare(path: &Path) -> Option<Prepared> {
    let image = artwork_image::thumbnail_path(path, STORED_EDGE)?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(Prepared::from_png(png.into_inner()))
}

#[derive(PartialEq, Eq)]
enum StoreState {
    Loading,
    Ready,
    Unavailable,
}

/// The application's one identity authority.
struct Authority(Entity<Identities>);
impl Global for Authority {}

/// The identity authority, once the workspace has created it.
/// Duplicates a playlist together with its artwork identity, in one write
/// and one undoable edit.
pub fn duplicate_playlist(catalog: &Entity<Catalog>, id: PlaylistId, cx: &mut App) {
    let notice = |message: String, cx: &mut App| {
        catalog.update(cx, |_, cx| cx.emit(CatalogEvent::Notice(message)));
    };
    let Some(identities) = authority(cx) else {
        return notice("The artwork store is unavailable.".into(), cx);
    };
    let copy_identity = match identities.read(cx).reserve_copy(Subject::Playlist(id)) {
        Ok(copy) => copy,
        Err(error) => return notice(error.to_string(), cx),
    };
    catalog.update(cx, |c, cx| {
        c.duplicate_playlist(
            id,
            move |copy| copy_identity(Subject::Playlist(copy)),
            move |copy, choice, cx| {
                identities.update(cx, |i, cx| {
                    i.publish_copy(Subject::Playlist(copy), choice, cx)
                });
            },
            cx,
        );
    });
}

pub fn authority(cx: &App) -> Option<Entity<Identities>> {
    cx.try_global::<Authority>().map(|a| a.0.clone())
}

pub enum IdentityEvent {
    Notice(String),
}

struct HeldChoice {
    change: store::ChoiceChange,
    ledger: store::Handle,
}
impl Drop for HeldChoice {
    fn drop(&mut self) {
        let change = self.change.clone();
        self.ledger.submit(move |l| {
            if let Ok(l) = l {
                l.release(&change);
            }
        });
    }
}
pub struct Identities {
    choices: Choices,
    catalog: Entity<Catalog>,
    store: Option<store::Handle>,
    state: StoreState,
    /// Authored images, looked up off the interface thread. A name that is
    /// absent is still being looked up; `None` is an image that is gone.
    images: HashMap<String, Option<ThumbnailSource>>,
    publications: publication::Publications,
    replay: Option<crate::editing::Replay>,
    intents: HashMap<u64, crate::editing::Intent>,
    /// One foreground receiver preserves the order of the worker's replies.
    updates: async_channel::Sender<Update>,
    /// Choices an earlier build saved with this session's workspace file.
    /// The workspace keeps saving them until the store confirms it has
    /// adopted them, so a failure to open the store loses nothing.
    legacy: Choices,
}
impl EventEmitter<IdentityEvent> for Identities {}

impl Identities {
    /// Opens the identity store beside the library at `library` and makes
    /// the result the application's authority. `legacy` holds choices an
    /// earlier build saved with the workspace file named `source`.
    pub fn install(
        source: String,
        legacy: Choices,
        catalog: Entity<Catalog>,
        cx: &mut App,
    ) -> Entity<Self> {
        let store = catalog
            .read(cx)
            .handle()
            .as_ref()
            .map(|store| store::Handle::spawn(store, source.clone(), legacy.clone()));
        let this = cx.new(|cx| Self::new(store, source, legacy, catalog, cx));
        cx.set_global(Authority(this.clone()));
        this
    }

    fn new(
        store: Option<store::Handle>,
        source: String,
        legacy: Choices,
        catalog: Entity<Catalog>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (updates, replies) = async_channel::unbounded::<Update>();
        cx.spawn(async move |this, cx| {
            while let Ok(update) = replies.recv().await {
                if this.update(cx, update).is_err() {
                    break;
                }
            }
        })
        .detach();
        let this = Self {
            choices: legacy.clone(),
            catalog,
            state: if store.is_some() {
                StoreState::Loading
            } else {
                StoreState::Unavailable
            },
            store,
            images: HashMap::new(),
            publications: publication::Publications::default(),
            replay: None,
            intents: Default::default(),
            updates,
            legacy,
        };
        let earlier = this.legacy.clone();
        this.record(
            move |ledger| ledger.load(&source, &earlier),
            |s, result, cx| {
                match result {
                    Ok(choices) => {
                        s.choices = choices;
                        s.legacy = Choices::default();
                        s.state = StoreState::Ready;
                        s.locate_images();
                    }
                    Err(error) => {
                        s.state = StoreState::Unavailable;
                        s.failed(error, cx);
                    }
                }
                cx.notify();
            },
        );
        this
    }

    pub fn identity(&self, subject: Subject) -> Identity {
        self.choices
            .get(subject)
            .cloned()
            .unwrap_or_else(|| default_identity(subject))
    }
    /// An authored image's file: `None` while it is looked up, `Some(None)`
    /// when it is gone.
    pub(super) fn image(&self, name: &str) -> Option<Option<ThumbnailSource>> {
        self.images.get(name).cloned()
    }
    /// Whether an image chosen for `subject` is still being prepared.
    pub fn importing(&self, subject: Subject) -> bool {
        self.publications.importing(subject)
    }
    /// Choices an earlier build saved with the workspace that the store has
    /// not yet confirmed adopting.
    pub fn legacy(&self) -> &Choices {
        &self.legacy
    }
    /// Resolves once every choice made so far is stored.
    pub fn drain(&self) -> Option<impl Future<Output = anyhow::Result<()>> + use<>> {
        self.store.as_ref().map(store::Handle::drain)
    }

    fn failed(&self, error: anyhow::Error, cx: &mut Context<Self>) {
        cx.emit(IdentityEvent::Notice(format!(
            "Cover choices could not be saved: {error:#}"
        )));
    }

    fn record<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut store::Ledger) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + Send + 'static,
    ) {
        let Some(store) = &self.store else { return };
        let updates = self.updates.clone();
        store.submit(move |ledger| {
            let result = ledger.and_then(job);
            let _ = updates.send_blocking(Box::new(move |s, cx| done(s, result, cx)));
        });
    }

    fn available(&self, subject: Subject, cx: &mut Context<Self>) -> bool {
        if self.state != StoreState::Ready {
            cx.emit(IdentityEvent::Notice(
                "Cover choices need an available identity store.".into(),
            ));
        }
        self.state == StoreState::Ready && self.catalog.read(cx).exists(subject)
    }

    fn publish(&mut self, subject: Subject, edit: Edit, cx: &mut Context<Self>) {
        let (revision, job) = self.publications.begin(subject, edit);
        self.intents.insert(revision, crate::editing::begin(cx));
        self.record(job, move |s, result, cx| {
            let intent = s.intents.remove(&revision);
            if let Some(intent) = &intent {
                intent.observe(&result);
            }
            let result = result.map(|change| {
                let choice = change.after.clone();
                if let Some(intent) = intent
                    && change.before != choice
                    && let Some(ledger) = s.store.clone()
                {
                    let owner = cx.weak_entity();
                    let hold = Arc::new(HeldChoice {
                        change,
                        ledger: ledger.clone(),
                    });
                    intent.commit("Change Library Artwork", 512, move |dir, w, cx, replay| {
                        let Some(entity) = owner.upgrade() else {
                            return;
                        };
                        if !entity.read(cx).catalog.read(cx).exists(subject) {
                            crate::editing::notify(w, "This library item is unavailable.", cx);
                            return;
                        }
                        let (expected, to) = dir.values(&hold.change.before, &hold.change.after);
                        let (expected, to) = (expected.clone(), to.clone());
                        let choice = hold.clone();
                        entity.update(cx, |s, _| {
                            s.replay = Some(replay);
                            s.record(
                                move |ledger| {
                                    ledger.choose(
                                        subject,
                                        to,
                                        Some((&expected, &choice.change)),
                                        false,
                                    )
                                },
                                move |s, result, cx| {
                                    let replay =
                                        s.replay.take().expect("one active history reversal");
                                    match result {
                                        Ok(change) => {
                                            s.publications.committed(
                                                subject,
                                                change.after,
                                                &mut s.choices,
                                            );
                                            s.forget_unused_images();
                                            s.locate_images();
                                            cx.notify();
                                            replay.complete();
                                        }
                                        Err(e) => s.failed(e, cx),
                                    }
                                },
                            );
                        });
                    });
                }
                choice
            });
            if let Some(status) =
                s.publications
                    .acknowledge(subject, revision, result, &mut s.choices)
            {
                if let Err(error) = status {
                    s.failed(error, cx);
                }
                s.forget_unused_images();
                s.locate_images();
                cx.notify();
            }
        });
        cx.notify();
    }

    /// The editor composes successive symbol and tint clicks from user intent.
    fn requested(&self, subject: Subject) -> Identity {
        self.publications
            .requested(subject)
            .cloned()
            .unwrap_or_else(|| self.identity(subject))
    }

    pub fn set(&mut self, subject: Subject, identity: Option<Identity>, cx: &mut Context<Self>) {
        if self.available(subject, cx) {
            let choice = identity.unwrap_or_else(|| default_identity(subject));
            self.publish(subject, Edit::Choose(choice), cx);
        }
    }

    /// Queue the identity copy at user intent. Only the catalog worker waits
    /// for the second writer, and only for a destination ID it already owns.
    pub fn reserve_copy(
        &self,
        from: Subject,
    ) -> anyhow::Result<impl FnOnce(Subject) -> anyhow::Result<Identity> + Send + use<>> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("The artwork store is unavailable."))?;
        let (created, destination) = std::sync::mpsc::channel();
        let (saved, receipt) = std::sync::mpsc::channel();
        store.submit(move |ledger| {
            let result = ledger.and_then(|ledger| {
                let to = destination.recv()?;
                Ok(ledger
                    .copy(from, to)?
                    .unwrap_or_else(|| default_identity(to)))
            });
            let _ = saved.send(result);
        });
        Ok(move |to| {
            created.send(to)?;
            receipt.recv()?
        })
    }

    pub fn publish_copy(&mut self, subject: Subject, choice: Identity, cx: &mut Context<Self>) {
        self.publications
            .committed(subject, choice, &mut self.choices);
        self.locate_images();
        cx.notify();
    }

    fn forget_unused_images(&mut self) {
        if !self.images.is_empty() {
            let names = self.choices.image_names();
            self.images.retain(|name, _| names.contains(name.as_str()));
        }
    }

    /// Looks up every chosen image's file on the store's thread.
    fn locate_images(&mut self) {
        let names: Vec<String> = self
            .choices
            .image_names()
            .into_iter()
            .filter(|name| !self.images.contains_key(*name))
            .map(ToOwned::to_owned)
            .collect();
        if names.is_empty() {
            return;
        }
        self.record(
            move |ledger| {
                Ok(ledger
                    .locate(names)
                    .into_iter()
                    .map(|(name, path)| (name, path.and_then(ThumbnailSource::new)))
                    .collect::<Vec<_>>())
            },
            |s, found, cx| {
                match found {
                    Ok(found) => {
                        let used = s.choices.image_names();
                        s.images.extend(
                            found
                                .into_iter()
                                .filter(|(name, _)| used.contains(name.as_str())),
                        );
                    }
                    Err(error) => s.failed(error, cx),
                }
                cx.notify();
            },
        );
    }

    /// Asks for an image file and makes a bounded copy of it the subject's
    /// identity. Nothing changes if the file cannot be read as an image, if
    /// the listener makes another choice first, or if the subject is gone.
    pub fn choose_image(&mut self, subject: Subject, cx: &mut Context<Self>) {
        if !self.available(subject, cx) {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Image".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                if !crate::editing::accepting(cx) || !s.available(subject, cx) {
                    return;
                }
                s.publish(subject, Edit::Import(path), cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{STORED_EDGE, prepare};

    #[test]
    fn prepared_images_are_bounded_and_the_original_is_only_read() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        image::RgbImage::from_pixel(1600, 900, image::Rgb([10, 40, 90]))
            .save(&source)
            .unwrap();
        let original = std::fs::read(&source).unwrap();
        let prepared = prepare(&source).unwrap();
        assert_eq!(prepared.digest, prepare(&source).unwrap().digest);
        let mut ledger = library_core::identities::store::Ledger::open(
            &dir.path().join("identities.sqlite3"),
            dir.path().join("Artwork"),
        )
        .unwrap();
        let name = ledger
            .adopt(library_core::store::Subject::Playlist(1), &prepared)
            .unwrap();
        let copy = image::open(dir.path().join("Artwork").join(name)).unwrap();
        assert_eq!((copy.width(), copy.height()), (STORED_EDGE, 288));
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert!(prepare(&dir.path().join("missing.png")).is_none());
        std::fs::write(dir.path().join("text.png"), b"not an image").unwrap();
        assert!(prepare(&dir.path().join("text.png")).is_none());
    }
}
