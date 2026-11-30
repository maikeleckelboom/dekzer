//! What a playlist or collection looks like wherever it is listed.
//!
//! A subject's identity is its own artwork by default: the covers of its
//! first distinct releases, in the order the listener owns. The listener may
//! choose a symbol with an optional tint, or an image of their own, and reset
//! to the default at any time. Collections are folders on disk, so they keep
//! a folder symbol until the listener chooses otherwise.
//!
//! - [`model`]: subjects, identities and the listener's choices.
//! - [`store`]: the durable store of choices and authored images.
//! - [`compose`]: which covers automatic artwork shows.
//! - [`tile`]: drawing an identity at any size.
//! - [`editor`]: the dialog that changes one.
//!
//! [`Identities`] is the one authority every surface reads. It applies a
//! choice at once and sends it to the store, which records choices in the
//! order they were made.
mod compose;
mod editor;
mod model;
pub mod store;
mod tile;

pub use editor::{Editor, bind_keys};
pub use model::{Choices, Identity, Subject, Symbol, Tint};
pub use tile::{placeholder, radius, tile, unavailable};

use crate::{
    artwork::CoverFile,
    catalog::{Catalog, CatalogEvent},
};
use gpui_kit::{prelude::*, *};
use std::{collections::HashMap, path::Path};

/// The application's one identity authority.
struct Authority(Entity<Identities>);
impl Global for Authority {}

/// The identity authority, once the workspace has created it.
pub fn authority(cx: &App) -> Option<Entity<Identities>> {
    cx.try_global::<Authority>().map(|a| a.0.clone())
}

pub enum IdentityEvent {
    Notice(String),
}

pub struct Identities {
    choices: Choices,
    catalog: Entity<Catalog>,
    store: Option<store::Handle>,
    /// Whether the store's choices have been read.
    ready: bool,
    /// Authored images, looked up off the interface thread. A name that is
    /// absent is still being looked up; `None` is an image that is gone.
    images: HashMap<String, Option<CoverFile>>,
    /// Advances with every choice made for a subject. An image import that
    /// finishes after a newer choice, or after its subject was removed, is
    /// discarded.
    revisions: HashMap<Subject, u64>,
    revision: u64,
    /// Subjects with an image import outstanding, with its revision.
    importing: HashMap<Subject, u64>,
    /// Choices an earlier build saved with this session's workspace file.
    /// The workspace keeps saving them until the store confirms it has
    /// adopted them, so a failure to open the store loses nothing.
    legacy: Choices,
    _catalog: Subscription,
}
impl EventEmitter<IdentityEvent> for Identities {}

