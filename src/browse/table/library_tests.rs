//! Artist and release shelves paged from a large library.

use library_core::{
    store::{ArtistCreditId, Store, Ticket},
    testing::store::distinct_artist_catalog,
};

#[test]
#[ignore = "high-cardinality artist and release qualification"]
fn independent_large_artist_and_release_shelves_page_in_both_directions() {
    use crate::{
        browse::collection::ShelfIndex,
        browse::table::{Field, RowKey},
        catalog::discs::Shelf,
    };
    use gpui_kit::component::table::ColumnSort;
    const N: usize = 40_960;
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join(library_core::schema::FILE_NAME)).unwrap();
    distinct_artist_catalog(&mut store, dir.path(), N).unwrap();
    for artists in [true, false] {
        let ticket = Ticket::default();
        let generation = ticket.next();
        let start = std::time::Instant::now();
        let reader = store.reader(ticket.clone(), generation).unwrap();
        let index = ShelfIndex::build(
            &reader,
            artists,
            "",
            Some((Field::Title, ColumnSort::Descending)),
            ticket,
            generation,
        )
        .unwrap();
        let elapsed = start.elapsed();
        assert_eq!((index.snapshot.len, index.count), (N, N));
        let start = std::time::Instant::now();
        for offset in [0, N - 256, 256, 0] {
            let page = index.snapshot.rows::<Shelf>(offset, 256).unwrap();
            assert_eq!(page.len(), 256);
            let id = (N - offset) as i64;
            let key = if artists {
                RowKey::ArtistCredit(ArtistCreditId(id))
            } else {
                RowKey::Disc(library_core::library::DiscRef::Library(id))
            };
            assert_eq!(page[0].key(), key);
            assert_eq!(index.snapshot.position(&key).unwrap(), Some(offset));
        }
        eprintln!(
            "artists={artists} cardinality={N} index={elapsed:?} four_pages_and_ranks={:?}",
            start.elapsed()
        );
    }
}
