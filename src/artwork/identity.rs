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
//! [`Identities`] is the one authority every surface reads. It publishes the latest
//! confirmed choice after the store has reconciled outstanding edits.
mod compose;
mod editor;
mod model;
mod publication;
pub mod store;
mod tile;

pub use editor::{Editor, bind_keys};
pub use model::{Choices, Identity, Subject, Symbol, Tint};
pub use tile::{browsing_tile, placeholder, radius, tile, unavailable};

use crate::{
    artwork::ThumbnailSource,
    catalog::{Catalog, CatalogEvent},
};
use gpui_kit::{prelude::*, *};
use std::{collections::HashMap, path::Path, sync::Arc};

use publication::Edit;

type Update = Box<dyn FnOnce(&mut Identities, &mut Context<Identities>) + Send>;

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
        let change = store::ChoiceChange {
            before: self.change.before.clone(),
            after: self.change.after.clone(),
        };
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
        let subscription = cx.subscribe(&catalog, |s: &mut Self, _, e, _| {
            if let CatalogEvent::Listed(subjects) = e {
                s.prune(subjects.clone());
            }
        });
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
            _catalog: subscription,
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
            .unwrap_or_else(|| subject.default_identity())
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
                        entity.update(cx, |s, _| {
                            s.replay = Some(replay);
                            s.record(
                                move |ledger| ledger.choose(subject, to, Some(&expected), false),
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
            let choice = identity.unwrap_or_else(|| subject.default_identity());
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
                    .unwrap_or_else(|| to.default_identity()))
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

    /// Forgets choices for subjects deleted while no session was running.
    fn prune(&mut self, subjects: Arc<store::ListedSubjects>) {
        self.record(
            move |ledger| ledger.prune_unlisted(&subjects),
            |s, result, cx| {
                let removed = match result {
                    Ok(removed) => removed,
                    Err(error) => return s.failed(error, cx),
                };
                if removed.is_empty() {
                    return;
                }
                for subject in removed {
                    s.publications.forget(subject);
                    s.choices.set(subject, None);
                }
                s.forget_unused_images();
                cx.notify();
            },
        );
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
            move |ledger| Ok(ledger.locate(names)),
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
                if !s.available(subject, cx) {
                    return;
                }
                s.publish(subject, Edit::Import(path), cx);
            });
        })
        .detach();
    }
}
