//! Automatic artwork: which covers stand for a playlist or collection.
//!
//! The library offers each subject its first [`CANDIDATES`] distinct
//! releases in the order the listener owns. A composition takes their covers
//! in that order until it has [`SHOWN`] different pictures. Candidates are
//! a bounded window: when most of those releases have no artwork, or share
//! one picture, the composition shows fewer covers rather than looking
//! further into a large playlist.
//!
//! [`CANDIDATES`]: library_core::store::artwork::CANDIDATES

/// The covers a composition shows, at most four.
pub const SHOWN: usize = 4;

/// What automatic artwork resolves to.
#[derive(Debug, PartialEq)]
pub enum Composition<T> {
    /// An earlier candidate is still loading. Showing the covers found so
    /// far would change the composition again a moment later.
    Pending,
    /// No candidate has artwork.
    Missing,
    /// One to four distinct covers, in candidate order.
    Covers(Vec<T>),
}

/// Takes covers in candidate order until four distinct ones are found. A
/// release without artwork is passed over; a picture already shown, by
/// `same` on its key, appears once. Candidates after the fourth cover are
/// never asked for, so they are never decoded.
pub fn compose<K, T>(
    candidates: impl IntoIterator<Item = Option<Option<(K, T)>>>,
    same: impl Fn(&K, &K) -> bool,
) -> Composition<(K, T)> {
    let mut covers: Vec<(K, T)> = Vec::with_capacity(SHOWN);
    for candidate in candidates {
        match candidate {
            None => return Composition::Pending,
            Some(None) => {}
            Some(Some(cover)) => {
                if !covers.iter().any(|(key, _)| same(key, &cover.0)) {
                    covers.push(cover);
                }
                if covers.len() == SHOWN {
                    break;
                }
            }
        }
    }
    if covers.is_empty() {
        Composition::Missing
    } else {
        Composition::Covers(covers)
    }
}

#[cfg(test)]
mod tests {
    use super::{Composition, compose};

    fn eq(a: &u8, b: &u8) -> bool {
        a == b
    }
    fn ready(key: u8) -> Option<Option<(u8, ())>> {
        Some(Some((key, ())))
    }
    fn keys(c: Composition<(u8, ())>) -> Vec<u8> {
        match c {
            Composition::Covers(c) => c.into_iter().map(|(k, _)| k).collect(),
            other => panic!("expected covers, got {other:?}"),
        }
    }

    #[test]
    fn compositions_skip_missing_and_repeated_covers_and_stop_at_four() {
        assert_eq!(compose::<u8, ()>([], eq), Composition::Missing);
        assert_eq!(
            compose([Some(None), Some(None)], eq),
            Composition::<(u8, ())>::Missing
        );
        assert_eq!(keys(compose([ready(1)], eq)), [1]);
        // Many tracks of one release, or two releases sharing one picture,
        // never fill a mosaic with the same cover.
        assert_eq!(keys(compose([ready(1), ready(1), ready(1)], eq)), [1]);
        assert_eq!(keys(compose([ready(1), Some(None), ready(2)], eq)), [1, 2]);
        assert_eq!(
            keys(compose([ready(3), ready(1), ready(3), ready(2)], eq)),
            [3, 1, 2]
        );
        // Candidates after the fourth cover are not even asked for.
        let asked = std::cell::Cell::new(0);
        let candidates = [1, 2, 2, 3, 4, 5, 6].map(|k| {
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                ready(k)
            }
        });
        let c = compose(candidates.iter().map(|f| f()), eq);
        assert_eq!(keys(c), [1, 2, 3, 4]);
        assert_eq!(asked.get(), 5);
    }

    #[test]
    fn a_loading_candidate_holds_the_composition_until_it_resolves() {
        assert_eq!(
            compose([ready(1), None, ready(2)], eq),
            Composition::Pending
        );
        // A loading candidate after the fourth cover does not matter.
        assert_eq!(
            keys(compose([ready(1), ready(2), ready(3), ready(4), None], eq)),
            [1, 2, 3, 4]
        );
    }
}