impl Identities {
    /// Opens the identity store beside the library at `library` and makes
    /// the result the application's authority. `legacy` holds choices an
    /// earlier build saved with the workspace file named `source`.
    pub fn install(
        library: Option<&Path>,
        source: String,
        legacy: Choices,
        catalog: Entity<Catalog>,
        cx: &mut App,
    ) -> Entity<Self> {
        let store = library.map(|library| {
            store::Handle::spawn(
                library.with_file_name("identities.sqlite3"),
                library.with_file_name("Artwork"),
            )
        });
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
        let subscription = cx.subscribe(&catalog, |s: &mut Self, catalog, e, cx| match e {
            CatalogEvent::Removed(subject) => s.forget(*subject, cx),
            CatalogEvent::Duplicated { from, to } => s.copy(*from, *to, cx),
            CatalogEvent::Listed(bounds) => {
                let live = catalog.read(cx).subjects();
                s.prune(live, *bounds, cx)
            }
            _ => {}
        });
        let this = Self {
            choices: Choices::default(),
            catalog,
            ready: store.is_none(),
            store,
            images: HashMap::new(),
            revisions: HashMap::new(),
            revision: 0,
            importing: HashMap::new(),
            legacy,
            _catalog: subscription,
        };
        if let Some(store) = this.store.clone() {
            let legacy = this.legacy.clone();
            let loaded = store.call(move |ledger| ledger.load(&source, &legacy));
            cx.spawn(async move |this, cx| {
                let loaded = loaded.await;
                let _ = this.update(cx, |s, cx| {
                    s.ready = true;
                    match loaded {
                        Ok(choices) => {
                            // Adopted: the workspace may stop saving them.
                            s.legacy = Choices::default();
                            // A choice made while the store loaded wins.
                            for (subject, identity) in choices.iter() {
                                if !s.revisions.contains_key(&subject) {
                                    s.choices.set(subject, Some(identity.clone()));
                                }
                            }
                            s.locate_images(cx);
                        }
                        Err(e) => s.failed(e, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        this
    }

    pub fn identity(&self, subject: Subject) -> Identity {
        self.choices
            .get(subject)
            .cloned()
            .unwrap_or_else(|| subject.default_identity())
    }
    /// An authored image's file: `None` while it is looked up, `Some(None)`
    /// when it is gone.
    pub(super) fn image(&self, name: &str) -> Option<Option<CoverFile>> {
        self.images.get(name).cloned()
    }
    /// Whether an image chosen for `subject` is still being prepared.
    pub fn importing(&self, subject: Subject) -> bool {
        self.importing.contains_key(&subject)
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

    fn supersede(&mut self, subject: Subject) -> u64 {
        self.revision += 1;
        self.revisions.insert(subject, self.revision);
        self.revision
    }
    fn failed(&self, e: anyhow::Error, cx: &mut Context<Self>) {
        cx.emit(IdentityEvent::Notice(format!(
            "Cover choices could not be saved: {e:#}"
        )));
    }
    /// Runs `job` on the store and reports a failure.
    fn record<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&mut store::Ledger) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let Some(store) = &self.store else {
            return;
        };
        let pending = store.call(job);
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |s, cx| match result {
                Ok(value) => done(s, value, cx),
                Err(e) => s.failed(e, cx),
            });
        })
        .detach();
    }

    /// Chooses `identity` for `subject`; `None` restores its default. Any
    /// image import still outstanding for the subject is superseded.
    pub fn set(&mut self, subject: Subject, identity: Option<Identity>, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        self.supersede(subject);
        self.importing.remove(&subject);
        let identity = identity.filter(|i| *i != subject.default_identity());
        if identity.as_ref() == self.choices.get(subject) {
            cx.notify();
            return;
        }
        self.choices.set(subject, identity.clone());
        self.forget_unused_images();
        self.record(
            cx,
            move |ledger| ledger.set(subject, identity.as_ref()),
            |_, _, _| {},
        );
        cx.notify();
    }

    /// A playlist was deleted or a collection removed from the library.
    fn forget(&mut self, subject: Subject, cx: &mut Context<Self>) {
        self.supersede(subject);
        self.importing.remove(&subject);
        self.choices.set(subject, None);
        self.forget_unused_images();
        self.record(
            cx,
            move |ledger| ledger.prune(&[subject], &[], &[]),
            |_, _, _| {},
        );
        cx.notify();
    }

    /// A duplicated playlist starts with the identity of its original,
    /// sharing any image.
    fn copy(&mut self, from: Subject, to: Subject, cx: &mut Context<Self>) {
        let revision = self.supersede(to);
        self.record(
            cx,
            move |ledger| ledger.copy(from, to),
            move |s, identity, cx| {
                if s.revisions.get(&to) == Some(&revision) {
                    s.choices.set(to, identity);
                    s.locate_images(cx);
                    cx.notify();
                }
            },
        );
    }

    /// Forgets choices for subjects deleted while no session was running.
    fn prune(
        &mut self,
        live: Vec<Subject>,
        bounds: crate::store::SubjectBounds,
        cx: &mut Context<Self>,
    ) {
        let bounds = [(0, bounds.playlists), (1, bounds.collections)];
        self.record(
            cx,
            move |ledger| ledger.prune(&[], &live, &bounds),
            |s, removed, cx| {
                if removed.is_empty() {
                    return;
                }
                for subject in removed {
                    s.choices.set(subject, None);
                }
                s.forget_unused_images();
                cx.notify();
            },
        );
    }

    fn forget_unused_images(&mut self) {
        let choices = &self.choices;
        self.images.retain(|name, _| choices.uses(name));
    }

    /// Looks up every chosen image's file on the store's thread.
    fn locate_images(&mut self, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .choices
            .iter()
            .filter_map(|(_, i)| i.image())
            .filter(|name| !self.images.contains_key(*name))
            .map(ToOwned::to_owned)
            .collect();
        if names.is_empty() {
            return;
        }
        self.record(
            cx,
            move |ledger| Ok(ledger.locate(names)),
            |s, found, cx| {
                s.images.extend(found);
                cx.notify();
            },
        );
    }

    /// Asks for an image file and makes a bounded copy of it the subject's
    /// identity. Nothing changes if the file cannot be read as an image, if
    /// the listener makes another choice first, or if the subject is gone.
    pub fn choose_image(&mut self, subject: Subject, cx: &mut Context<Self>) {
        if self.store.is_none() || !self.ready {
            cx.emit(IdentityEvent::Notice(
                "Images need workspace storage, which is unavailable.".into(),
            ));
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
            // Choosing a file is the newest choice for the subject.
            let Ok(revision) = this.update(cx, |s, cx| {
                let revision = s.supersede(subject);
                s.importing.insert(subject, revision);
                cx.notify();
                revision
            }) else {
                return;
            };
            let prepared = cx
                .background_spawn(async move {
                    let _permit = crate::artwork::DECODERS.acquire().await;
                    store::prepare(&path)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.revisions.get(&subject) != Some(&revision) {
                    return;
                }
                let exists = s.catalog.read(cx).exists(subject);
                let Some(prepared) = prepared.filter(|_| exists) else {
                    s.importing.remove(&subject);
                    cx.notify();
                    if exists {
                        cx.emit(IdentityEvent::Notice(
                            "That file could not be read as a PNG or JPEG image.".into(),
                        ));
                    }
                    return;
                };
                // The identity changes only once the store has the image.
                // Until then the previous identity stays, and stays if
                // storing fails.
                let store = s.store.clone();
                let Some(store) = store else {
                    return;
                };
                let adopted = store.call(move |ledger| ledger.adopt(subject, &prepared));
                cx.spawn(async move |this, cx| {
                    let adopted = adopted.await;
                    let _ = this.update(cx, |s, cx| {
                        let current = s.revisions.get(&subject) == Some(&revision);
                        if current {
                            s.importing.remove(&subject);
                        }
                        match adopted {
                            // A newer choice was sent after this one, so the
                            // store already holds it in its place.
                            Ok(_) if !current => {}
                            Ok((name, file)) => {
                                s.choices
                                    .set(subject, Some(Identity::Image { file: name.clone() }));
                                s.images.insert(name, Some(file));
                                s.forget_unused_images();
                            }
                            Err(e) => cx.emit(IdentityEvent::Notice(format!(
                                "The image could not be stored: {e:#}"
                            ))),
                        }
                        cx.notify();
                    });
                })
                .detach();
            });
        })
        .detach();
    }
}
