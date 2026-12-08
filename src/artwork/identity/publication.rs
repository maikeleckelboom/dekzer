//! A subject keeps its visible choice while its latest edit is outstanding.
//! The worker acknowledges writes in submission order. A superseded commit
//! is the fallback if the edit following it fails.
use super::{Choices, Identity, store};
use library_core::store::Subject;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) enum Edit {
    Choose(Identity),
    Import(PathBuf),
}

#[derive(Default)]
pub(super) struct Publications {
    serial: u64,
    pending: HashMap<Subject, Pending>,
}

struct Pending {
    latest: u64,
    requested: Option<Identity>,
    cancel_image: Option<Arc<AtomicBool>>,
    committed: Option<Identity>,
}

impl Pending {
    fn cancel(&mut self) {
        if let Some(flag) = self.cancel_image.take() {
            flag.store(true, Ordering::Release);
        }
    }
}

impl Publications {
    pub fn begin(
        &mut self,
        subject: Subject,
        edit: Edit,
    ) -> (
        u64,
        impl FnOnce(&mut store::Ledger) -> anyhow::Result<store::ChoiceChange> + Send + use<>,
    ) {
        let requested = match &edit {
            Edit::Choose(choice) => Some(choice.clone()),
            _ => None,
        };
        let cancel_image =
            matches!(edit, Edit::Import(_)).then(|| Arc::new(AtomicBool::new(false)));
        self.serial += 1;
        let pending = self.pending.entry(subject).or_insert_with(|| Pending {
            latest: self.serial,
            requested: None,
            cancel_image: None,
            committed: None,
        });
        pending.cancel();
        pending.latest = self.serial;
        pending.requested = requested;
        pending.cancel_image = cancel_image.clone();
        let write = move |ledger: &mut store::Ledger| match edit {
            Edit::Choose(choice) => ledger.choose(subject, choice, None, true),
            Edit::Import(path) => {
                let canceled = || {
                    cancel_image
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Acquire))
                };
                let prepared = {
                    let _permit = crate::artwork::DECODERS.acquire_blocking();
                    anyhow::ensure!(!canceled(), "Image choice superseded");
                    store::prepare(&path).ok_or_else(|| {
                        anyhow::anyhow!("That file could not be read as a PNG or JPEG image.")
                    })?
                };
                anyhow::ensure!(!canceled(), "Image choice superseded");
                ledger
                    .import(subject, &prepared, true)
                    .map(|(change, _)| change)
            }
        };
        (self.serial, write)
    }

    pub fn requested(&self, subject: Subject) -> Option<&Identity> {
        self.pending.get(&subject)?.requested.as_ref()
    }

    pub fn importing(&self, subject: Subject) -> bool {
        self.pending
            .get(&subject)
            .is_some_and(|p| p.cancel_image.is_some())
    }

    /// A library copy can acquire an ID and receive another edit before its
    /// acknowledgement reaches the foreground.
    pub fn committed(&mut self, subject: Subject, choice: Identity, visible: &mut Choices) {
        if let Some(pending) = self.pending.get_mut(&subject) {
            pending.committed = Some(choice);
        } else {
            visible.set(subject, Some(choice));
        }
    }

    #[cfg(test)]
    pub fn forget(&mut self, subject: Subject) {
        if let Some(mut pending) = self.pending.remove(&subject) {
            pending.cancel();
        }
    }

    /// Returns the latest result for presentation, after reconciling every
    /// earlier successful write. A removed subject ignores outstanding replies.
    pub fn acknowledge(
        &mut self,
        subject: Subject,
        serial: u64,
        result: anyhow::Result<Identity>,
        visible: &mut Choices,
    ) -> Option<anyhow::Result<()>> {
        let pending = self.pending.get_mut(&subject)?;
        let status = result.map(|choice| pending.committed = Some(choice));
        if serial != pending.latest {
            return None;
        }
        let pending = self.pending.remove(&subject)?;
        if let Some(committed) = pending.committed {
            visible.set(subject, Some(committed));
        }
        Some(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::identity::{Symbol, default_identity};

    #[test]
    fn reset_reconciles_an_image_committed_before_its_acknowledgement() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("identities.sqlite3");
        let mut ledger = store::Ledger::open(&path, dir.path().join("Artwork"))?;
        let picture = dir.path().join("original.png");
        image::RgbImage::new(8, 8).save(&picture)?;
        let subject = Subject::Playlist(1);
        let mut writes = Publications::default();
        let mut visible = Choices::default();
        for fail_reset in [false, true] {
            let (import, publish) = writes.begin(subject, Edit::Import(picture.clone()));
            let committed = publish(&mut ledger)?.after;
            assert_eq!(visible.get(subject), None);
            let (reset, write) = writes.begin(subject, Edit::Choose(default_identity(subject)));
            assert!(
                writes
                    .acknowledge(subject, import, Ok(committed.clone()), &mut visible)
                    .is_none()
            );
            assert_eq!(visible.get(subject), None);
            if fail_reset {
                rusqlite::Connection::open(&path)?.execute_batch(
                    "CREATE TRIGGER reject_edit BEFORE UPDATE ON identities
                     BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
                )?;
            }
            let ack = writes
                .acknowledge(
                    subject,
                    reset,
                    write(&mut ledger).map(|e| e.after),
                    &mut visible,
                )
                .unwrap();
            assert_eq!(ack.is_err(), fail_reset);
            assert_eq!(visible.get(subject), fail_reset.then_some(&committed));
            let mut reopened = store::Ledger::open(&path, dir.path().join("Artwork"))?;
            assert_eq!(reopened.load("restart", &Choices::default())?, visible);
        }
        Ok(())
    }

    #[test]
    fn failed_edits_and_removed_subjects_preserve_only_confirmed_choices() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("identities.sqlite3");
        let mut ledger = store::Ledger::open(&path, dir.path().join("Artwork"))?;
        let mut writes = Publications::default();
        let mut visible = Choices::default();
        let subject = Subject::Collection(2);
        let star = Identity::Symbol {
            symbol: Symbol::Star,
            tint: None,
        };
        let (first, write) = writes.begin(subject, Edit::Choose(star.clone()));
        writes
            .acknowledge(
                subject,
                first,
                write(&mut ledger).map(|e| e.after),
                &mut visible,
            )
            .unwrap()?;
        let (bad, import) = writes.begin(subject, Edit::Import(dir.path().join("missing.png")));
        assert!(
            writes
                .acknowledge(
                    subject,
                    bad,
                    import(&mut ledger).map(|e| e.after),
                    &mut visible
                )
                .unwrap()
                .is_err()
        );
        assert_eq!(visible.get(subject), Some(&star));
        rusqlite::Connection::open(&path)?.execute_batch(
            "CREATE TRIGGER reject_edit BEFORE UPDATE ON identities
             BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;",
        )?;
        let valid = dir.path().join("chosen.png");
        image::RgbImage::new(8, 8).save(&valid)?;
        let (failed, publish) = writes.begin(subject, Edit::Import(valid));
        assert!(
            writes
                .acknowledge(
                    subject,
                    failed,
                    publish(&mut ledger).map(|e| e.after),
                    &mut visible
                )
                .unwrap()
                .is_err()
        );
        assert_eq!(visible.get(subject), Some(&star));
        let (bad, change) = writes.begin(subject, Edit::Choose(Identity::ReleaseCovers));
        assert!(
            writes
                .acknowledge(
                    subject,
                    bad,
                    change(&mut ledger).map(|e| e.after),
                    &mut visible
                )
                .unwrap()
                .is_err()
        );
        assert_eq!(visible, ledger.load("restart", &Choices::default())?);
        assert_eq!(visible.get(subject), Some(&star));
        let to = Subject::Playlist(8);
        let committed = ledger.copy(subject, to)?.unwrap();
        let (pending, prepare) = writes.begin(to, Edit::Import(dir.path().join("missing.png")));
        writes.committed(to, committed, &mut visible);
        assert_eq!(visible.get(to), None);
        writes.forget(to);
        ledger.prune(&[to], &Default::default(), &[])?;
        assert!(
            writes
                .acknowledge(
                    to,
                    pending,
                    prepare(&mut ledger).map(|e| e.after),
                    &mut visible
                )
                .is_none()
        );
        assert_eq!(visible, ledger.load("restart", &Choices::default())?);
        Ok(())
    }
}
